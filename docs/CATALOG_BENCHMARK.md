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

## Second actual million-file run: failed preparation deadline

The second Oracle run also **failed the unchanged benchmark contract**. It
created all 1,000,000 real zero-byte files and completed the first unindexed
100,000-file folder request, but the production worker did not settle within
the 3,600-second preparation deadline. The measured initialization-and-projection
phase lasted **3,600.677751 seconds** and ended with
`continuous worker did not settle within preparation deadline`. The formal
result is `passed=false`, with **zero repeated workloads and zero
first-after-restart observations**, in
[`attempt 2 final evidence`](evidence/r210-catalog-million-attempt2-20261017.json).

This Oracle ARM debug run used candidate SHA-256
`1324c9ddebabcbd123a4ebe56984e7645918e3b7b4b592e9fc5849f3d5b78067`,
source revision `candidate-dcdaa60e-deltaf89b7d4b`. It includes the directory
rename-candidate and indexed legacy-ID corrections, but **does not include the
later TEMP batching or private 16 MiB main-cache changes** described below.
It is not a million-file result for integration commit `fb749d93` or the later
local binary.

The first unindexed folder request completed in **100,705.984 ms
(100.706 seconds)**. This is one complete
HTTP sample, with the operating-system cache already heated by corpus creation.
It is neither a repeated-request percentile nor a cold-disk measurement. The
first run's 120.100-second value was a timeout, so it is not a completed
baseline from which to calculate a request speedup. The server used 93.46 CPU
seconds during this phase, with sampled peak RSS of 88,211,456 bytes. The
earlier snapshot of this completed phase remains preserved as
[`attempt 2 first-phase evidence`](evidence/r210-catalog-million-attempt2-first-phase-20261017.json).
The formal final result includes the same phase and full process counters.

The failed preparation interval includes filesystem observation, catalog
publication, quota work, sync projection and readiness polling. Its worker
process counters are recorded separately from the server and harness:

| Worker initialization-and-projection measurement | Observed value |
| --- | ---: |
| Elapsed seconds | 3,600.677751 |
| Worker CPU seconds | 2,689.64 |
| Sampled worker peak RSS, bytes | 294,920,192 |
| Logical `rchar` bytes | 105,404,043,879 |
| Logical `wchar` bytes | 360,535,387,875 |
| `syscw` | 242,918,235 |
| `write_bytes` | 415,766,978,560 |
| `cancelled_write_bytes` | 361,330,896,896 |
| Sampled SQLite TEMP peak apparent bytes | 2,345,470,956 |
| Sampled SQLite TEMP peak allocated bytes | 2,345,291,776 |

These logical byte counters, `write_bytes` and `cancelled_write_bytes` are
different measurements. They are not actual physical-media write totals and
are not subtracted to construct a net-write claim. The worker's 35,601 TEMP
probes included seven incomplete samples and no unavailable samples; the
recorded peaks can miss transient files and remain subject to the bounded,
non-atomic sampler limits above. Apparent and allocated peaks need not occur
at the same instant. The phase's final TEMP sample still found 1,234,079,744
apparent bytes and 1,234,092,032 allocated bytes in two deleted but open files.
That sample was taken **before process termination**, so it does not establish
that TEMP files leaked after exit. The formal result contains server and
harness measurements separately; their peaks are not added to the worker peak.

### What the failed preparation establishes

Whole-worker preparation remained incomplete in the retained read-only
observation at **16:21:05 UTC on 2026-10-17**. Committed namespace state and
`catalog.scope-reconciled` events confirm that the main catalog had published;
the home event reported 1,001,859 observed entries, including directories, and
901,859 changes. At that observation there were 256 projected sync objects,
999,744 dirty sync IDs and a running quota-observation job. The separately
attempted live-file COUNT was interrupted by its two-second read budget and
does not verify final cardinality. See the independently retained
[`worker observations`](evidence/r210-catalog-worker-observations-20261017.json).

These side observations supplement the formal failure; they are not separate
phase timings. An earlier reader state that has not changed cannot distinguish TEMP
staging from an uncommitted main transaction. Later committed catalog state
also does not establish that quota work and sync projection have finished.
The worker awaits one quota job after a 256-ID sync batch, so a temporarily
unchanged projection count does not by itself identify a blocked SQLite writer
or slow projection SQL. The complete preparation interval must not be
attributed solely to the main catalog merge. The initial startup full-reconcile
path has no durable catalog-job lease; later queued catalog work follows a
different leased path and was also present during this run.

