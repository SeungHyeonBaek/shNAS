# shNAS Phase 8 — Secret Rotation / Recovery Runbook

This runbook defines the safe operational sequence for rotating shNAS secrets without exposing secret values in logs or release evidence.

## Non-negotiable safety rules

- Never print, diff, checksum, or copy secret values into tickets/chat/release manifests.
- `.env` must remain mode `0600` and its parent path must not be included in Docker build contexts.
- Create a SQLite online-backup rollback bundle and run `PRAGMA quick_check` before any rotation.
- Quiesce writers through the existing maintenance path before changing secrets that affect multiple Rust services.
- Restart every service that consumes a changed environment variable; a partial restart can leave two trust domains active at once.
- Treat backup key material differently from ordinary application secrets: old backup decryption keys are retention-critical and must not be deleted simply because a new active key is created.

## NAS_SECRET rotation

`NAS_SECRET` authenticates HMAC-bound transient capabilities such as share unlocks, upload/download tokens, media/job IDs, and editor/office grants. Database session IDs are independently stored, so changing only `NAS_SECRET` is not a guaranteed all-session logout.

Safe sequence:

1. Create and verify a production SQLite online backup; record only its path/hash and schema/users/quick-check metadata.
2. Enter maintenance/quiesce state so no writer is issuing new capabilities during the cutover.
3. Generate a new high-entropy `NAS_SECRET` outside shell history and replace the value in `.env` atomically while preserving mode `0600`.
4. In one database transaction, increment `users.session_epoch` for all active users and mark all rows in `sessions` revoked. This makes existing session cookies unusable in addition to invalidating HMAC capabilities.
5. Recreate/restart every Rust service that consumes `NAS_SECRET`: web, WebDAV, notification worker, archive-dedup worker, maintenance controller, and media worker.
6. Verify `/api/health`, schema/users/`PRAGMA quick_check`, zero unexpected restarts, and that a pre-rotation session is rejected while a new login works.
7. Exit maintenance only after the health and authentication gates pass.

Rollback rule: if the database schema did not change, restore the previous `.env` value from the protected secret store and recreate the same services. Do not write the old value into the release evidence.

## TOTP keyring rotation

`NAS_TOTP_KEYRING` is versioned and `NAS_TOTP_ACTIVE_KEY_VERSION` selects the key used for new/rewrapped material.

1. Add a new version to the keyring without deleting old versions.
2. Set the new active version.
3. Restart the web service and validate existing enrolled TOTP accounts plus a newly enrolled/rewrapped synthetic account in an isolated clone first.
4. Keep old TOTP key versions until no database record requires them and a recovery drill proves the new keyring can decrypt all retained records.
5. Only then retire an old version.

## Backup keyring / KEK rotation

Environment references are `NAS_BACKUP_KEYRING_ENV` and `NAS_BACKUP_KEK_ENV`; the default material variables are `NAS_BACKUP_KEYRING` and `NAS_BACKUP_KEK`. `NAS_BACKUP_KEY_VERSION` selects the active backup data-key version.

1. Before rotation, complete a real verify-only Restore Drill from the oldest retained backup that must remain recoverable.
2. Export the current versioned keyring and KEK into the designated offline recovery store. Store the material separately from NAS data and record only a recovery-set identifier in shNAS documentation.
3. Add a new backup key version; do not replace/delete historical versions.
4. Set the new active version and restart the maintenance controller/backup worker boundary that loads the key material.
5. Create a new encrypted backup, verify it, and run an isolated Restore Drill.
6. Verify at least one pre-rotation backup still restores with the expanded keyring.
7. Never retire an old backup key version while any retained backup references it. Key retirement follows backup retention, not deployment cadence.

KEK rotation requires an explicit rewrap/migration procedure if existing keyring entries are wrapped by the old KEK. Do not discard the old KEK until every retained backup/key entry is proven recoverable with the replacement recovery set.

## NAS_DOCRENDER_SECRET / NAS_OFFICE_JWT_SECRET

Rotate service-pair secrets atomically across both sides of the trust boundary.

- `NAS_DOCRENDER_SECRET`: update web and docrender together, then verify authenticated render plus unauthenticated 403 behavior.
- `NAS_OFFICE_JWT_SECRET`: update web and OnlyOffice together, then verify document open/save callback flow. A one-sided restart is not an acceptable steady state.

## Recovery evidence to retain

Retain only non-secret evidence:

- timestamp and operator/change identifier;
- rollback DB path + SHA-256, schema, users, quick-check result;
- names of rotated variables, never values;
- image IDs and service restart counts before/after;
- health/auth/Restore Drill results;
- offline backup-key recovery-set identifier and custody location, not key material.

A release may be declared healthy after secret rotation only when these gates pass. Long-lived backup-key recovery remains independently testable and must survive application/image rollback.
