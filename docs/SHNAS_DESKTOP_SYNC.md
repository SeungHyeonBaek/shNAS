# Desktop sync candidate boundary (introduced in schema57; combined candidate schema58)

Exact production is r146i/schema62 since 2026-08-28. This document describes an unpromoted source candidate.

Schema57 adds `sync_tokens`, an additive credential catalog for the official desktop sync client. Each token is:

- randomly generated as `st1.<id>.<secret>`;
- stored only as a domain-separated HMAC-SHA-256 value;
- owned by one non-guest active user and fixed to `scope='home'`;
- bound to the user's `session_epoch`, so global session revocation and password-security transitions invalidate it;
- named, expiring (1–365 days), individually revocable, and capped at 16 active tokens;
- accepted only by home change/rename/delete/download and home resumable-upload endpoints.

Creation and revocation are CSRF-protected browser-session operations and are recorded in the audit log. Authentication never logs or returns the stored hash. `last_used` is coalesced to one update per hour and is skipped in emergency read-only mode.

The standalone crate at `clients/sync-cli` includes the server's sync engine by source path so protocol behavior cannot silently fork. Its release workflow runs the same unit tests on Linux, Windows, and macOS before packaging binaries and checksums.

## Current source verification (2026-08-28)

- Optimized server suite: 274/274 passed. This includes schema57 constraints and rollback, schema58 full-text isolation and migration rollback, token hashing/scope/expiry/epoch/revocation, sync correctness, uploads, WebDAV, backup, restore, and a regression test that keeps the mandatory first-login password-rotation endpoint reachable from a restricted setup session.
- Standalone client suite: 14/14 passed; its release binary built and executed locally. Plaintext credential argv rejection, private state, resumable state, retry, rename, pause, Windows path compatibility, and token environment selection are covered.
- Architecture lint: 24/24 passed. JavaScript syntax, Python syntax, workflow YAML, whitespace, and the embedded-web source hash check passed. The workflow uses the supported `macos-15-intel` runner for its x86_64 macOS artifact.
- Candidate image: `sha256:32ca43663b8e40085162dc592828d3c6f2afe3a79ca637f2c2ff9b70073e5636`, running as `nas`; `/usr/local/bin/shnas` SHA-256 is `5ec43358ca6d1a2e0682a96a65df8abe677ae900feba3f8d1e4bab81c5c4cbdd`.
- A read-only Backup API clone of exact production schema54 migrated to schema58 twice with both runs exiting 0, `quick_check=ok`, zero foreign-key issues, seven users preserved, all schema55/56/57/58 objects present, and no second-run state drift.
- The same preflight without schema-change authorization exited 2 with `automatic-rollback-blocked-schema-change:54->57`.
- Candidate HTTP E2E passed bootstrap password rotation, one-time token creation and redacted listing, home change-feed access, ordinary API denial, shared-upload denial, home resumable create/status/cancel, individual revocation, and post-revocation rejection.

These checks do not promote the feature or change production.

Promotion requires the full schema-changing release gate: verified schema54 backup, isolated schema54→58 migration and repeat-boot idempotency, intentional migration collision rollback, full Rust and client suites, candidate-image evidence, and an explicit operator decision. The r144/schema54 image must never be started against schema57 or schema58.

## Schema60 secure pairing extension (2026-08-28)

Schema60 replaces manual token copying as the preferred onboarding path. The CLI creates a client-secret challenge, opens a short-lived browser approval URL, stores the resulting home-only token in the OS credential vault, and ACKs only after durable vault storage. Server tokens are born revoked and become usable only in the ACK transaction. Token delivery is encrypted at rest and repeatable until ACK; ACK itself is idempotent so a lost response cannot strand an active token outside the client vault. `unpair` self-revokes the exact token before deleting the local credential.

The prior environment-token flow remains available for compatibility. A native GUI/tray/package candidate now exists in `clients/sync-desktop`; it delegates credentials and file transfer to this exact CLI boundary and never persists a bearer token in desktop configuration. It is not yet a signed installer release. Full application boundaries are in `docs/SHNAS_SYNC_DESKTOP_APP.md`; protocol and threat boundaries remain in `docs/SHNAS_SYNC_PAIRING.md`.

Exact schema60 candidate verification: server image `sha256:57ab3f1f0a21281be37c3ab5967d3ba306fdaae7fd33d10f323c73a7d4f588ee`, server binary `1f85154ead19a5f448c011b25c2ba6dc1fe0cd49a2af59661ae0691eea032d03`, optimized Rust 284/284, standalone client 15/15, architecture lint 26/26, secure-pairing E2E 12/12, existing combined HTTP E2E 19/19, production-clone schema54→60 repeat migration, and staged health. Ordinary data-plane parity was inconclusive because same-r144 controls were noisy; promotion remains blocked pending a clean-host rerun and the full schema-changing release boundary.

Native manager verification is separate from that server image: desktop tests 7/7, CLI tests 15/15, Windows x86_64 cross-check PASS, Linux ARM64 packaged GUI launch PASS, and Debian embedded-binary identity PASS. Local package SHA-256 is `5b547effcdee660c20e8741979bfb40f659baad3a1fcbe1df6c3bf973871be46`. Architecture-lint totals are updated only after the final combined gate is captured in the desktop evidence bundle.