A later side observation at **16:25:25 UTC** found the blocking worker thread
in kernel state `D` at `__wait_on_buffer`. The quota job had no recorded update
since its 16:17 claim, and its 300-second lease timestamp had passed. This is a
separate quota-job observation from the unleased startup catalog reconciliation.
It does not provide a Rust call stack, identify a particular filesystem/device
fault, or establish that preparation is a CPU-only bottleneck. These details
are retained in the same worker-observation evidence; priority and benchmark
deadlines were unchanged.

The final bounded log tails contain repeated `database is locked` errors from
upload reconciliation, catalog jobs, quota observations and fulltext jobs, plus
`catalog-observation-changed`. They establish observed contention and an
observation rejected by its consistency check; they do not identify one SQL
statement or one hardware fault as the cause of the entire failed preparation.

The private database examined after the worker stopped still had home catalog
generation 1, change sequence 4, `dirty=1` and `full_required=1`, while the watcher
reported `healthy`. Home sync remained `initialized=0` with 256 projected
objects. A queued `catalog.reconcile` job had reached running state, another
catalog job was queued, and a quota job was queued after its first attempt.
These records show that the later queued path cannot be excluded by reasoning
only about the unleased initial scan. They do not establish which event caused
sequence 4 or prove that a catalog lease expiry caused the final timeout. This
post-stop state is retained in the separate
[`attempt 2 cleanup evidence`](evidence/r210-catalog-million-attempt2-cleanup-20261017.json).

The run did **not** reach successful worker readiness, the complete million-file
v2 HTTP bootstrap, the full 100,000-item cursor walk, server-restart observations
or repeated request measurements. There are no repeated p50/p95/p99 results,
no completed scale contract and no latency-target passes. Creating the corpus
and completing one first-folder request do not satisfy the readiness contract.
HTTP/preparation deadlines, original cursor validation, normal directory TTL,
bootstrap lease and no-retry rules remained unchanged.

The harness stopped its owned processes and, because `--keep-work` was used,
recorded `workspace_removed=false`. That original record is preserved. Separate
cleanup verified that the owned processes were absent, removed only the private
fixture in 15.715885 seconds and recorded completion at **16:52:43 UTC**. The
linked cleanup evidence reports `workspace_removed=true`; no production data
was used or deleted.

## TEMP staging batch validation

The next local candidate groups only the three fixed, explicitly TEMP-qualified
staging INSERTs in DEFERRED transactions. A batch rotates after at most **1,024
SQL statements**, including every term INSERT. Estimated input bytes (4 MiB)
and age (250 ms) are checked cooperatively between operations; they are not
hard syscall or SQLite execution deadlines. The batch closes before lease
heartbeats and before the unchanged final main-database publishing transaction.
An unfinished batch rolls back on error or unwinding, and the outer staging
guard removes previously committed TEMP shadows before connection reuse.
The final root, change-sequence and lease fences remain in the atomic main
publication. No database schema, index or persistent durability setting changes
are part of this batch correction.

This TEMP-only source passed the complete local Rust suite: **897 passed,
0 failed and 2 explicit environment-only ignored tests, 899 total**, in 145.39
seconds. All six staging tests passed, including real disk TEMP spilling while
another connection writes the main database, a blocking IMMEDIATE control,
SQL-statement rotation, error/unwind cleanup, and rejection after a newer
sequence or signed root publication. All 98 recorded Rust/Cargo inputs and the
test executable remained unchanged. The compile took 71 seconds and the
architecture gate retained 426 direct opens against the unchanged ceiling of
431. The exact source and results are in
[`evidence/r210-catalog-batch-local-20261017.json`](evidence/r210-catalog-batch-local-20261017.json).

That whole-suite result precedes the separately proposed full-reconcile main
cache adjustment. Its general application build was deliberately paused before
that next candidate, so this record claims neither a later candidate's whole
suite nor its HTTP or million-file performance. The original request deadlines,
cursor checks, TTLs and scale criteria remain unchanged.

### Supporting TEMP model and its different batch unit

The isolated local Python SQLite 3.53.1 x86_64
[`TEMP model`](evidence/r210-temp-batch-model-20261017.json), with its
[`source snapshot`](evidence/r210-temp-batch-model-20261017.py), inserted
12,000 deterministic shuffled metadata rows and five terms per row. Its batch
unit was **1,024 files, up to 6,144 INSERT statements**, producing 12 explicit
transactions across 72,000 INSERTs. The product's 1,024-SQL-statement limit is
stricter; the model's percentage changes must not be assigned to that product
implementation.

