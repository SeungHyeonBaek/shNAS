# shNAS folder sync

Folder synchronization is built into the Rust `shnas` binary.

## Basic usage

```sh
export SHNAS_SERVER=https://shnas.cloud
export SHNAS_USERNAME=alice
export SHNAS_PASSWORD="your-password"

shnas sync --local "$HOME/shNAS" --scope home --direction two-way --once
```

If `SHNAS_PASSWORD` is not set, the client prompts for it. TOTP can be supplied with `--totp CODE` or `SHNAS_TOTP`.

```text
shnas sync --local FOLDER [--server URL] [--username USER] [--totp CODE]
           [--scope SCOPE] [--remote-path PATH]
           [--direction pull|push|two-way] [--delete] [--dry-run]
           [--insecure] [--once] [--interval SECONDS]
```

Preview changes without modifying either side:

```sh
shnas sync --server https://shnas.cloud --username alice \
  --local ./documents --scope home --direction two-way --dry-run --once
```

Keep a local folder synchronized from the NAS:

```sh
shnas sync --server https://shnas.cloud --username alice \
  --local ./documents --scope home --direction pull --delete --once
```

Run continuously in the foreground at a 60-second interval:

```sh
shnas sync --server https://shnas.cloud --username alice \
  --local ./documents --scope home --direction two-way --interval 60
```

Use `--remote-path Projects/2026` to map the local folder to a subfolder of the selected scope. `--delete` is opt-in. Use `--insecure` only for a private test environment with an untrusted TLS certificate.
