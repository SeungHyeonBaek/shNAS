# Catalog and unchanged-sync benchmark

`scripts/r210_catalog_benchmark.py` runs a candidate server and its continuous
catalog worker against a new private dataset. It measures the PERF01 and SYNC01
read paths with actual filesystem entries, actual catalog observations, and
real authenticated HTTP. It cannot accept an existing NAS root, database,
server address, port, session, or token.

The harness reuses the interpolation method from `r204_benchmark.py`, the
synthetic login contract from `r205_foundation_http.py`, and candidate identity,
port, and error-handling helpers from `r210_sync_http.py`. Its requests use
direct `http.client` loopback connections, so proxy environment variables cannot
redirect authentication or measured traffic.

## Run it

Use the exact candidate binary that passed the functional gates. The script
copies it into the new private workspace before invoking it, records its
SHA256 and `migrate` runtime identity, and uses that copy for both processes.
Build mode and compiler flags should accompany the result; the label alone is
not evidence that a binary was built in release mode.

Small functional smoke, with only 1,200 real files:

```sh
python3 scripts/r210_catalog_benchmark.py \
  --binary /path/to/candidate/shnas --web web \
  --files 1200 --page-size 50 --repetitions 2 \
  --requests 16 --concurrency 2 \
  --work-dir /var/tmp \
  --label local-functional-smoke \
  --output /existing/result-directory/catalog-smoke.json
```

Full requested corpus and five request rounds:

```sh
python3 scripts/r210_catalog_benchmark.py \
  --binary /path/to/candidate/shnas --web web \
  --files 1000000 --repetitions 5 \
  --work-dir /var/tmp \
  --label oracle-candidate \
  --output /existing/result-directory/catalog-million.json
```

The output's parent directory must already exist and the result filename must
be new. By default the disposable workspace is created beneath that parent.
`--work-dir` selects a different existing parent for a **new** private child;
it does not select a data tree. Linux with readable `/proc` accounting is
required. No CPU-affinity, kernel-cache, mount, filesystem, or production-pool
configuration is changed.

Choose a parent whose contents and metadata are not rewritten by workspace
synchronizers during the run. `/var/tmp` is an example, subject to its free
space and execution policy. The harness records the actual filesystem and
mount options, and creates only its own private child there.

Useful parameters:

| Argument | Default | Meaning |
| --- | ---: | --- |
| `--files` | 1,000,000 | Total actual regular files, including the flat folder. |
| `--flat-files` | `min(100000, files // 10)` | Files in the single large folder; must exceed one response page. |
| `--repetitions` | 5 | Request rounds on the same corpus; the server restarts between rounds. |
| `--requests` | 200 | Measured requests per workload per round, divided among its clients. |
| `--concurrency` | 8 | Clients for parallel cases; separate one-client cases are also measured. |
| `--page-size` | 100 | Entries in a listing response, matching the plan's default target. |
| `--prepare-timeout` | 3,600 s | Deadline for production observation and projection readiness. |
| `--timeout` | 7,200 s | Overall work deadline, with each HTTP attempt separately bounded. |
| `--request-timeout` | 120 s | Deadline for one HTTP attempt; failed attempts are not retried. |
| `--sample-interval` | 0.1 s | CPU/RSS/I/O sampler interval. |
| `--reserve-gib` | 1 GiB | Remaining free-space reserve at which the private work stops. |
| `--keep-work` | Off | Retain this newly created synthetic workspace for investigation. |

The script checks initial inode availability and an approximate 4 KiB per file
budget for metadata/SQLite work, in addition to the free-space reserve. This is
a planning estimate, not a storage reservation or a bound on database growth.
It checks the remaining reserve while creating files, waiting for indexing,
bootstrapping, and between bounded request batches. Shared-host activity can
consume capacity independently.

## Dataset and preparation

The full default creates **1,000,000 distinct zero-byte files in total**. The
`flat` folder contains 100,000; 900,000 are distributed beneath `tree`, with 500
files per leaf and 32 leaves per branch. File names and paths use the fixed
seed `20261017`, include Korean names and long names, and have a deterministic
shape hash in the evidence. The seed fixes the corpus shape; filesystem times,
inodes, authentication credentials, and catalog IDs are runtime values.

The script invokes the candidate's `migrate` command, seeds one isolated test
account, and then creates actual regular files. It does not inject catalog,
sync, cursor, or lease records. The initial folder request occurs before its
catalog exists. The continuous `catalog-worker` then performs the full
production reconciliation and drains the durable sync projection.