| TEMP model with unchanged default caches | Per-INSERT autocommit | DEFERRED batch of up to 1,024 files |
| --- | ---: | ---: |
| Elapsed seconds, one run per setting | 0.390872 | 0.219125 |
| Logical `wchar` bytes | 137,441,280 | 75,033,784 |
| `syscw` | 33,555 | 29,965 |
| `write_bytes` | 10,035,200 | 34,062,336 |
| `cancelled_write_bytes` | 0 | 24,023,040 |

This model supports reducing repeated TEMP transaction overhead: logical write
volume fell by about 45.4%, while `write_bytes` increased and cancellation was
separately recorded. It does not prove lower physical media writes or an
application speedup. The independent locking control held a real disk TEMP
write transaction open while a second connection committed a main INSERT and
sequence change; a main IMMEDIATE transaction instead returned SQLITE_BUSY to
the other writer. Product regressions then exercised the actual Rust cleanup
and root/sequence publication boundaries.

The model has one run per setting in a fixed order, no kernel-cache flush and
no filesystem walk, complete main merge, watcher, quota or sync projection.
Its additional 2/16 MiB **TEMP-cache** cases are auxiliary model observations:
they are not the product's later **main-cache** change, and no product TEMP
cache enlargement was applied. The small TEMP working set could fit in 16 MiB.
The sampled application peaks and the model's end-of-loop TEMP snapshots are
different measurements. Python SQLite 3.53.1 x86_64 and the candidate's bundled
SQLite 3.53.2 ARM debug runtime are also different execution environments.

## Private main-cache candidate and supporting model

`DbConnection::prepare_catalog_observation()` retires the connection **before**
setting only its `main.cache_size=-16384`. The production full-reconciliation
wrapper is its sole application call site. The 16 MiB value is an advisory
SQLite page-cache target, **not a hard RSS or total-memory limit**. This handle
closes after success, error or unwinding instead of retaining its larger cache
and TEMP backing files in the ordinary pool. Existing SQL shadow cleanup is
still performed; connection retirement does not replace it.

Ordinary connections, the first unindexed-directory HTTP refresh, the TEMP
cache, WAL, synchronous FULL, secure deletion, foreign keys, schema and indexes
retain their previous behavior. Cache spilling remains enabled; its effective
main threshold may change with cache size. No environment mutation, root
bootstrap change, TTL/lease extension or publication-fence change is part of
this candidate. Fulltext scheduling remains in its existing position after
the main catalog commit.

The standalone benchmark gives both owned processes a private on-disk TMPDIR.
Compose instead gives only `catalog-worker` a dedicated disk volume at
`/var/tmp` through `SQLITE_TMPDIR`, preserving its separate 32 MiB `/tmp`
tmpfs. That deployment location and the per-connection main cache solve
different resource problems. A standalone result is not proof that every
service's container TEMP limits are sufficient; earlier container-volume
verification is retained in the
[`Docker TEMP evidence`](evidence/r210-catalog-temp-docker-20261017.json).

### Exact main INSERT model

The separate local
[`main-cache model`](evidence/r210-main-cache-model-20261017.json),
[`source snapshot`](evidence/r210-main-cache-model-20261017.py) and
[`scope notes`](evidence/r210-main-cache-model-20261017.md) record the exact
source hashes. Four fresh Python SQLite 3.53.1 x86_64 processes used the cache
order 2, 16, 16, 2 MiB. Each prepared the same 12,000 synthetic metadata rows and
60,000 terms, then executed the actual bulk catalog and terms INSERT SELECT
statements inside one main IMMEDIATE transaction. Relevant table definitions,
all current indexes and the three catalog-to-dirty-ID triggers were extracted
from the recorded product source.

| Main-transaction process counters, mean of two cases | Main cache 2 MiB | Main cache 16 MiB |
| --- | ---: | ---: |
| Logical `rchar` bytes | 1,105,889,374 | 87,784,378 |
| Logical `wchar` bytes | 1,035,988,636 | 101,011,952 |
| `syscw` | 272,951 | 47,216.5 |
| `write_bytes` | 84,541,440 | 97,200,128 |
| `cancelled_write_bytes` | 3,174,400 | 15,872,000 |

The two cases at each setting were close in logical I/O: mean logical writes
fell 90.25% and write syscalls 82.70%. The process `write_bytes` counter again
**increased**, and cancelled bytes remain separate. None of these counters
represents actual media writes or a derived net-write total. RSS immediately
after the transaction was about 29.64 MB versus 45.93 MB; final databases were
about 40.55 MB at both settings, larger than either cache target. RSS snapshots
and process high-water readings include fixture preparation.

