# QA9 renderer resource containment — 2026-09-18 KST

Base commit: d158d35ee710f280ab3c00d231d9f80ceff48a3f.
All initial reproduction work used disposable containers and synthetic temporary files.
Production is changed only if the separate rollout receipt says applied=true.

## Reproduced and corrected
The same eight command tests produced 4 passes and 4 failures before correction.
Timeout and caller cancellation allowed descendants to write a marker afterward;
stdout and stderr exceeded their intended diagnostic budgets without rejection.
All eight pass after correction. Full Rust suite: 527 passed / 0 failed (including
14 new process/reader/output-file regressions). Exact logs: qa9/rust-final.log.

- New render_process module drains stdout/stderr with explicit byte budgets.
- Per-converter Unix process group, kill-on-drop fallback, kill plus awaited direct
  child cleanup on error, and group cancellation when the owning future is dropped.
- Drain pipes before reaping the group leader, so a lingering inherited pipe cannot
  leave an armed guard pointing at a recycled process-group ID.
- Diagnostic stdout: 1 MiB; stderr: 64 KiB. Archive listing: 16 MiB.
- Archive member size is checked before extraction and its stream is limited to the
  declared size and output budget. Converted result files are bounded before return.
- Rendered binary-file limit defaults to 256 MiB (configurable within a bounded range).
  Plain-text extraction retains its separate existing text/truncated contract.
- Text thumbnail reads only the needed first 4096 bytes, not the entire source file.
- Input reception and the conversion phase each have a finite default 120-second
  deadline; this is not a promise of a 120-second total end-to-end request limit.
- Default two heavy requests, plus a separate two-request plain-text lane so the
  authenticated readiness probe need not wait behind Office/GS conversion jobs.
  Overload returns 503 with Retry-After, output excess 413, deadline 504.
- Bounded stdout is rejected on overflow; it is not silently truncated as success.

## Deployment plan and guards
A renderer-only preflight requires exact image hash, successful happy-path and
resource HTTP receipts, unchanged environment/networks/other services, no data
mounts, and no observed active converter. Planned envelope: 2 GiB memory, no
additional swap, CPU quota 2, PID/thread limit 256, and Docker init for reaping
adopted descendants. Compose is backed up and restored if readiness fails.
No core server image replacement or production DB migration is part of QA9.

## Limitations and evidence boundaries
Process-group cleanup is not a security sandbox for a converter deliberately
escaping its group. Container isolation/cgroups remain the outer boundary.
On async task cancellation, direct-child reaping is Tokio best-effort; explicit
error paths wait up to two seconds, then retain kill-on-drop as a backstop.
A separate old-image HTTP resource probe was blocked before execution; no result
is claimed for it. The before/after command tests above did execute.
No new overall throughput/competitor benchmark, external backup recovery, or
physical-device interoperability result is claimed. A resource ceiling may refuse
an unusually expensive conversion instead of allowing it to exhaust the host.

## Reference semantics
Tokio 1.53.1 Command/Child documentation: kill_on_drop, process_group, wait.
Docker resource constraints: memory-swap equal to memory prohibits extra swap.

## Observed rollout outcome
At 2026-09-18 16:47:14 KST the renderer-only update completed successfully.
Image: shnas-docrender-rust:r205-qa9-verified. Memory and memory+swap both
2147483648 bytes; NanoCpus=2000000000; PidsLimit=256; Init=true. Authenticated
readiness healthy. All 20 other service identities/start/restart counts unchanged.
Live web and catalog-worker TXT/RTF probes passed 4/4. Read-only DB check:
26 ready fulltext documents, zero failed, quick_check ok, foreign-key violations0.
Main/core services stay r202. Eight active backup schedules remain failed.
No manual DB writes/migration, credential changes or user data cleanup was done.

A deployment preflight initially rejected resolved memory values represented as
digit strings. A strict nonnegative integer-byte normalizer plus six unit tests
was added; the exact 2 GiB comparison and runtime cgroup checks remain required.
Unknown units, floats, booleans, whitespace and non-ASCII digits are rejected.
This was a deployment-check type mismatch, not a renderer application failure.
Current source compose is aligned to the deployed tag and limits. Historical
QA8 image and pre-rollout compose remain available for rollback.
