# Secure desktop-sync pairing candidate (schema60)

Exact production is r146i/schema62 since 2026-08-28. Schema60 is an unpromoted source candidate layered on schema55–59 and must not be counted as production.

## User flow

The official CLI no longer needs a long-lived token copied through a terminal command:

1. `shnas-sync pair --server https://nas.example --local FOLDER` creates or validates the private folder-pair identity.
2. The client creates a high-entropy secret locally and sends only its SHA-256 challenge to shNAS.
3. shNAS returns a short-lived, 40-bit base32 user code and a same-origin browser approval URL. The database stores only a server-keyed HMAC of the user code.
4. An authenticated, non-guest user reviews the device name and requested lifetime, then explicitly approves or denies it with CSRF protection.
5. On the next secret-bound poll, shNAS mints a home-only sync token in the revoked state. Its recoverable delivery copy is AES-GCM encrypted under a client-secret-derived key with the enrollment ID as associated data.
6. The client stores the token in the operating-system credential vault and only then sends ACK. ACK atomically activates the token and clears the encrypted delivery material.
7. ACK is idempotent for the remainder of the ten-minute enrollment window, so a lost response does not create an active token that the client discards locally.
8. `shnas-sync unpair` first self-revokes that exact server token, then removes the local credential.

The pinned `keyring` 4.1.6 dependency uses the platform credential services selected by the crate: macOS Keychain, Windows Credential Manager, and Secret Service on Unix-like desktops. See the [keyring documentation](https://docs.rs/keyring/4.1.6) and [upstream repository](https://github.com/open-source-cooperative/keyring-rs).

## Security boundary

- Pairing allows only the existing `scope=home` sync capability; it cannot mint ordinary API, admin, shared, team, WebDAV, or browser-session authority.
- Tokens remain bound to user state and `session_epoch`, retain the 1–365 day lifetime limit, and are individually revocable.
- The client secret, raw user code, and bearer token are never written in plaintext to the server database, audit log, browser URL, or evidence.
- A delivered token is unusable until ACK. Expired, unacknowledged delivery records revoke their issued tokens before removal.
- Browser status/decision calls are authenticated and rate-limited by user plus IP. Public start and secret-bound poll/ACK paths have bounded in-memory rate maps and global enrollment capacity.
- Pairing requires HTTPS. The CLI permits plaintext HTTP only for a loopback address with an explicit `--insecure` flag, disables redirects, and rejects cross-origin endpoint resolution.
- Folder-pair identity files keep the existing private-directory, anti-symlink, anti-hardlink, size, durability, and rebind protections.
- The server returns all pairing JSON with `Cache-Control: private, no-store`. The CLI never prints the token.

## Failure behavior

- Wrong client secret, malformed enrollment ID, changed user epoch, disabled/restricted/guest account, expired request, and duplicate browser decisions fail closed.
- If OS-vault storage fails, no ACK is sent and the server token remains revoked.
- If ACK cannot be confirmed after bounded retry, the CLI retains the vault credential and reports the ambiguity so `unpair` can resolve it without risking an active orphan token. A genuinely completed but response-lost ACK remains safely repeatable.
- Pair refuses to overwrite an existing folder-pair vault entry. Unpair treats an authenticated self-revoke success or an already-unavailable token as safe to remove locally, covering a lost self-revoke response.
- A denied enrollment is deleted on the client's next authenticated poll and never creates a token.
- An acknowledged enrollment retains only its challenge/hash metadata and token reference until the short enrollment expiry; pruning does not revoke its already acknowledged token.

## Compatibility and remaining gap

The manual environment-token flow remains available as a compatibility and recovery path. Normal sync automatically prefers the OS-vault credential associated with the stable folder-pair identity, then falls back to the existing environment-secret flow when no paired credential exists.

This candidate materially improves secure onboarding and unpairing, but it does not claim that the CLI is yet a mature graphical Windows/macOS/Linux sync product. Native installers, background-service integration, tray UX, selective-sync UI, signed update delivery, and broader end-user compatibility testing remain separate roadmap work.

## Release boundary

Schema60 adds `sync_device_enrollments`; rollback to r144 is not image-only compatible after migration. Any promotion requires a verified and restore-rehearsed schema54 rollback bundle, isolated schema54→60 migration and repeat-boot checks, optimized server and desktop-client suites, isolated HTTP E2E, ordinary data-plane parity, writer quiescence, final evidence validation, and explicit operator authorization. Never start r144 against a schema60 database.
