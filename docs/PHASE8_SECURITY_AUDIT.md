# shNAS Phase 8 — Security Audit Summary

Audit state: **PASS for the Phase8 schema47 hardening/release workflow**, with explicit limitations below. Production is still r90/schema47; this audit does not claim that r95 has been promoted.

## Release identity

Phase8 final hardening candidate:

- tag: `shnas-rust:all-features-20260813-r95-phase8-candidate`
- image ID: `sha256:128b3d953fa469ae82b0c1c9abea337e5992ba6b40a49ad6db73ec224efee9e2`
- final user: `nas` (uid/gid 1000)
- reproducible Rust binary SHA-256: `3447921f38feac1063c354caab30ac6d6c3a680de9439dec46c6987454ba8726`
- web `app.js` SHA-256: `5eb89704681548d3c48a7adf723125c20959954988d895f2103bf28144e5e43d`
- embedded compose SHA-256: `f98e5758c122bd822988d3af25e57ef6c3502ddb9baf513d39e94deb8b2d233c`, exactly equal to host source compose at build time.

## Dependency / image vulnerability gate

Scanner is containerized and pinned by immutable digest:

`aquasec/trivy@sha256:7cced7cae583819fc7806d4cbc0dbbc7cad18b99f7d3e235192e6da8c091045c`

Policy is fail closed on any HIGH or CRITICAL vulnerability. The final r95 scan reports:

- Rust/Cargo source vulnerabilities: 0
- r95 Alpine/image vulnerabilities: 0
- blockers: none
- evidence summary SHA-256: `183dcc90815fb99eb5fda2eee1bb8b290802454630704d015b03d037da178308`

The scanner is not installed into the host. Source is mounted read-only; Docker socket is mounted read-only only for the image scan.

## Authorization / session audit

The exact current source passes 11 structural security regressions. Evidence SHA-256: `7fac731f5a63a02812aeb6e3e71237d4e27a2821230c30a6d4544f1a4cda466d`.

Verified invariants:

- session revocation SQL binds both session ID and authenticated user ID;
- device revocation binds device/session rows to authenticated user ID;
- global logout increments `session_epoch` and revokes session rows;
- authentication rejects revoked, expired, and old-epoch sessions;
- mutating authenticated calls use the CSRF token and constant-time comparison;
- admin user mutations and irreversible purge remain admin-gated;
- backup list/create/restore/drill routes remain admin-gated and mutation routes require CSRF;
- session/device revocation controls remain exposed in the account-security UI.

A safe staged HTTP check using a synthetic non-admin session also confirmed read-only endpoints: `/api/health` and `/api/v2/me` returned 200 while `/api/v2/admin/users` and `/api/v2/admin/backups` returned 403. Destructive-looking HTTP mutation probes were not required for production and are not treated as evidence beyond the source gate/full regression suite.

## Container isolation

Core Rust baseline already used non-root execution, dropped capabilities, and `no-new-privileges` where appropriate. Phase8 additionally isolated-tested and source-enabled:

- web root filesystem read-only;
- WebDAV root filesystem read-only;
- bounded `/tmp` tmpfs with `noexec,nosuid` for both.

Exact r90 binaries ran successfully under these restrictions on a private production DB clone; web health stayed OK and WebDAV remained running, with schema47/users7/quick-check intact.

Other high-trust/third-party boundaries are intentionally not blanket-hardened without compatibility evidence:

- maintenance controller remains root with a deliberately narrow capability add-back and Docker-socket access; Docker-socket ownership makes it a privileged trust boundary by design;
- OnlyOffice, Stirling PDF and Samba require their own compatibility-aware restrictions; do not copy the web/webdav profile blindly.

## Image provenance

Main Rust build/runtime, OnlyOffice, and Stirling PDF inputs are pinned to immutable digests. Docrender's Rust source was corrected to the immutable local image-ID form rather than a registry-style name+local-ID combination.

ARM64 proof:

- pinned Stirling PDF 2.10.1 base successfully built on the actual ARM64 host;
- validation image: `sha256:d7659923bf5c0d2cb8c2784e34ca47c970d06a1e8f9743fb44d7fa9cc665dcc3`;
- Korean/Japanese OCR languages are available.

Docrender pinned-source validation image: `sha256:8001e943462a1bcb11d4d3415ed6efd7a11d470754c140e4a05869636a85fc55`, final user `nas`.

## Secrets and encryption-key recovery

The Phase8 secret rotation runbook forbids logging secret values and separates application secret rotation from durable backup-key retention.

Important policies:

- `NAS_SECRET` rotation is paired with global session epoch increment + session-row revoke for guaranteed all-session logout;
- TOTP keyrings remain versioned and retain old decrypting versions until records no longer require them;
- backup data-key versions and KEK material follow backup retention/recovery requirements, not application release cadence;
- a pre-rotation retained backup and a post-rotation backup must both pass Restore Drill before old recovery material is retired;
- docrender/OnlyOffice pair secrets are rotated across both ends of their trust boundary as one maintenance transaction.

No secret value is included in Phase8 evidence.

## Release / rollback security

Migration preflight uses a SQLite online-backup clone; production DB is opened read-only and never mounted into the candidate.

r95 proof:

- production clone before: schema47/users7/quick-check OK;
- r95 run twice: schema47/users7/quick-check OK and idempotent;
- schema changed: false;
- automatic image rollback safe: true;
- evidence SHA-256: `d66b1df418532e980c4476edd4fcccec13b50e9b21cd203977e4a2f0dc85d6d2`.

Schema-change fail-closed proof:

- r92 candidate migrated a private production clone 47→49 twice successfully;
- preflight deliberately returned failure for image-only rollback with `automatic-rollback-blocked-schema-change:47->49`;
- users7 and quick-check remained intact;
- therefore a schema-changing release cannot silently fall back to an older image without an explicit DB rollback plan.

Broken-candidate health proof:

- synthetic candidate exited 42 before health;
- promotion remained blocked;
- exact stable r95 started on the same private clone and returned `/api/health status=ok`, DB quick-check OK;
- staged DB remained schema47/users7;
- evidence state: `candidate_rejected_rollback_ok`.

Healthy-candidate proof:

- r95 stage returned `candidate_healthy`, `promotion_allowed=true`;
- stage DB remained schema47/users7/quick-check OK;
- evidence SHA-256: `2d21c25eb78191f392b4cb48025723b51d2b08d1adba420dd2608a2ee80b05e1`.

## Known limitations / non-claims

1. r95 is schema47 release-hardening work. It does **not** claim Phase5 Windows Sync or Phase6 Android Auto Media compatibility. See the compatibility matrix.
2. Production still runs r90/schema47. Source hardening is not the same as live production deployment.
3. The remaining real 7-day Phase7 soak was user-waived and remains backlog; no document may relabel that waiver as a 7-day PASS.
4. The host has 14 currently upgradable packages and is shared infrastructure. Phase8 did not perform a package upgrade/reboot. Host maintenance is a separate reviewed transaction.
5. Current cloudflared self-update unit uses a mechanism inappropriate for a package-managed install; its correction belongs to shared-host maintenance, not an unreviewed shNAS release side effect.
6. Final Synology RC must integrate schema49 client features plus Phase8 hardening into one exact server image and rerun both native client suites against it.

Within those boundaries, the Phase8 security/release mechanisms are ready for the Phase9 combined-RC integration step.
