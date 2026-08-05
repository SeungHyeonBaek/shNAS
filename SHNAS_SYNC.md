# shNAS folder sync

`sync_client.py` is a dependency-free desktop sync utility for Windows, macOS
and Linux. It uses the authenticated shNAS API for recursive listings and
downloads, and WebDAV for uploads so an existing file is replaced atomically
instead of creating `name (1)` copies.

An authenticated copy is also available from Settings in the web app as
`/assets/shnas-sync.py`.

It is intentionally conservative:

- A local `.shnas-sync.json` manifest records the last local and remote metadata.
- Two-way changes to the same file are preserved as
  `name.conflict-YYYYmmdd-HHMMSS.ext`; the server copy is then downloaded.
- Deletes are never propagated unless `--delete` is explicitly provided.
- Symlinks and the manifest itself are skipped.

## First run

Install Python 3.10 or newer, enable WebDAV for the account in shNAS, and run
one of these commands from the project directory:

```sh
export SHNAS_SERVER=https://shnas.example.com
export SHNAS_USERNAME=alice
export SHNAS_PASSWORD='use-the-account-or-DAV-app-password'
python3 sync_client.py --local "$HOME/shNAS" --scope home --direction two-way
```

Windows PowerShell:

```powershell
$env:SHNAS_SERVER = "https://shnas.example.com"
$env:SHNAS_USERNAME = "alice"
$env:SHNAS_PASSWORD = "use-the-account-or-DAV-app-password"
py -3 sync_client.py --local "$HOME\shNAS" --scope home --direction two-way
```

The password can be omitted from the environment to receive a hidden prompt.
For a team folder use `--scope team:<folder-id>`; for the shared archive use
`--scope shared`.

Use `--remote-path Projects/2026` when the local folder should map to a folder
inside the selected scope rather than its root.

Useful modes:

```sh
# Preview changes without touching either side.
python3 sync_client.py --server https://shnas.example.com --username alice \
  --local ./documents --direction two-way --dry-run

# Make the local folder a read-only mirror of the NAS.
python3 sync_client.py --server https://shnas.example.com --username alice \
  --local ./documents --direction pull --delete

# Run repeatedly in the foreground. Use Task Scheduler, launchd or systemd to
# start this command at login when a background service is preferred.
python3 sync_client.py --server https://shnas.example.com --username alice \
  --local ./documents --direction two-way --interval 60
```

The script supports an authenticator code through `--totp` or `SHNAS_TOTP`.
For a private lab certificate, `--insecure` is available, but a trusted TLS
certificate is required for normal use.
