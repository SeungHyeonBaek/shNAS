# shNAS desktop folder sync

Status: source candidate only. Exact production remains r144/schema54. The current combined source candidate is schema60; no sync-token or secure-pairing migration has been promoted.

The official `shnas-sync` client shares the same tested Rust sync engine as the server binary and builds independently from `clients/sync-cli`. It supports Linux, Windows, and macOS, two-way/push/pull modes, resumable uploads and downloads, optimistic revision conflicts, remote rename detection, retry queues, pause/resume/status, include/ignore rules, and bandwidth limits.

The native manager in `clients/sync-desktop` adds a GUI, tray controls, explicit start-on-login, multiple scheduled folders, per-folder pause/sync/status, and browser pairing without putting credentials in its configuration. It is a source/package candidate, not a signed public release, and its preferred enrollment requires the unpromoted schema60 server APIs. See `docs/SHNAS_SYNC_DESKTOP_APP.md`.

## Recommended enrollment

Pair the folder through a short-lived browser approval. The client opens shNAS, stores the resulting home-only token in the operating-system credential vault, and never prints it:

```sh
export SHNAS_SERVER=https://nas.example
mkdir -p "$HOME/shNAS"
shnas-sync pair --local "$HOME/shNAS" --name "My laptop"

shnas-sync --local "$HOME/shNAS" --scope home --direction two-way --once

# Revoke this folder's exact server token and remove its vault entry
shnas-sync unpair --local "$HOME/shNAS"
```

Pairing requires HTTPS; test-only HTTP needs an explicit `--insecure` flag and a loopback server. Pairing is currently home-only. It refuses to overwrite an existing vault credential, so unpair before pairing the same folder again.

## Manual token fallback

The existing one-time browser token flow remains available for compatibility and recovery. In Settings → Desktop sync, create a named, expiring token, then provide it through an environment variable:

```sh
export SHNAS_SYNC_TOKEN='st1.id.secret'
shnas-sync --local "$HOME/shNAS" --scope home --direction two-way --once
```

Use `--token-env NAME` to reference another environment variable. Plaintext `--token`, `--password`, and `--totp` command-line arguments are rejected so secrets do not appear in process listings or shell history.

Device tokens cannot access WebDAV, shared/team/admin APIs, profile APIs, or ordinary file APIs. Non-home synchronization still uses the legacy password login path and is not supported by a sync token.

## Password fallback

```sh
export SHNAS_SERVER=https://nas.example
export SHNAS_USERNAME=alice
export SHNAS_PASSWORD='account-password'
export SHNAS_TOTP='123456' # only when required

shnas-sync --local ./documents --scope home --direction two-way --once
```

`--password-env NAME` and `--totp-env NAME` are supported. The client does not prompt for secrets; this keeps unattended behavior deterministic.

## Common operations

```sh
# Preview without changing either side
shnas-sync --local ./documents --direction two-way --dry-run --once

# Pull and mirror remote deletions locally
shnas-sync --local ./documents --direction pull --delete --once

# Continuous foreground sync, every 60 seconds
shnas-sync --local ./documents --direction two-way --interval 60

# Pause, inspect, and resume a configured local folder
shnas-sync --local ./documents --pause
shnas-sync --local ./documents --status
shnas-sync --local ./documents --resume
```

Use `--remote-path Projects/2026` for a home-folder subdirectory. `--delete` is always opt-in. `--insecure` is accepted only for a private test endpoint and should never be used in production.

## Build and release

```sh
cargo test --manifest-path clients/sync-cli/Cargo.toml --locked
cargo build --manifest-path clients/sync-cli/Cargo.toml --release --locked

cargo test --manifest-path clients/sync-desktop/Cargo.toml --locked
cargo build --manifest-path clients/sync-desktop/Cargo.toml --release --locked
```

`.github/workflows/sync-client.yml` defines native Debian, Windows WiX, and Intel macOS DMG builds containing the GUI and CLI together. A `sync-v*` tag assembles immutable release assets with `SHA256SUMS`. The workflow has not yet been executed for this candidate; signing, notarization, installer execution, and release review must not be inferred from local source builds.