Using `catalog-worker-once` repeatedly would conceal an incomplete preparation
contract at this scale: that command has a bounded number of projection
batches and also repeats full reconciliation. The benchmark instead waits for
the continuous worker's initialized namespace, clean catalog, empty projection
queue, and completion of usage observations requested by monitoring. Read-only
queries of the **private** database check readiness; a final count confirms the
expected number of current catalog files and projected sync objects.

Before measuring unchanged sync, the client traverses the complete actual v2
bootstrap over HTTP. The feed contains retained versioned events, so its event
count may exceed the number of live files. The harness applies create/update
events to a separate private client SQLite database with an 8 MiB page cache.
It verifies the fixed checkpoint, strictly increasing sequence and per-file
revision numbers, namespace-qualified identities, expected paths, and exact
one-to-one identity/path ownership. Then it streams the resulting live state
against the private server projection, checking every path, identity, revision,
size, timestamp, and final sequence. It reports event count and live file count
separately. Unexpected deletion, rename, path collision, or omission fails this
unchanged corpus.

The client replay database is preparation work, with its CPU, RSS, I/O and file
size recorded separately from repeated request latency. It never writes server
catalog, projection, cursor, or lease rows. The harness uses only cursors issued
over HTTP. The normal bootstrap lease remains in force; expiry fails the
benchmark instead of silently restarting the feed or extending the lease in
SQL. The final snapshot comparison also fails if the projection changed after
the bootstrap checkpoint.

The full flat-folder cursor walk also verifies the complete deterministic
order, exact totals, and absence of omissions or duplicates. The next and deep
request cases reuse cursors actually returned by that walk. The deep cursor is
the incoming cursor of the last available page; its offset is recorded. The
same cursors are retained across server restarts. Before a cursor workload,
the report records its hash, generation, offset, signature validity under the
unchanged fixture secret, and the current directory state. It never stores the
secret or original cursor, reissues one to conceal an error, or extends its
validity.

## Measured cases

Each round restarts only the owned server, preserving the real indexed dataset
and continuous worker. A new browser login precedes the first listing. The
worker continues running during the measurements.

| Case | What it measures |
| --- | --- |
| First unindexed folder request | One actual request before that folder's catalog exists. Its latency and resources are recorded separately. |
| First listing after server restart | One per round, after startup/authentication/monitor setup, using the persistent catalog. |
| `list-first-c1` / `list-first-c8` | Repeated first page of the flat folder at one/eight clients. |
| `list-next-c8` | Repeated second page through the actual returned cursor. |
| `list-deep-c8` | Repeated last page through a cursor obtained by walking the complete folder. |
| `sync-unchanged-c1` / `sync-unchanged-c8` | v2 requests after a fully verified bootstrap, with no mutations. Every response must be empty, settled, non-bootstrap, and retain the checkpoint. |

The `c8` suffix follows `--concurrency` if it is changed. All cases verify each
response, keep failed request statuses visible, and perform no automatic
retries. A new socket's connection time is included in its first request;
the evidence records the number of connections opened. Response JSON parsing
and correctness checks occur after the measured complete-body latency, but
contribute to client think time and overall closed-loop throughput.

## Cache and resource interpretation

**No result is described as cold-disk performance.** File creation, the initial
catalog walk, the sync bootstrap, and cursor validation heat the kernel's page,
dentry, and inode caches. No host cache is dropped. A first request without
catalog rows and a first request after a server restart represent different
conditions and are recorded separately.

Repeated cases receive one warm-up request. The candidate's normal directory
cache TTL stays enabled, so refreshes caused by TTL expiry during a sustained
case remain in the latency samples. Request rounds reuse the corpus and are
correlated; five rounds do not establish independent-host statistical
confidence. p50, p95, and p99 use the existing linear interpolation estimator,
with raw samples retained. Results with fewer than 100 samples carry an
explicit tail-sample warning.

Resource evidence separates the server, catalog worker, and Python harness:

- CPU time and percent of one core from Linux `/proc` ticks. Very short cases
  can quantize to zero; tick frequency is recorded.
- RSS before/after and the maximum sampled RSS. The process lifetime high-water
  mark is separately named and is not a peak attributed to the current case.
- Minor/major page faults and available `/proc/<pid>/io` deltas. Read bytes and
  syscall-related counters retain their native meanings.
- Host kernel/architecture, CPU affinity and count, load average, filesystem
  type/options, free bytes/inodes, and database/WAL sizes.

For the two owned Rust processes, `sqlite_temporary_files` also observes open
regular-file descriptors whose basename has SQLite's `etilqs_` prefix. This
includes files that SQLite has unlinked while keeping them open. A sample
counts each `(device, inode)` once even if the process has duplicate
descriptors. It records no descriptor targets, file names, or original paths.

