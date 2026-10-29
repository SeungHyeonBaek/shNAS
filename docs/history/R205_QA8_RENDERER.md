# QA8 renderer capability alignment / 2026-09-18 KST

The old deployed renderer image was reproduced in a disposable container without
network or mounts. Authenticated `/render/text` returned 404 for TXT and RTF;
RTF to PDF returned 200. The liveness endpoint returned 200 throughout.
Converter executables were present. This is a deployed API mismatch, not evidence
that all user documents or all converter tools are broken.

## Changes
- Package the already QA6/QA7-verified static server binary with the unchanged
  converter base image, pinned by image ID. No package downloads or DB migrations.
- Readiness checks authenticated `/render/text` with synthetic bounded text and
  compares the exact versioned response. Redirects and proxy forwarding are disabled.
- Add ten health-check unit tests and 24 isolated renderer API checks covering TXT,
  UTF-8, RTF, DOCX, PDF, legacy PDF conversion, ZIP listing/member, auth and limits.
- Add a build-only reproducible packaging script with source/image/binary receipts.
- Provide a renderer-only rollout preflight that compares resolved configuration,
  retains all credentials and networks, requires no data mounts, checks converter
  idleness, backs up compose, waits for real readiness, and rolls back on failure.
  It verifies unrelated running container identities and restart counts.

## Scope
The Rust backend has not changed since QA6. Earlier 513 Rust tests are historical,
not a new execution. Main app deployment, database migration and remote backup
reauthorization are not part of this component operation. The deployment outcome
is recorded only in the runtime receipt under shnas-validation-r205/qa8; this
source checkpoint alone is not evidence that production was changed.

## Runtime outcome
Renderer-only rollout completed at 2026-09-18 13:34:56 KST. The deployed tag is
`shnas-docrender-rust:r205-qa8-verified`; the main web and core workers stay r202.
The renderer is healthy under the authenticated extraction check. All 20 other
running service identities/start times/restart counts were preserved. Live web
and catalog-worker network probes passed for TXT and RTF (four checks total).
No production DB migration or manual repair statements were issued. Previously
failed extracted documents were still 12 at the immediate read-only follow-up;
full historical reindex completion is not claimed. Remote backup recovery remains
separate. The current source compose is aligned to prevent reverting the renderer
on a later normal compose invocation; historical rollback release files are intact.

## Follow-up recovery observed
At 2026-09-18 13:39:19 KST the production fulltext table contained 26 ready
documents and zero failed documents, versus 14 ready and 12 failed before the
renderer rollout. No manual production DB updates, source changes or forced
catalog scan were used. Quick check remained ok and foreign-key violations zero.
Historical failed-job rows are audit history and were not deleted.
