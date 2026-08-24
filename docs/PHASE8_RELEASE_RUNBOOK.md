# shNAS Phase 8 — Reproducible Release / Health / Rollback Runbook

This procedure is fail-closed and preserves production data and pre-existing uncommitted source changes. Build/test contexts must be sanitized; production `.env`, `data/`, `.git/`, and generated targets are never release build inputs.

## 1. Freeze release inputs without cleaning the working tree

Run the versioned release-manifest preflight. Record git HEAD, dirty paths, exact source hashes, pinned image references, production schema/users/quick-check, runtime image IDs/restarts, free space, and rollback bundle presence.

A dirty tree is allowed only when the exact intended file hashes are frozen. Do not use `git reset`, `git clean`, checkout, or stash as a release preparation shortcut.

## 2. Verify immutable provenance

Every externally resolved build/runtime base must be an immutable digest. Local source-image chaining must use the immutable local image ID form when no registry digest exists.

Phase8 validated:

- Rust 1.88 Alpine 3.22 pinned base;
- Alpine 3.22 pinned runtime;
- OnlyOffice pinned digest;
- Stirling PDF 2.10.1 pinned digest on ARM64;
- docrender pinned local Rust source.

## 3. Dependency/CVE gate

Run `scripts/security_scan.sh REPO OUTPUT_DIR IMAGE...`.

The scanner itself is pinned by digest. Policy: any HIGH or CRITICAL vulnerability blocks release. Store JSON reports and summary hashes. Scanner failure or unreadable report is a release failure, not a soft warning.

## 4. Authorization/container regression gate

Run `scripts/security_regression.py REPO --output ...` and the full Rust release suite.

Required invariants include owner-bound session/device revocation, global session epoch revoke, CSRF, admin role gates, account-security revoke UX, and read-only web/webdav rootfs hardening.

## 5. Reproducible binary gate

Using the same pinned toolchain/base and read-only source, build two independent release target directories with `CARGO_INCREMENTAL=0` and `--locked`.

Require:

- both output files exist and are non-empty;
- SHA-256 values equal;
- byte-for-byte `cmp` equal.

The current Phase8 binary reproducibility target is:

`3447921f38feac1063c354caab30ac6d6c3a680de9439dec46c6987454ba8726`

A command that reaches the hash comparison after a failed build is invalid evidence; shell wrappers must use `set -euo pipefail`.

## 6. Build candidate from sanitized context

Copy only:

- Dockerfile;
- compose.yaml;
- Rust Cargo.toml/Cargo.lock/source;
- web static source.

Do not send production root as Docker context. Explicitly exclude `.env`, `.git`, `data`, and `rust/target`.

After build, verify:

- exact image ID;
- configured final user;
- embedded binary SHA;
- web asset SHA;
- embedded compose SHA equals the frozen host compose SHA.

Phase8 final candidate proof image is `sha256:128b3d953fa469ae82b0c1c9abea337e5992ba6b40a49ad6db73ec224efee9e2` (`r95`).

## 7. Database migration / rollback-safety gate

Run `sudo scripts/migration_preflight.py` against the candidate.

The tool:

- opens production SQLite read-only;
- uses SQLite Backup API to a private clone;
- never mounts production DB into the candidate;
- runs the candidate twice on the clone;
- verifies quick-check/users/schema/idempotency;
- declares image-only rollback safe only when schema does not change.

If schema changes, automatic image rollback is blocked by default. A schema-changing release must define a maintenance transaction with a pre-migration DB rollback bundle or an explicitly proven backwards-compatible migration strategy.

## 8. Client/server compatibility gate

Run `scripts/compatibility_check.py` against `docs/PHASE8_COMPATIBILITY.json` for every client profile the release plans to advertise.

Do not claim Windows Sync or Android Auto Media support from schema47 r90/r95. Phase9 must build one combined server and rerun both native client suites before claiming those profiles together.

## 9. Staged health gate

Run `sudo scripts/staged_release_gate.py` with candidate, previous stable image, production DB path, `.env`, and migration preflight tool.

The gate uses a private DB clone and loopback-only candidate container with:

- read-only rootfs;
- bounded noexec/nosuid `/tmp`;
- `/api/health` polling.

Outcomes:

- exit 0 / `candidate_healthy`: candidate is eligible for a separate production promotion transaction;
- exit 3 / `candidate_rejected_rollback_ok`: candidate is blocked and the supplied stable image recovered the same private clone;
- exit 4: candidate failed and rollback health also failed; stop;
- exit 5: migration/schema policy blocked staging; stop;
- any other error: stop.

Phase8 proved both the healthy r95 path and a synthetic broken candidate that exited 42 and was automatically replaced by healthy r95 on the same clone.

## 10. Production promotion transaction

Phase8 did **not** perform this transaction for r95 because production stays r90/schema47 until the combined Phase9 RC decision. When a release is actually promoted:

1. create a fresh rollback DB bundle and record its SHA/schema/users/quick-check;
2. quiesce writers using the maintenance/recovery path;
3. verify the exact candidate image ID and frozen compose/source hashes again;
4. apply only the intended image/config change;
5. start core services in the tested order and wait for health;
6. verify DB, restart counts, WebDAV/SMB/document paths, snapshot/observability continuity and storage-error delta;
7. if unchanged-schema health fails, return to the previous stable image;
8. if schema changed, do not image-only rollback—use the declared DB rollback transaction under maintenance.

Production promotion must be evidence-producing and reversible within the predeclared rollback boundary.

## 11. Shared-host updates are separate

Do not combine APT/Tailscale/cloudflared/kernel changes with the application release. Follow the shared-host update runbook as a separate maintenance transaction so application and infrastructure rollback domains remain independent.

## 12. Evidence retention

Persist non-secret evidence under the phase evidence directory. Include:

- release manifest/source hash;
- CVE scan summaries;
- security regression summary;
- double-build binary hashes;
- candidate image/binary/web/compose hashes;
- migration preflight;
- compatibility result;
- healthy staged result;
- broken-candidate rollback result;
- production pre/post guard if a real promotion occurs.

Never persist `.env`, session cookies, CSRF tokens, bearer tokens, backup keys, TOTP keys, or cloudflared tunnel tokens in release evidence.