| Field | Interpretation |
| --- | --- |
| `before` / `after` | Current observed TEMP files at the phase boundaries; apparent bytes, allocated bytes, unique-file count and deleted-open-file count remain separate. |
| `sampled_peak_apparent_bytes` | Largest observed sum of file lengths during this phase. |
| `sampled_peak_allocated_bytes` | Largest observed sum of `st_blocks * 512`; the 512-byte reporting unit is recorded explicitly. |
| `samples`, `incomplete_samples`, `unavailable_samples` | Coverage of the phase's initial, periodic and final probes. |
| `sampling_seconds` | Time spent on the process's TEMP descriptor probes, including boundary probes. |

The sampler pins the owned process's `/proc` directory and checks its start
time, so a reused numeric PID is not accepted as the original process. Each
probe examines at most 512 descriptor entries and checks a 10 ms cooperative
time budget. Descriptor replacement, disappearance, permission failures, entry
limits and budget exhaustion are reported. A readable but incomplete probe
marks its totals as lower bounds; an unavailable probe reports unknown totals,
not zero. The result also records whether the background sampler stopped at
the end of the phase.

These are non-atomic, best-effort observations. Short-lived TEMP files can be
missed, the entry/time bounds can omit descriptors, and a single filesystem
metadata call is not preempted by the cooperative budget. A sampled peak is
not a guaranteed filesystem high-water mark. Allocated bytes describe the
kernel's file accounting, not total physical device traffic or exclusive
space after compression, snapshots or shared extents. Deduplication is per
process and per sample; summing process totals could count a shared file twice.
The Python harness's replay SQLite work remains in its existing separate
resource and database-size measurements and is not included in this TEMP
descriptor classification.

The distinction between boundary usage and the sampled peak matters when
assessing connection retirement: a full catalog reconciliation may spill to a
large TEMP file and close it before the phase ends. Conversely, dropping TEMP
tables does not by itself prove that a pooled connection released its backing
file. The report preserves both observations without treating a zero final
value as evidence that no temporary space was needed. Probe overhead is part
of the harness's resource cost and can affect measurements on a contended host.

RSS is not proportional-set size. Adding two processes' RSS can double-count
shared mappings. Sampling can miss short peaks, and shared-host contention is
not controlled. The harness's CPU and memory are separate so validation of a
million returned records is not mistaken for server cost.

The existing administrator monitor supplies server process counters before
and after each case. Its cache is explicitly set to one second, and probes
wait beyond that interval; probes stay outside the timed request workload.
They still make their own database accesses, so the resulting counter delta
includes surrounding monitor work. Catalog **worker** counters are not
available through the server process's monitor and are never added to it.
Separate worker resource sampling and catalog-state generations describe that
activity. A per-request kernel `stat` syscall count is not available from these
counters and is explicitly marked unavailable.

## Result and failure contract

The JSON result is updated throughout execution. It contains binary identity,
parameters, corpus shape, preparation timings, protocol validation, per-round
raw latency samples, CPU/RSS/I/O, existing counters, aggregated quantiles,
declared latency target checks, and cleanup status. On error it preserves the
failed phase and partial evidence before stopping owned processes and removing
the new workspace. `--keep-work` preserves that private workspace deliberately.
Bounded, sanitized candidate-log tails aid diagnosis; credentials, response
bodies, and cursors are not included in the result.

`passed` means that the workload and response-integrity checks completed.
Latency targets are separate: the plan's 200 ms p95 targets are evaluated for
each relevant case using the worst repeated round. They remain **ineligible**
on smoke datasets or when the full scale, page size, parallelism, and five-round
conditions are absent. `scale_contract_satisfied` requires the actual full
dataset and successful catalog/projection counts.

This corpus exercises metadata and unchanged-feed scalability. Zero-byte
files do not establish file-transfer, content hashing, document extraction,
media, AV, encrypted-storage, SMB, mixed-write, power-loss, or competitor
performance. Those acceptance items remain separate in the improvement plan.

## Local harness verification, 2026-10-17

The TEMP sampler's separate regression gate is:

```sh
python3 scripts/r210_catalog_sampler_test.py
```

Its three tests passed against real local Linux `/proc` and SQLite FILE TEMP
spilling. They cover a deleted sparse file and duplicate descriptors, explicit
entry/time bounds and a mismatched process identity, and a real SQLite TEMP
file whose sampled peak remains visible after the connection closes. The
checks also ensure that paths and file names do not appear in the telemetry.
This validates the measurement mechanism; it is not a scale-performance result.

