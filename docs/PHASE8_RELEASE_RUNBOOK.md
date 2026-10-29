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

Run `scripts/compatibility_check.py` against `docs/history/PHASE8_COMPATIBILITY.json` for every client profile the release plans to advertise.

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

## 13. Schema 54 optimization release rules

The software-optimization release uses the `release-optimized` Rust profile (`opt-level=3`, Thin LTO, one codegen unit) only after the baseline `release` build and full regression suite pass. The portable Rust target remains the default; no host-specific `target-cpu=native` setting is part of the production contract.

Schema 53 -> 54 is a schema-changing promotion. Before production promotion, require all of the following against the exact candidate image:

- `scripts/architecture_lint.py --root .` passes;
- the full Rust suite passes, including crash/SIGKILL recovery tests;
- `scripts/migration_preflight.py --allow-schema-change` reports `quick_check=ok`, unchanged user count, all schema54 tables, and complete legacy-media -> `core_jobs` import;
- `scripts/staged_release_gate.py --allow-schema-change` reports `candidate_healthy` on a private clone;
- a fresh root-only SQLite Backup API rollback bundle exists and its SHA-256, schema, user count, and `quick_check` are recorded;
- production writers are quiesced before the production DB migration begins.

For schema 54, image-only rollback is **not** valid. If promotion fails after the production DB reaches schema54, stop the new writers, restore the pre-migration schema53 DB bundle under maintenance, verify `quick_check`/schema/users, then restore the previous Rust image. Never start the schema53 Rust image against a schema54 production DB as a rollback shortcut.

After promotion, run the same read-only HTTP benchmark workloads captured before maintenance and evaluate them with `scripts/performance_gate.py`. Because loopback tail latency can be noisy, a failed performance gate must be repeated under the same concurrency/load before deciding whether the candidate regressed; do not waive a stable regression without measurements.

## 14. Combined schema59 candidate rules

The current source candidate migrates production schema54 through schema55 comments/mentions, schema56 OIDC, schema57 desktop-sync tokens, schema58 document full-text search, and schema59 LDAP/Active Directory identities. These rules are cumulative with the release controls above:

- run `scripts/migration_preflight.py --allow-schema-change` against a read-only SQLite Backup API clone of the exact production DB and require two successful candidate runs, unchanged user count, `quick_check=ok`, zero foreign-key issues, and all schema55-59 tables/indexes/triggers;
- require the full optimized Rust suite, standalone sync-client suite, architecture lint, JavaScript/Python/compose validation, real PDF and Office extraction, authenticated HTTP full-text namespace-isolation E2E, and real certificate-verified LDAPS or StartTLS LDAP E2E;
- run `scripts/schema58_candidate_e2e.py` on isolated storage and require all checks. It covers comments/mentions, scoped one-time sync-token enrollment/revocation, DOCX body search/isolation, and unconfigured OIDC fail-closed behavior without persisting credentials; a configured external OIDC-provider HTTP flow needs separate provider-backed evidence;
- stage the complete image set, including docrender, on private data and verify comments, OIDC, sync tokens/client enrollment, search, ordinary files, WebDAV, backup, and restore before maintenance approval;
- run `scripts/schema58_parity_gate.py` and compare ordinary GET, PROPFIND, and durable PUT against exact r144 through the production-equivalent loopback Nginx/X-Accel/sendfile topology. Require alternating candidate/stable pairs and same-image controls, apply the declared RPS/throughput and p95 limits, and fail the promotion on a stable regression; noisy controls prohibit improvement claims but do not erase a passing no-regression result;
- create and verify a complete schema54 rollback bundle before quiescing production writers.

Image-only rollback is invalid after schema59 migration. Stop all schema59 writers, restore the complete schema54 DB bundle under maintenance, verify schema54/users/`quick_check`/foreign keys, and only then start exact r144. Never start r144/schema54 against schema55, schema56, schema57, schema58, or schema59.

## 15. Schema60 secure sync-pairing rules

Schema60 adds short-lived desktop enrollment state. In addition to every schema59 rule:

- require server unit tests for hashed codes, client-challenge binding, encrypted retryable delivery, inactive-before-ACK tokens, idempotent ACK, epoch invalidation, expiry cleanup, and migration rollback;
- require the standalone client matrix to verify HTTPS/same-origin enforcement, home-only scope, private stable pair identity, OS-vault integration, and self-revoking unpair behavior;
- run `scripts/schema60_sync_pairing_e2e.py` against the exact candidate image and require wrong-secret denial, authenticated browser review/approval/denial, inactive-before-ACK bearer rejection, encrypted database delivery, repeat delivery, idempotent ACK, sync access after ACK, self-revocation, database integrity, and plaintext-secret absence;
- migrate a read-only SQLite Backup API clone from exact production schema54 through schema60 twice, preserving all seven users and passing `quick_check` plus `foreign_key_check`;
- retain ordinary GET/PROPFIND/durable-PUT parity as a promotion gate because the feature itself is off the ordinary file data path.

After a schema60 migration, image-only rollback is invalid. Restore the verified schema54 database bundle before restarting exact r144. Production promotion still requires an explicit operator decision.
