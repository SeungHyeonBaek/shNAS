# shNAS baseline on m8 (2026-10-30)

This is the first Stage 2 measurement from `docs/SHNAS_PLAN_2026-11.md`. It covers shNAS only.
DSM and TrueNAS were not measured: m8 has no `/dev/kvm`, so neither can run as a VM there.
A fair comparison needs a KVM-capable host with the same disk, and that host is still a user decision.

## Environment

| Item | Value |
| --- | --- |
| Host | m8, 12 vCPU, 5.7 GiB RAM, kernel 6.18.54.1-microsoft-standard-WSL2 |
| Disk | 1 TiB virtual disk, ext4 at `/srv`; fio 4 KiB write + fdatasync: 271 IOPS, 3.7 ms mean sync |
| Docker | 29.1.3 |
| shNAS | image `shnas-rust:m8-f2` (server 2.2.3, SQLite 3.53.2), container `shnas-f1` |
| Front end | nginx:alpine on 127.0.0.1:18191 serving `/__shnas_data__/` like `deploy/nginx/shnas-gateway.conf` |
| Client | Python urllib on the same host, one TOTP login, cookie session |

The script is `scripts/s2_http_bench.py`. It needs `BENCH_BASE`, `/tmp/f1.env` and `/tmp/f1.totp` for an admin with TOTP.

## Results

| Measure | Result |
| --- | --- |
| Upload 256 MiB, one PUT | 399 MiB/s (588 MiB/s on an earlier run) |
| Download 256 MiB through nginx X-Accel | 543 MiB/s, SHA-256 matches |
| 4 KiB uploads, 1 client | 58 ops/s, p50 16.8 ms, p99 23.6 ms |
| 4 KiB uploads, 8 clients | 55 ops/s, p50 39 ms, p99 1558 ms |
| 4 KiB uploads, 1 client, home holds 20k files | 5.8 ops/s (5.6 on a rerun) |
| List 800 entries | p50 10.9 ms, p95 11.2 ms |
| List 20k entries, first page of 300 | p50 3.9 ms, p95 182 ms |
| List 20k entries, all 40 pages of 1000 | 258 ms |
| Idle memory | 9.6 MiB after restart, 15 MiB after the run |
| Image size | 650 MB on disk (190 MB content size from docker image inspect) |
| Time from container start to `/api/health` 200 | 58 ms (docker restart itself took 2.5 s) |

Raw JSON from the main run:

```json
{"upload_256MiB_MiBps": 398.7, "download_256MiB_MiBps": 542.8, "download_ok": true,
 "put4k_c1": {"ops_s": 58.4, "p50_ms": 16.8, "p99_ms": 23.6},
 "put4k_c8": {"ops_s": 54.7, "p50_ms": 39.3, "p99_ms": 1557.7},
 "list_800_p50_ms": 10.9, "list_800_p95_ms": 11.2}
```

## Findings

**Download without nginx returned an empty body (fixed in this branch).**
`NAS_HTTP_OFFLOAD_FILES`, `NAS_HTTP_OFFLOAD_ARTIFACTS` and `NAS_HTTP_OFFLOAD_WEBDAV` defaulted to on.
With no nginx in front, the server answered `200` with `X-Accel-Redirect` and `Content-Length: 0`, so a 256 MiB download "finished" with zero bytes.
They are now off unless set to `1`, and `.env.example` sets them to `0` with a note.
A second path in `server.rs` `file_transfer` called `files::accel_response` again without checking the setting, so even with `NAS_HTTP_OFFLOAD_FILES=0` the file download stayed empty (the bench reported 45 GB/s with `download_ok: false`). That path is removed; the offload decision is made once.
After the fix, a release build with no offload variables served the 256 MiB file directly on port 18084: 643 MiB/s, SHA-256 matches, no `X-Accel-Redirect`. The same direct run measured 34.6 ops/s for 4 KiB uploads with 1 client and 32.6 ops/s with 8 clients.
The oracle deployment already sets all three to `1`, so it keeps X-Accel.

**Small-file uploads do not scale with clients.**
Throughput stays at about 58 ops/s from 1 to 8 clients, and the 8-client p99 rises to 1.5 s.
Each upload pays one data fdatasync (3.7 ms on this disk) and two `BEGIN IMMEDIATE` SQLite commits with `synchronous=FULL` (quota reservation, then the catalog event).
The immediate transactions serialize every writer.

**Quota admission walks the whole home folder on every upload.**
`mutations::check_quota_inner` calls `files::checked_enforcement_usage`, which stats every file under the user's home.
With 20k files the rate fell from 58 to 5.8 ops/s, and `performance.quota.enforcement_tree_scans` rose by one per upload.
This cost grows with the number of files, so a home with a million photos would make each upload take seconds.
The code comment in `files.rs` already marks this as a known trade-off until every writer updates a shared usage ledger.