Compilation could run concurrently, so elapsed times are descriptive and do
not establish a speedup. The model omits the surrounding reconciliation,
directory aggregation, quota, fulltext and sync projection. It starts with new
target rows and an empty legacy table; actual random file IDs vary between
cases despite identical metadata and input order. Main/TEMP file I/O is not
separated by VFS tracing. TEMP staging occurs before the measured main
transaction, and connection-close I/O is recorded separately after count and
foreign-key verification. These results support testing a bounded connection
cache in the real application; they neither predict million-file latency nor
identify the dominant phase of the separate failed Oracle attempt.

### Validation belongs to the later source

The source that includes both TEMP batching and the scoped main cache compiled
**900 tests**. Its selected `catalog::` tests passed **40/40**, and
`db::temp_lifetime_tests` passed **2/2**, for **42 selected passes with no
failures or ignored cases**. The latter verify unchanged existing/new ordinary
connection defaults, retained TEMP and durability settings, active spilling,
and actual SQLite destruction after success, error and unwind. All 98 recorded
Rust/Cargo inputs remained unchanged during these checks. This is a selected
local result for the later source. It remains separate from both the earlier
full 899-test suite and the subsequently completed 900-test CI result below.

The later test executable SHA-256 is
`312d6dfc7628f315b77ff807848767fc5ad1aecca0500bbd0637b1b15bec9e5f`.
The corresponding general x86_64 debug binary is
`e592bcda67f9d62a5c4f191ba3074dcf035a0594392192ef4d6756b360bd59a5`.
Its selected validation and source identities are retained in
[`cache-candidate local evidence`](evidence/r210-catalog-cache-local-20261017.json).
That evidence verifies the changed source hashes against integration commit
`fb749d93f6ce810ee097488b5516aed5b04dc713`; the local general binary's actual
runtime source-revision string remains `uncommitted-candidate`. The hashes bind
the tested inputs without rewriting that reported identity.

The corresponding
[`small production HTTP smoke`](evidence/r210-catalog-cache-smoke-20261017.json)
also completed: 1,200 real zero-byte files, 120 in the flat folder, two rounds,
two clients, 16 requests per case and 50 entries per listing page. All 12
workloads and **192 measured requests passed with zero errors**; final catalog
and sync counts were exactly 1,200. Originally issued next/deep cursor hashes
and generation 3 survived both server restarts, unchanged-sync server scope
scans were zero, and owned-process/workspace cleanup completed.

The smoke recorded 145 TEMP probes across 35 process/resource records, with
no unavailable or incomplete samples. Actual worker preparation showed sampled
TEMP peaks of 4,942,524 apparent bytes and 4,947,968 allocated bytes, returning
to zero at the phase boundary. These are small-fixture observations subject to
the sampler limits above. Scale and plan-listing eligibility remain false;
the smoke does not demonstrate a million-file speedup or latency-target pass.

### Completed CI and Oracle ARM validation for `fb749d93`

GitHub Core run **39050127121** subsequently completed successfully for exact
commit `fb749d93f6ce810ee097488b5516aed5b04dc713`. The ordinary Rust suite
completed with **900 tests: 898 passed, 0 failed and 2 explicitly ignored**, in 209.84
seconds. The ignored tests require real FFmpeg conversion and Linux Landlock
kernel isolation; they are not counted as passes. All subsequent Core steps
also succeeded, including the HTTP, UI, recovery and official sync-client
checks. This completed result and its source-log summary are retained in
[`fb749d93 Core CI evidence`](evidence/r210-github-success-fb749d9-20261017.json).
The earlier 42 selected local passes remain a separate validation event.

A separate Oracle ARM debug build for that same commit completed in
**103.173064 seconds**. Its 98 recorded Rust/Cargo input hashes matched the
commit and remained unchanged during the build. The new binary SHA-256 is
`4f3cf5c1e2326f1c0d8e1118d4b244c4e473fddf24d07129d5dc4cb7c02eec32`.
Its runtime reports the exact full commit, `r210-integration`, schema 83 and
SQLite 3.53.2. Build identity, inputs and the actual runtime response are in
[`fb749d93 ARM build evidence`](evidence/r210-arm-fb749d9-build-20261017.json).

