# QA11 recovery evidence and request safety

Baseline: QA10 049370d19ceb17c53190f64ba1c5601d2aafa057. Core production remains
r202; document renderer remains the already-deployed QA9 component. These changes
are a candidate, not a core deployment or Google OAuth repair.

## Corrected behavior

- Recovery readiness excludes pruned snapshots, mismatched repositories/targets/
  sources and invalid/future timestamps. A successful upload is not a restore test.
- New read-only administrator endpoint `/api/v2/admin/recovery-evidence` and CLI
  `recovery-report` join successful restore drills to exactly matching retained
  successful backup runs. Missing metrics, format/size/count mismatches, future
  records and stale tests do not certify the latest snapshot.
- Report distinguishes the newest retained snapshot from the newest retained
  snapshot actually tested. Ages are measured from backup start, not artificially
  reset by a recent drill. This is evidence freshness, not an RPO guarantee.
- No remote I/O occurs in this report. It says `evidence_source=local-catalog` and
  `remote_checked=false`; no remote credentials, destinations or raw diagnostics
  are returned. Next-step text is selected from known codes.
- The snapshot is read under one read-only transaction. At most 500 schedules are
  assessed; larger catalogs are explicitly incomplete. The dedicated report API
  admits at most two concurrent report jobs and holds the permit through completion.
- Repeated pending/running drills for the same repository/target/snapshot/source
  reuse the same request. Request creation and audit insertion are one immediate
  transaction. Pending/running drill queue is bounded at 32. Completed requests
  can be tested again; their history is not deleted.
- Restore/verify request and audit insertion are atomic too. This change does not
  automatically deduplicate destructive restores or bypass existing maintenance.
- Domain entry points reject non-admin/guest/inactive actors in addition to the
  HTTP admin and CSRF checks that already existed.

## User interface

Read-only recovery panel within the existing administrator backup section shows
active schedules, missing retained backups, latest snapshots with restore evidence,
last tested snapshot/time and measured restore duration. It never uses an upload
success as evidence that restoration was tested. Missing values stay missing.
Known remediation messages are available in Korean/English. Identifiers are HTML
escaped; unknown diagnostic strings are not rendered. The panel has a 44px refresh
control, narrow-screen layout, aria-busy and status announcements. Responses are
bound to the current account and refresh generation; logout clicks clear retained
evidence. It does not introduce a new destructive restore button.

App/SW/changed stylesheet/operational-script versions and precompression are kept
in sync. Newly shipped script is loaded before the application and pre-cached.

## Tests and honesty boundaries

Seven pre-change regression tests failed on QA10. They were kept and corrected,
with additional concurrent queue and evidence cases. Full Rust suite passes 566
(542 baseline + 24 added). These counts include local encrypted restoration tests;
they are not proof of remote Google Drive recovery. HTTP report tests intentionally
seed local catalog records to isolate state-classification semantics.

The UI test for a missing restore date initially matched an unrelated valid
synthetic 1970 backup timestamp. Its selector was scoped to the exact restore-test
field; no production behavior or required assertion was removed.

No operational success counters are manually edited. No NAS payloads, backups,
production credentials, volumes or services are removed/changed for these tests.
Remote backup reauthorization, real remote restore, core migration/rollback,
large-catalog soak tests and complete worker fencing remain separate work.

Recorded success rows are trusted local worker evidence, not a tamper-proof
external attestation. A previous successful restore does not prove that a remote
object remains accessible now. Counts in a truncated report are partial.

## Production diagnostic limitation
The candidate debug recovery-report CLI exited with status 1 on the existing live
catalog. A request to retrieve the diagnostic was blocked before execution; its
root cause remains undetermined. This path was not retried through another tool
or privilege level. Synthetic HTTP and image checks are not represented as
production compatibility approval. No core deployment is permitted on that basis.
