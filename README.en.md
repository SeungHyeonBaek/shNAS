# shNAS

[한국어](README.md) · **English**

shNAS is a self-hosted NAS for individuals and small teams. A single Rust backend handles files, sharing, the encrypted secure folder, calendars and contacts, backups and snapshots, and the web UI and Android app use the same API.

## Layout

| Path | Contents |
| --- | --- |
| `rust/` | Core server (axum): authentication, files and secure folder, sharing, WebDAV, CalDAV/CardDAV, backups, storage pools |
| `web/` | Web UI, served as static files with no build step |
| `scripts/app_center.py` | App Center service (Python, aiohttp): installs, updates and backs up Docker apps and local add-ons |
| `scripts/app_center_manifest.py` | Add-on manifest validation and shared App Center helpers |
| `scripts/official_update.py` | Checks, downloads and applies signed official updates from shnas.cloud |
| `android/` | Android client |
| `clients/` | Sync CLI and desktop sync app |
| `deploy/` | App catalog, systemd units, nginx config, release public key |
| `docs/` | User and operator guides, starting at [docs/wiki/Home.md](docs/wiki/Home.md) (Korean) |

## Running it yourself

You need Docker and Docker Compose.

```sh
python3 scripts/setup.py      # writes .env, prepares the data folder and shows the first admin password once
docker compose build web      # builds the server; slow the first time
docker compose up -d          # starts the web app, document engines, backups and background workers
```

After installing, open **Admin → Backup schedules → Backup locations** to connect an external disk, another NAS, S3-compatible storage or Google Drive.

Once backups are on, make a **recovery kit** and keep it somewhere other than this server. Backups are encrypted: if the server is lost, they cannot be opened without it.

```sh
sudo python3 scripts/recovery_kit.py save my-nas.kit
```

If the server is ever lost, run `python3 scripts/setup.py --recover my-nas.kit` on a new one and follow the commands it shows. Accounts and files come back from the backup.

The web UI is at `http://127.0.0.1:8080`.

Optional: `sudo python3 scripts/install_host_services.py` adds disk health (SMART), RAID pools, service alerts, the App Center and an update button in the web page. Run it after the first start.

### Network drive

Turn on "Network drive" under Features in the admin page and create a password for it in Settings. Your files and team folders then open in Windows Explorer or the Mac Finder, in your home network and VPN only. [Details](docs/wiki/Protocols.md#smb) (Korean)

### Using your own address

To reach the NAS from outside, give the address in the first step. Certificates, the Office editor, WebDAV and passkeys are all set up for it.

```sh
python3 scripts/setup.py --url https://nas.example.com                 # public address; ports 80 and 443 must be open
python3 scripts/setup.py --url https://nas.home.arpa --self-signed     # a name used only on your home network
python3 scripts/setup.py --url https://nas.example.com --own-proxy     # you already run a reverse proxy or tunnel
```

Each app installed from the App Center opens at its own address, such as `photos.apps.nas.example.com`. Add one DNS record, `*.apps.nas.example.com`, with the same address as the NAS. Details are in the [App Center guide](docs/wiki/App-Center.md#앱을-어디서나-열기) (Korean).

If shNAS is already installed, see the [configuration guide](docs/wiki/Configuration.md#접속-주소와-https) (Korean).

## Development

```sh
# Backend tests (Rust 1.99.1)
cargo test --manifest-path rust/Cargo.toml --locked -- --test-threads=1

# App Center tests
python3 -m pip install aiohttp==3.14.3
cd scripts
python3 r223_addon_test.py --output /tmp/addon-checks.json
python3 r217_app_security_test.py --binary ../rust/target/debug/shnas --output /tmp/app-security.json
```

For the web UI, edit the files in `web/` and reload the page. The full set of checks CI runs is in [.github/workflows](.github/workflows).

## Extending shNAS

- **Local add-ons**: any app that runs from a single Docker image can be added to the App Center with one manifest file. An add-on is installed only on the NAS where you register it. See [docs/addons.en.md](docs/addons.en.md).
- **Official updates**: official releases are signed and published from the shnas.cloud update server. See the [update guide](docs/wiki/Updates.md) (Korean).
- **Official app catalog**: the catalog in `deploy/app-center/catalog.json` ships empty. Apps meant for every user are added there by pull request.
- **Core features**: change the relevant module in `rust/src`. Please read [CONTRIBUTING.en.md](CONTRIBUTING.en.md) first.

## Updates

Run this in the install folder. Add `--check` to only see what is new.

```sh
sudo python3 scripts/update.py
```

The NAS stays on while the new version is built and stops only for the switch. The database is copied right before it, and if the new version does not start properly, the previous version and its database come back automatically. Stored files are never touched. With the host services installed, you can also update with a button under **Admin > shNAS updates**.

For a NAS installed from prebuilt images, official updates are published at `https://shnas.cloud/updates/stable.json`. Releases are signed with Ed25519, and the NAS verifies them against the public key in [deploy/releases/official-ed25519.pem](deploy/releases/official-ed25519.pem).

```sh
python3 scripts/official_update.py check
```

## Security

Please report vulnerabilities privately as described in [SECURITY.md](SECURITY.md), not in a public issue.

## License

[MIT](LICENSE)
