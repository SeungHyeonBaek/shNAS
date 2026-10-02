# QA12: catalog access diagnosis and unresolved recovery regressions

Date: 2026-09-18 KST. QA11 base: 484354ff173aefac0684232a97425465c4e84c7b.

## Implemented

`python3 scripts/catalog_access_preflight.py --db /absolute/catalog.db` checks current filesystem search/read permission and observed WAL/SHM access using metadata only. It does not open SQLite or file contents, create databases, migrate, restore, change permissions, load secrets, or elevate privileges. Exit 0 means filesystem-access-ready only, not integrity, SQLite compatibility, remote availability, or recovery assurance. Exit 2 returns a fixed machine-readable problem code. Paths and secret environment values are not printed.

The current ubuntu account is uid/gid 1001 with no opc group. The observed production data directory is opc:opc mode 0750. Unprivileged path inspection returned Permission denied for the DB and its sidecars. This establishes an access barrier for that identity, not proof of DB corruption and not proof that there are no further SQL problems. No mode/owner/group changes were made.

## Six new isolated regression cases (all fail against QA11)

1. A later failed restore test leaves summary.latest_tested=1 from an older successful proof.
2. A failed attempt for a different backup_finished value can make a current proof appear unhealthy.
3. A later incomplete succeeded record can incorrectly reuse older valid proof as current assurance.
4. A text value in rto_ms aborts the entire report rather than excluding the malformed proof.
5. A stale untested backup recommends testing the old snapshot rather than obtaining a new backup first.
6. Integrity/authenticated-decryption errors receive only a generic remediation, rather than separate integrity guidance. This is a guidance gap, not an observed remote authentication bypass.

The exact test-only patch is `docs/QA12_RECOVERY_REGRESSIONS.patch`; original logs and a test-bearing source copy are in `/home/ubuntu/shnas-validation-r205/qa12`. The candidate recovery fixes were blocked by the tool safety check, so these problems remain unresolved. To avoid leaving a partially edited runtime source, the test-only insertion was preserved separately and restored byte-for-byte to QA11. This does not turn the six failures into passes. Do not approve QA11 deployment on the basis of its earlier passing tests.

## Not implemented or verified

The drafted secret-free recovery-report CLI and the proposed assurance fixes have NOT been applied or built. No new runtime image or production release was created. The blocked live recovery-report invocation was not rerouted through another tool or elevated identity. Actual live SQL compatibility, remote backup reauthorization and restoration, core migration, and rollback remain unverified.

## Reproduction

In a disposable worktree at the QA11 base, apply only `QA12_RECOVERY_REGRESSIONS.patch`, then run `cargo test --locked recovery_evidence::tests::qa12_ -- --test-threads=1`. The failures are expected until the underlying implementation is corrected. Do not use an existing production DB for these tests.

## Reference

SQLite WAL read-only semantics: https://www.sqlite.org/wal.html#read_only_databases
File access in Rust: https://doc.rust-lang.org/std/fs/struct.OpenOptions.html

## Resolution - 2026-10-02 (r206)

All six retained QA12 cases are now incorporated into rust/src/recovery_evidence.rs and passed in the 575-test Rust suite. Current assurance is bound to the exact backup completion and latest attempt. Historical proof cannot certify later failed or incomplete attempts. Invalid metric types are excluded, stale backups request a new backup first, and integrity failures have distinct safe remediation. The filesystem-only preflight passed 15 tests. Production remote availability and an actual production restore are not implied. Earlier sections record the original QA12 state.