**Paged listing is fast, unpaged listing is refused above 2000 entries.**
Without `paged=1` the server returns `400 pagination-required` for the 20k folder, which is intended (`NAS_LIST_LEGACY_MAX_ENTRIES`).

## Quota ledger (perf/quota-ledger)

Personal and appliance quota admission now reuse a usage ledger for up to `NAS_QUOTA_LEDGER_TTL` seconds and rescan before any refusal.
Same container, direct on port 18084 (no nginx), 400 uploads of 4 KiB into the home root, old and new release binaries back to back:

| Home contents | Old 1 client | Old 8 clients | New 1 client | New 8 clients |
| --- | --- | --- | --- | --- |
| Empty | 30.7 ops/s | 28.2 ops/s | 38.9 ops/s | 40.9 ops/s |
| 20k files | 5.2 ops/s | 5.1 ops/s (p99 14.3 s) | 39.2 ops/s | 39.5 ops/s (p99 1.8 s) |

The upload rate no longer depends on how many files the home holds.
The 8-client rate is still flat, so the remaining limit is the per-upload data sync and the serialized SQLite commit, not the scan.
The remaining scan in the first version was the appliance total (`NAS_TOTAL_QUOTA_BYTES`, default 100 GiB), which walked the whole data root; that run measured 9.0 ops/s with 20k files.

## Catalog path index (perf/catalog-index)

With the scan gone, an strace of 40 uploads still showed 61,015 `pread64` calls (about 1,500 page reads per upload) against a DB with 20,001 catalog rows and 40,001 search terms.
`catalog.rs` marked each changed path with `WHERE namespace=? AND (path=? OR (path>=? AND path<?))`. SQLite used only the `namespace` column of the index for that OR, so every upload read every catalog, search-term and full-text row of the user.
The exact match and the descendant range are now two statements, and each one seeks the `(namespace,path)` key (checked with `EXPLAIN QUERY PLAN`).
The duplicate-operation check also adds `operation_id<>''` so it can use the partial unique index `core_events_operation_idx`.

| Home contents | Before 1 client | Before 8 clients | After 1 client | After 8 clients |
| --- | --- | --- | --- | --- |
| Empty | 38.9 ops/s | 40.9 ops/s | 77.0 ops/s (p99 20 ms) | 69.4 ops/s (p99 1.35 s) |
| 20k files | 39.2 ops/s | 39.5 ops/s (p99 1.8 s) | 73.0 ops/s (p99 21 ms) | 72.4 ops/s (p99 1.05 s) |

The 8-client rate is still no higher than 1 client, so writers are still serialized on the commit path.

## Reservation commit without WAL sync (perf/upload-commit)

Each upload still made two `synchronous=FULL` commits: the quota reservation and the catalog record (402 commits per 200 uploads, 3.75 ms each on this disk).
The reservation commit now runs with `synchronous=NORMAL` and the connection goes back to `FULL` before it returns to the pool.
A reservation only protects bytes still in flight. If power is lost before the catalog commit, the upload is lost too and the row would only be stale; the catalog commit, still FULL, syncs the earlier WAL frames with it.

| Home contents | Before 1 client | Before 8 clients | After 1 client | After 8 clients |
| --- | --- | --- | --- | --- |
| Empty | 77.0 ops/s | 69.4 ops/s (p99 1.35 s) | 93.8 ops/s (p99 18 ms) | 102.1 ops/s (p99 652 ms) |
| 20k files | 73.0 ops/s | 72.4 ops/s (p99 1.05 s) | 92.5 ops/s (p99 17 ms) | 107.3 ops/s (p99 558 ms) |

## Catalog group commit (perf/upload-group-commit)

After the reservation change, every upload still paid one FULL catalog commit, and concurrent uploads waited for each other's fsync.
Catalog change records are now queued; whoever takes the commit lock writes every queued record in one IMMEDIATE transaction, each in its own savepoint.
A caller returns only after the commit containing its record is durable, so durability is unchanged. A rejected record rolls back only its savepoint.
The monitor exposes `db.group_commits` and `db.group_commit_items`.

| Home contents | Before 1 client | Before 8 clients | After 1 client | After 8 clients |
| --- | --- | --- | --- | --- |
| Empty | 93.8 ops/s | 102.1 ops/s (p99 652 ms) | 90.1 ops/s (p99 26 ms) | 158.5 ops/s (p99 342 ms) |
| 20k files | 92.5 ops/s | 107.3 ops/s (p99 558 ms) | 87.0 ops/s (p99 24 ms) | 147.1 ops/s (p99 362 ms) |

1 client is within run-to-run noise, since a lone upload has nobody to share a commit with.

## Next steps

1. Done: quota ledger, catalog path index, unsynced reservation commit and catalog group commit, see above.
2. 8 clients: about 150 ops/s reached. The remaining per-upload cost is the data fsync of each file.
3. Rerun this file on a KVM host next to DSM 7.2 and TrueNAS SCALE 25 on the same virtual disk.