That new ARM binary then passed a separate small HTTP smoke in a private
fixture with 1,200 real zero-byte files, 120 in the flat folder, two rounds, two clients,
16 requests per case and 50 entries per listing page. All **12 workloads and
192 measured requests passed with zero errors**. Final catalog and sync counts
were exactly 1,200, unchanged-sync server scope scans were zero, and both owned
process and private-workspace cleanup completed. The whole smoke runner took
**44.624356 seconds**; this is the small fixture's overall time, not a request
latency percentile. Its exact command and deadlines are preserved in the
[`ARM smoke run record`](evidence/r210-catalog-fb749d9-arm-smoke-run-20261017.json),
and the full measurements are in
[`ARM smoke result`](evidence/r210-catalog-fb749d9-arm-smoke-20261017.json).
The result SHA-256 is
`abd2d0d5ad70436177d930349f8f6850c8241c26b2f25d096e8a136468a896db`.

This ARM smoke has `scale_contract_satisfied=false` and
`plan_listing_conditions_satisfied=false`; latency-target eligibility is false
and target verdicts remain unset. **No million-file run of the new `fb749d93`
ARM binary has been performed in this record.** The original ARM `1324...`
failed million-file attempt measures the earlier source. The newer source's
complete scale/readiness, HTTP bootstrap, repeated request and latency-target
contract still requires its own unchanged full run. CI and these ARM checks
do not replace that outstanding measurement.

### Remaining queued full-reconciliation lease risk (T06)

Startup and periodic full reconciliations pass no durable catalog-job lease.
The queued `catalog.reconcile` path instead holds a 120-second lease. It renews
during staging, but a long final main IMMEDIATE publication prevents an
independent connection from committing a heartbeat. The current final lease
check rolls back publication if the lease has expired; recording job failure
can also report a lost lease, leaving subsequent recovery to retry the job.
The TEMP batch and private-cache changes do **not** resolve this path. This
120-second catalog lease must be distinguished from the unleased initial scan
and the separately observed 300-second quota lease. Later queued catalog work
was present in attempt 2, but the retained observations do not establish this
lease risk as the cause of its failed preparation.

T06 therefore still needs a design for bounded atomic publication: for example,
prepare a generation and switch its visibility in a short fenced transaction,
or bound work so an unexpired, still-owned lease can be renewed within the
publishing transaction's time budget. Either design must preserve root,
sequence, ownership and atomic-visibility guarantees. No such lease renewal,
SQL/index change, extended TTL or weakened expiry check is implemented here.
The current checks and recovery behavior are in
[catalog.rs](../rust/src/catalog.rs) and [jobs.rs](../rust/src/jobs.rs).

### Remaining worker progress and readiness gaps (T06)

In [workers.rs](../rust/src/workers.rs), `run_catalog` awaits a catalog-job batch
and up to 256 sync IDs, then awaits a whole quota-observation job before reaching
the next catalog repair or sync batch. The quota quantum limits the number of
jobs, not the duration of one filesystem walk. A long quota task therefore
holds up later work in this loop. Its 300-second lease is a claim/publication
fence, not an execution timeout that stops the blocking task.

In [files.rs](../rust/src/files.rs), quota heartbeat attempts run in the walk's
callback before regular-file metadata reads. A blocked filesystem or database
operation can delay that callback. If renewal fails, the callback sets
`lease_lost`, but the code checks that flag only after the scope and optional
vault walks finish. Final root, sequence and lease checks still protect
publication; they do not make a lost lease stop enumeration promptly. A
fallible observation callback could stop subsequent work after a failed renewal.
Separately, supervising at most one in-flight quota task while the catalog loop
progresses is a candidate for task isolation. Either change must retain the
real work permit until the blocking operation actually exits, preserve shared
resource limits and prevent overlapping replacement tasks. A timeout around a
blocking-task handle alone cannot safely provide those guarantees. These are
remaining design candidates, not changes applied or validated in this record.

Readiness also requires catalog repair to finish. In
[catalog_watcher.rs](../rust/src/catalog_watcher.rs), startup registers watches
and then requests a recovery pass to cover the gap after the earlier scan.
Watcher health describes registration; it does not clear `dirty` or
`full_required`. In [sync_feed.rs](../rust/src/sync_feed.rs), `project_pending`
selects IDs only for namespaces with `full_required=0`. Marking a sync namespace
initialized additionally requires a completed catalog scan, `dirty=0` and an
empty dirty-ID queue. Moving sync projection to another task alone therefore
cannot drain a namespace that still needs a full catalog repair. The healthy
watcher and unfinished catalog/sync state in attempt 2 are consistent with
these distinct conditions; the exact source of its change-sequence increments
remains unestablished.

TEMP batching and the private main cache address measured SQLite overhead;
they do not complete these worker-progress or readiness changes. The later
source still needs its own unchanged full-scale run. Extending job TTLs,
skipping quota work, clearing dirty flags or bypassing publication fences is
not evidence of satisfying that contract.
