# r205 QA7 / 2026-09-18 KST

Base source: 13518f68fc9fe5daaf143fb36c5a778c458ba720.
No production application deployment, DB migration, credentials, volume or NAS data changes.
The host cleanup is separate from application changes and has exact manifests in qa7/cleanup-plan.json and qa7/cleanup-result.json.

## Improvements
- HTML release metadata now says r205-quality-qa7, not the stale r201 value. App and worker revisions advance together. Unchanged stylesheet asset identities are retained.
- The fulltext HTTP regression now uses a real 300KB-plus document, larger than the legacy small-file index budget. All original behavior assertions are retained.
- A second, unchanged small fixture proves that legitimate legacy matches remain available, without publishing stale FTS snippets. The old backend fails these checks while the QA6 backend passes.
- Add fulltext HTTP validation to CI and require its successful receipt before QA7 packaging. Package checks also retain exact backend, app and web hash verification.
- QA7 browser covers all existing 34 QA5 image scenarios, current worker cache and app hash, picker destination and real logout races.

## Cleanup boundaries
- Remove reviewed regenerable Rust incremental cache, exited shNAS build/test containers, and unreferenced public benchmark images only in initial cleanup.
- Never run broad system/volume pruning. All production volumes, NAS payloads, backups, source trees, running containers and rollback image tags are preserved.
- Cleanup receipts include before/after filesystem capacity and exact running container identity, image, start time and restart count checks. Freed bytes are measured, not summed virtual image sizes.

## Validation scope
The backend is unchanged from the QA6 optimized binary (SHA256 44448322dbe84c5e078e4004a5474a7e82a06658910b2654bde846c714f03e0b).
The Rust 513-test result is historical QA6 evidence, not a new execution in QA7.
New native HTTP and Chromium results and later image results are under /home/ubuntu/shnas-validation-r205/qa7.

## Not completed
Production cutover/rollback and remote backup restoration are not performed.
Renderer configuration presence and secret equality were checked without exposing credentials. A deeper diagnostic call was refused before execution; the extractor fault itself is not claimed repaired.
External OAuth/SMTP/push deliveries, native desktop GUI and mobile physical-device tests remain unverified here.
