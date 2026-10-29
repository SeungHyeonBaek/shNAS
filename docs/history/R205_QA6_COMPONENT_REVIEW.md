# r205 QA6 component review and fulltext repair

Date: 2026-09-18 KST. Branch: improve/r205-20260917. Base commit: a15bfa00847f292412445425506ff005b35cca35.
Evidence root: /home/ubuntu/shnas-validation-r205/qa6.
Production is not deployed or modified. The existing QA5 runtime image is not the new backend binary.

## Scope and method

The current Rust module inventory, major clients, production service configuration and existing behavior-test inventory were compared. This is component-level review plus targeted source review and executable regression testing, not proof that every line or real device is correct. Rust test declarations by module are not line/branch coverage. External providers and physical disk/phone/desktop devices were not exercised end to end.

The pre-change Rust test executable was freshly executed: 505 passed, 0 failed. The modified source was rebuilt and all 513 tests passed, including eight new fulltext tests. The optimized native build succeeded. Runtime: 2.2.3, schema 73, SQLite 3.53.2, source sha256:324d3da722f39883ba6bdced87119eb0e241e02061e088f008f3dbf0f9cb7c67. Native executable SHA-256: 44448322dbe84c5e078e4004a5474a7e82a06658910b2654bde846c714f03e0b.

## Implemented repairs in rust/src/fulltext.rs

1. Share the supported extension inventory between extraction checks and SQL filtering. Filter unsupported file types before the queue batch LIMIT so a prefix of binary files cannot indefinitely starve later supported documents.
2. Publish queued document state and its extraction job in the same BEGIN IMMEDIATE transaction. A worker cannot finish in the gap and have its ready state overwritten by a separate queued-status commit. A failed enqueue rolls back the document update too.
3. Restrict FTS results to extraction records whose size, mtime, ctime, device and inode match the current live catalog record. This addresses the interval after catalog invalidation and before new text extraction; it is not a claim of instantaneous discovery of every external filesystem edit.
4. Fence successful/failed worker result publication with the job owner, fence and nonexpired lease. Failure handling uses the original catalog identity rather than borrowing a newer source identity after awaiting extraction.
5. Repair orphan queued document state when no active job exists. Preserve existing active jobs and stop silently re-creating exhausted failed jobs until source identity changes. This does not repair an unavailable document converter.

Four initial regressions produced 1 pass and 3 failures on the old source. The expanded eight tests pass. They cover stale text, unsupported-prefix starvation, atomic publication, intact ready state, stale workers, transaction rollback, orphan repair and exhausted retry preservation. Their temporary fixtures never use production data.

## Component verification

- Storage, auth, permissions, upload, encrypted vault, WebDAV, synchronization core, backup/restore, SMTP, push, federation and database logic are represented in the 513-test executable. Their external services and OS integrations are separate validation scopes.
- Twenty existing frontend suite runners were executed. Nineteen succeeded; the guest-actions suite reaches a stale release-metadata assertion (HTML meta r201 versus v205 QA5 worker). The assertion was retained.
- Player UI 94/94; gallery layout 9/9; vault list 41/41; gallery thumbnails 20/20; Android web bridge contract 22/22; mobile navigation 52/52; Office title 12/12; PIM UI 21/21; Google Calendar UI 15/15; calendar UI 41/41; guest folder upload 10/10; backup-source-owner UI 7/7; existing shared/gallery UI 37/37; operations UI 12/12; upload intent 24/24; transport 36/36; operations/vault races 6/6 each; shell assets 49/49.
- Final optimized native executable: existing HTTP/migration 17/17, quota error/limit 7/7, actual Chromium behavior 25/25, architecture check passed. No unhandled browser exceptions recorded.
- Android testDebugUnitTest and lintDebug succeeded using installed JDK 17 and the existing x86-64 SDK AAPT2 in a limited, network-disabled build container. Unlike the preexisting wrapper, the validation wrapper does not mount the whole home or production data. Initial JRE/compiler and AAPT2 platform/naming failures remain in the evidence logs. No APK was deployed or tested on a physical device. Detailed JUnit/lint counts are recorded separately.

## Production observations, read-only

DB quick_check: ok; declared foreign-key violations: zero. Eight active, nondeleted backup schedules all report failed. Last successful scheduled backup finish: 2026-09-10 21:40:57 KST; most recent failed finish observed: 2026-09-17 21:37:41 KST. notification_events had zero rows. External reauthorization and actual restore remain unverified in this iteration.

The observed job history contained 24,110 failed jobs: 24,109 fulltext.extract and one catalog.reconcile. The fulltext failures span only 13 deduplication keys. Twelve current fulltext documents were failed (10 extract-failed, 2 extractor-unavailable), with 14 ready documents. This is consistent with the preexisting exhausted-job re-enqueue path. No historical job records were removed. No mismatched ready FTS/catalog identities were observed at that production snapshot; the stale-result issue was demonstrated with synthetic fixtures, not asserted as a current production incident.

Expired running-job leases, expired reservations and expired unfinished upload sessions each counted zero in the read-only snapshot. This is not a proof that every operational state is healthy. Selected core containers still have no individual memory/CPU/PID ceilings; non-web roles lack healthchecks; the maintenance controller still runs as root with the Docker socket. Root filesystem use was approximately 86 percent during review.

## Open checks and restrictions

- The new diagnostic scripts/r205_fulltext_http.py reports 8/9 on the development binary. Its stricter stale-result assertion is not isolated from the separate small-file catalog search_text index: the response is a metadata hit with no stale FTS snippet. The original physical file remains unchanged in this simulated catalog-revision test. The test-isolation modification request was blocked before execution. Do not suppress the failure or report 9/9.
- The HTML release metadata correction and QA6 packaging preparation request was blocked before execution. No alternative path executed it. The old meta value and corresponding failed frontend check remain.
- No QA6 runtime image, production DB migration, service replacement, gateway change, remote Git push or physical-client deployment occurred.
- No new comparative throughput measurement was made. Preventing repeated terminal-job creation is a structural workload reduction, not a measured percent speedup.
- Actual backup restoration, provider reauthorization, mail/push delivery, every Office/HWP format, Safari/iOS, native desktop GUI/keyring integration and destructive physical storage operations remain outside this run's completed validation.

Raw logs, JSON, manifests, helper scripts and synthetic failure evidence remain under the evidence root. Production stays on r202 until a separately validated deployment.