The functional smoke used the x86_64 debug candidate with SHA256
`38accdc59d270496280dcb1f92347b2390890ba95af679bfc96946809802fc6f`,
release label `r210-integration`, schema 83. The actual dataset contained 1,200
zero-byte files, including 120 in the flat folder. Two rounds, two simultaneous
clients, and 16 requests per case completed 12 workloads and 192 measured
requests with zero errors. The full bootstrap replay matched 1,200 current
catalog and sync objects. The originally issued next/deep cursors remained
valid through both server restarts with unchanged generation 3; unchanged-sync
server scope-scan counter delta was zero. Raw evidence is
`shnas-catalog-benchmark-smoke-attempt4.json` and its accompanying log. This is
**harness validation only**; the million-file target remains untested by it.

After the quota-format and catalog-scaling corrections, the same local smoke
also passed on candidate
`b3baa8d4675cd17bca635ca6d1792f474a86ea15327d3eb36b587d77a511c0de`:
12 workloads, 192 measured requests, zero errors and exactly 1,200 current
catalog/sync objects. The original next/deep cursors retained their hashes and
generation 3 across both restarts, and the unchanged-sync server scope-scan
delta stayed zero. The complete report is
[`evidence/r210-catalog-final-smoke-20261017.json`](evidence/r210-catalog-final-smoke-20261017.json).
Its own processes and private workspace were removed. Scale eligibility and
latency-target eligibility remain false; it verifies the new production HTTP
path on a small dataset, not the million-file correction's performance.

The TEMP telemetry and connection-retirement integration also passed the same
1,200-file, 12-workload, 192-request smoke on candidate
`004e16f2d9ec87608fbb15dfd190d9393dafec478d1ba470483e33264987fe9c`.
All responses passed, catalog and sync each retained exactly 1,200 live files,
and unchanged-sync server scope scans stayed at zero. The report contains 145
TEMP probes across 35 process/resource records, with no incomplete or
unavailable probes in this run. During actual worker preparation it observed
a sampled TEMP peak of 4,946,188 apparent bytes and 4,947,968 allocated bytes;
the end-of-phase current values returned to zero. This confirms that the
measurement can capture a real spill and its later release in the production
worker. The full result is
[`evidence/r210-catalog-temp-smoke-20261017.json`](evidence/r210-catalog-temp-smoke-20261017.json).
Cleanup completed. This small smoke remains ineligible for the million-file
latency targets; its sampled TEMP peak is subject to the limits above.

Earlier runs below the local managed workspace observed home/tree ancestor
ctime changes and directory mtime restoration while input files were
unchanged. The watcher correctly invalidated the namespace, and the old list
cursor failed its generation check. Another run encountered `database is
locked` at server startup. Those failures remain in the attempt2/attempt3
evidence. With a new private child under `/var/tmp`, the current candidate
completed both restarts and the same cursor workloads without either error.
The source of the workspace metadata rewriting is not established. No cursor
retry, watcher weakening, database alteration, or TTL change was used to obtain
the passing run.

## First actual million-file run, 2026-10-17

The first Oracle ARM run created all **1,000,000 distinct zero-byte files**,
including the 100,000-item flat directory, in 39.354 seconds. It then failed:
the first unindexed flat-folder request exceeded the unchanged 120-second
HTTP deadline. The measured phase lasted 120.100 seconds, used 119.9 server
CPU seconds and reached 83,709,952 bytes of sampled server RSS. It completed
no repeated listing or sync workloads, so there are **no p50/p95/p99 results
or latency-target passes** from that run.

The failed run used Linux `6.17.0-1019-oracle`, aarch64, four logical CPUs,
ext4, and candidate SHA-256
`728b921e9c9801c0e5cfbd03c8d9127a84bfe4b41b5ac9dc01f9402b87534989`.
The full parameters, resource samples, timeout, candidate log tail and verified
cleanup are retained in
[`evidence/r210-catalog-million-attempt1-20261017.json`](evidence/r210-catalog-million-attempt1-20261017.json).
The fixture stopped its own processes and removed its private workspace.

Source inspection found that directory refresh recounted all observed rows
for each changed row when deciding whether a rename identity was unique. At
100,000 newly observed entries that loop can perform 10 billion comparisons.
This is a code-level scaling defect, not a measured attribution of all request
time; the run also includes substantial SQLite work. Any candidate correction
requires the same-scale run again. Extending the timeout, pre-populating the
catalog outside the real worker/API path, or skipping the first unindexed
request would change the workload and cannot turn this failure into a pass.
