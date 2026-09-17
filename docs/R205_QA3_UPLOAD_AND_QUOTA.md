# r205 QA3 implementation checkpoint

Work: 2026-09-17 to 2026-09-18 KST. Branch improve/r205-20260917.
Base: 78f65b621ae86db8d7b60865dfd1b0ee0707bee7.
Evidence: /home/ubuntu/shnas-validation-r205/qa3.

## Implemented
- Capture upload destination, retention, account identity and session generation before the picker. Guard asynchronous preflight and queue publication after logout, account change and vault lock.
- Preserve equal-content files at distinct logical paths. Do not reset active jobs on reselection. Use a linear queue index rather than repeated scans.
- Add gzip content/mtime verification, nine negative/positive unit tests and CI gates.
- Retry the complete quota traversal only for transient child NotFound, at most three attempts. Never accept a partial sum. Propagate source errors distinctly from exhausted quotas.
- Add deterministic quota publication-race tests, HTTP error mapping tests and larger diagnostic samples.

## Evidence before final native build
Upload controlled-function tests: original 1/10 to 10/10; expanded 3/24 to 24/24. These are scenarios, not 21 independent vulnerabilities.
Current browser behavior: 25/25. UI contracts: 37+12. Operations: 6/6. Vault: 6/6. These ran after frontend changes, before the new backend build.
Queue microbenchmark: 5 rounds, 5000 existing jobs and 5000 selected files. Median 6634.900593ms to 38.650797ms, identical output names. No transfer, crypto or real hashing timing is included.
The old binary returned 507 quota-exceeded on an invalid synthetic vault source. Six other HTTP checks passed; the corrected native result is recorded separately.
Longer backend matrix stopped at 255 successes plus one 507 among 256 uploads. This is not a completed three-round or successful performance comparison.
Same-binary controls varied by around 12 percent for 8MiB download. A separate 512-upload diagnostic passed with exact bytes and no leaked reservations, but does not erase the intermittent failure.
The first failed matrix JSON has an old 3s condition label despite measured 6s reads. The wrapper now preserves method metadata in finally; original evidence was not overwritten.

## Release blockers and scope
NOT DEPLOYED. No production DB, credentials or services changed. QA2 image is old and does not contain these changes.
Additional browser race tests, asset revision changes and compression preparation were blocked before execution. app.js.gz is stale; cache identifiers remain unchanged. No QA3 image is approved.
A separate direct-upload capability/session transport test transfer was blocked. Those transport functions remain unchanged, with residual behavior not tested here.
No destructive challenge ID was returned and no alternate route executed the denied actions.
External OAuth/SMTP/Push integrations and real client devices remain unverified.
Backend identity is SHA-256 of sorted compact JSON mapping source paths to file hashes. Final binaries must match rust-source-id.

## Completed native development validation

The complete Rust test command followed by a development build exited zero. A subsequent independent targeted run reported 7 quota-publication tests passed, 0 failed and 498 filtered out: 505 tests in this test binary. The development build retained 88 warnings.
The seven deterministic tests include an actual rename between directory enumeration and stat: the old single-pass scan fails, while the new full-rescan path returns the complete 10-byte total without double counting.
Development-binary HTTP validation: 7/7 quota-source checks and 8/8 foundational protection checks passed. The same synthetic invalid vault source changed from 507 quota-exceeded on the old binary to 503 storage-unavailable on the new binary. True quota excess still returns 507 and leaves files/reservations unchanged.
Optimized build and final native HTTP/browser checks are recorded in separate final receipts after completion. This checkpoint is not an image deployment approval.
