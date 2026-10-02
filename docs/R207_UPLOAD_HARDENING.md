# shNAS r207 upload hardening

## Changes

The upload.shnas.cloud virtual host no longer forwards any API, including resumable and Vault APIs. Its static APK remains available. API requests receive 404 so older SPA clients with a cached direct capability fall back to the primary origin. The primary gateway advertises {"v":1,"enabled":false} for upload-token and rejects the retired u1 bearer format. Compose fixes NAS_UPLOAD_PUBLIC_BASE to the empty string, independent of any stale .env value. The backend also rejects previously issued upload tokens whenever this configuration is disabled.

Normal cookie authentication, CSRF, intentionally public Shared, guest file PINs, path validation, login protections, and user data are retained. The shared host's other applications and TLS virtual hosts are not changed. This is retirement of API routing, not removal of the public IP, DNS record, or the entire port 443 listener.

## Session isolation without a schema migration

Guest upload IDs contain a purpose-separated HMAC of the authenticated session cookie plus a fresh 192-bit random identifier. The cookie itself is never disclosed. IDs remain URL-safe and below 128 characters. PUT (plain and parallel), GET/status, complete, cancel, idempotency lookup, duplicate create, and stale-destination recovery validate the session binding. Guest idempotency keys are independently session-scoped. Registered users retain account-level cross-device resumption.

Previously created guest uploads without a binding fail closed: an unfinished guest transfer may need to be added again in the browser. Completed files and their PIN credentials are not removed. Old internal temporary files remain subject to the existing expiration/reconciliation mechanism. This does not bind a completed public Shared file to a private guest session or make public files confidential.

## Admission limits

| Layer | Limit |
| --- | --- |
| Gateway create requests | Per IP 2/s, burst 8; all IPs 10/s, burst 20 |
| Gateway upload API traffic | Per IP 20/s, burst 40; all IPs 80/s, burst 80 |
| Active proxied upload requests | Per IP 8; all IPs 64 |
| Resumable/Vault request body | 40 MiB per HTTP request, not total file size |
| Active resumable sessions | Per guest session 8; all guests 64; per registered user 32; global 256 |

The resumable admission count and INSERT share an IMMEDIATE SQLite transaction and survive process restarts. Rejected capacity admission releases its quota reservation and does not create the requested directory. Existing byte quotas, storage-space checks, and expiration are not disabled. Duplicate idempotent requests do not consume a new session. Gateway tests use an isolated echo backend, not the production data path.

These bounds reduce exposure but do not constitute volumetric DDoS immunity or an unlimited storage-abuse guarantee. Shared remains intentionally public. Rate limits may affect many users behind one NAT; monitor 429 responses before adjusting them. Larger files should use the supported resumable chunks (4--32 MiB). Long-running full-file legacy PUT clients are not covered by a claim of large-file regression testing.

## Verification and deployment evidence

Evidence is recorded under artifacts/r207/ and completed deployment results are appended after validation. No production load test, password guessing, token signing-key search, user file deletion, or account-password change is part of this patch. Only configuration/source rollback copies are created; production data backups are not created by this task.


## Completed deployment record (2026-10-03 KST)

Deployment completed at 2026-10-03 00:51:10 KST (2026-10-02 15:51:10 UTC). Seven core containers run `shnas-rust:all-features-20261003-r207-upload-security`. Live HTTP health reports `r207-upload-security`, `status:ok`, and `db_quick_check:ok`; the service is not in recovery read-only mode. No database schema migration or user-file removal was performed.

The optimized binary source revision is `578329b8da4112db36df8a87e9b23c23cd0d1c06`. Its SHA-256 is `431d9919ba4b6461556b38a30822fafe5809706a29b57049e4c08aadb35b29a4`; the production binary was checked against this exact tested value. The following test-only commit is `bf761b11d10159584058ddb60082559f266811d8`.

All 583 Rust tests passed, as did 29 HTTP checks against the optimized binary in disposable loopback processes (12 upload security, 8 foundation, 9 prior security). Both plain and part uploads completed with verified bytes, and download-ticket body integrity passed. An initial test-fixture failure was caused by an omitted nginx X-Accel frontend; the final fixture explicitly selected application streaming with NAS_HTTP_OFFLOAD_FILES=0 and NAS_DIRECT_DOWNLOAD=1. Production download configuration was not changed.

A separate disposable nginx/echo fixture verified 429 plus Retry-After, retired-token rejection, disabled capability advertisement, unrelated-route availability, and 413 before an oversized body was sent. This was not a production DoS/load test.

External GET/HEAD checks after nginx containment but before the backend rollout confirmed the origin API returned 404, upload-token returned enabled:false, the public health endpoint was healthy, and the APK remained 200. Additional external checks after backend rollout were blocked by the tool; final post-rollout confirmation is the internal production health, all seven running containers, and matching binary hash. Do not describe an external production create/PUT/complete test as completed.

Known cosmetic metadata mismatch: `shnas version-info` still reports the previous release label from `rust/src/operations.rs`. Its source revision and the actual binary hash identify the new build; HTTP health reports r207. This is a label mismatch, not a rollback to the old binary.

Rollback copies are `/home/ubuntu/shnas-deploy-backups/r207-runtime-CeLHQaXb` (compose/runtime manifest) and `/home/ubuntu/shnas-deploy-backups/r207-origin-SFnFXY0F` (nginx configuration). These are configuration backups, not data backups. A rollback to pre-patch ingress would reopen the reported path; retain the disabled direct route and empty NAS_UPLOAD_PUBLIC_BASE during any application-only rollback.

Evidence is retained in `artifacts/r207/deployment.json`, `verification-summary.json`, `package.json`, `rust-tests.log`, `upload-security-http.json`, `foundation-http.json`, `security-http.json`, and `ingress-fixture.json`.
