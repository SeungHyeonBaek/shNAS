# shNAS file comments and mentions candidate

Status: source candidate only. Exact production is r146i/schema62 since 2026-08-28. Comments were introduced by schema55; the current combined source candidate is schema58 after the additive OIDC, desktop-sync-token, and full-text-search migrations. None of these schemas is production until the full schema-changing release workflow is explicitly promoted.

## Product behavior

- Authenticated, non-guest users can comment on a currently accessible regular file or directory.
- `@username` creates an inbox mention only when that account can access the same namespace. Revoking team-folder access also removes the recipient's ability to read the mention payload.
- Authors and administrators can edit or delete comments. Deletion keeps a body-free tombstone so replies retain their thread context.
- File and folder rename/move updates comment paths in the same mutation-journal transaction as other namespace metadata.
- Each thread is bound to the target's device/inode identity as well as its path. Deleting a file and creating a different file at the same path cannot expose the old discussion or mention payload.
- Optional configured webhooks receive a deduplicated `comment.mention` notification. Comment bodies are never put in the delivery key.
- Vault ciphertext items, archive virtual members, guests, missing paths, symlinks, and paths outside the authorized scope cannot be comment targets.

## API

All write calls require the normal session cookie and `X-CSRF-Token`.

- `GET /api/v2/comments?scope=shared&path=report.pdf&cursor=0&limit=100`
- `POST /api/v2/comments` with `{"v":1,"scope":"shared","path":"report.pdf","body":"Review @alice","parent_id":null}`
- `PATCH /api/v2/comments/{id}` with `{"v":1,"body":"Updated text"}`
- `DELETE /api/v2/comments/{id}`
- `GET /api/v2/mentions?unread=1&cursor=0&limit=100`
- `POST /api/v2/mentions/read` with `{"v":1,"comment_id":"..."}`; omit `comment_id` to mark all read

Comment pages and mention pages use monotonic SQLite sequence cursors. Comment text is limited to 4,000 Unicode scalar values and rejects unexpected control characters. Top-level shNAS working trees such as `.trash`, `.versions`, and `.uploads` are never valid targets.

## Schema and rollback

Schema 55 adds `file_comments` and `comment_mentions`. Authors are nullable with a username snapshot so an account purge does not destroy shared discussion history; mention rows are removed when a recipient is purged. The old r144/schema54 image must not be started against a migrated schema55, schema56, schema57, or schema58 database. Promotion therefore requires a verified pre-migration database bundle and maintenance-mode database rollback procedure, not image-only rollback.

## Required promotion gates

1. Full optimized Rust tests, architecture lint, JavaScript syntax check, and combined schema54-to-55-to-56-to-57-to-58 migration failure/rollback tests.
2. Authenticated API matrix covering create/list/reply/edit/delete, CSRF, guest denial, team read access, revoked grants, admin override, symlink/traversal denial, mention read state, and account purge.
3. Rename/move crash matrix proving the mutation journal and comment paths converge after restart.
4. Migration preflight against a private production clone with user counts, `quick_check`, foreign-key check, and both new indexes verified.
5. Ordinary GET/PROPFIND/PUT parity gates to show the new control-plane tables do not affect r144's file data plane.
6. Staged image health, rollback rehearsal, and explicit promotion approval. Do not count this candidate as production before all gates close.
