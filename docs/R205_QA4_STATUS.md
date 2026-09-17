# r205 QA4 — 2026-09-18 KST

Not deployed. No production DB, service, credential or gateway changes.
Base: a797dcb7ea3dddb5e6e952d434adc95e481a4fde.

## Completed changes
- Rebuild and verify all 58 gzip artifacts, eliminating stale app.js.gz.
- Advance application URL and worker cache identity together. Add a 49-check startup asset consistency gate.
- Preserve the existing UI checks while updating their expected worker revision.
- Add direct-transport controlled race tests and a CI release gate.
- Prepare a build-only QA4 package containing the earlier QA3 upload/quota fixes, matched native executable and full per-file asset provenance.

## Known blocker
Direct-upload transport test: 8/22 pass; 14 failed scenarios, not 14 independent server vulnerabilities. Real production credentials and external endpoints are never used. A defensive implementation request was blocked by the tool before execution. No alternate path retried it. The implementation remains unchanged. This image is diagnostic QA only, explicitly not release-approved.
The failure families include late capability publication, old promise cleanup affecting a newer request, and stale-session fallback/body processing. The previously repaired upload intent/preflight tests remain distinct and pass 24/24.

## Validation
Native HTTP/migration 17/17 and browser 25/25 rerun successfully. The QA4 browser extends this with worker-controlled-page and cached-application content hash assertions. Image and performance results are stored separately in /home/ubuntu/shnas-validation-r205/qa4.
Rust backend unchanged from QA3; the 505-test history must not be presented as a new execution here.
