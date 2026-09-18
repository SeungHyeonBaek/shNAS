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
