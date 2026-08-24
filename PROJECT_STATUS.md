# shNAS project status

## Current state

shNAS production is fully Rust-based.
The current tree contains only the active Rust implementation and supporting deployment/web assets.

- Production: `https://shnas.cloud`
- Repository: `/home/ubuntu/my/shNAS`
- Branch: `rewrite/rust-full-20260807`
- Database schema: 46
- Main production image: `shnas-rust:all-features-20260810-r75`
- Docrender image: `shnas-docrender-rust:cutover-a7740e4`
- Web asset cache: `20260810-vault-gallery-page72` (service worker `shnas-shell-v122-mobile-safe-area`)
- Secure-folder unlock: password verification now completes before the first paged listing request; transient/rolling-update listing failures retry and fall back to the legacy listing. Android WebView no longer runs native PBKDF2 synchronously on the UI thread.
- Secure-folder browse: viewport-first encrypted metadata scan; continuation resumes near the list end.
- Secure-folder metadata cache: partial viewport scans merge with prior encrypted cache records instead of replacing them.
- Secure-folder unlock: encrypted metadata cache restore starts immediately in parallel and is given only a short warm-up window before visible-row scanning continues.
- Secure-folder listing: thumbnail-attempt markers are read once per vault page instead of stat'ed once per item.
- Secure-folder list DOM: only the visible window plus a small overscan is mounted; spacer heights preserve scroll position while encrypted metadata scanning continues in the background.
- Secure-folder gallery DOM: only visible media cards plus overscan are mounted; the absolute track preserves the full gallery height while thumbnail work stays viewport-bound.
- Secure video MSE: encrypted chunks stop prefetching after a 45-second playback buffer and resume on playback/seek progress, preventing an unopened large video from filling the SourceBuffer and memory.
- Control/search/duplicate/vault/read APIs: synchronous filesystem and SQLite scans run in Tokio blocking workers so they do not stall uploads or media requests; duplicate-file hashing streams candidates in 1 MiB blocks instead of loading each whole file into memory.
- Secure video uploads: desktop uses 4 MiB and mobile uses 2 MiB encrypted chunks so fragmented MP4/WebM can reach its first playable buffer sooner; existing files retain their original chunk format.
- Secure media reads: SQLite item lookup and encrypted-file integrity checks run in a blocking worker before the async byte stream starts, so thumbnail/video requests do not occupy Tokio workers during concurrent uploads.
- Media/archive work: local ffmpeg thumbnail generation, preview cache writes, ZIP listing/member reads, archive creation, and ZIP extraction run in blocking workers instead of occupying async request workers.
- Secure uploads: encrypted vault parts are written with async seek/write/sync while preserving no-follow file opening and per-part locking.
- Web shell accessibility: the document title follows the active page/authentication state, and password-change forms expose the username to password managers without changing the visual layout.
- Resumable upload cleanup: lost create responses are recoverable by idempotency key, and stale same-destination sessions release quota reservations before replacement.
- Authentication sessions: a device-bound login reuses one active session per device, retires unbound legacy sessions for that account, and the database enforces the active `(user, device)` uniqueness rule during concurrent logins.
- Snapshots: incremental hard-link snapshots; unchanged files share blocks and restore staging copies files before publishing.
- Upload queue UX: native paused rows now have a working resume action in the WebView panel; failed cleanup includes expired native sessions and keeps their notification/count state consistent. Queue actions are state-specific, and remote cleanup waits for the active engine to finish before deleting a session.
- Upload queue UX: the WebView summary now uses the same byte-based overall percent, remaining-file count, speed, and ETA model as the Android notification.
- Android debug APK: `0.2.36-vault-webview-unlock` (versionCode 38; native unlock dialog stays open until the key and first page are ready, and WebView PBKDF2 remains asynchronous)
- Android APK download: `https://upload.shnas.cloud/shNAS-android-debug.apk` (SHA-256 `48cfb66e8a30ff94287a323724701ae37af86cc32431f56b6e6dd05ff019cb41`)

Commit `f64e9bf` is the pre-cleanup safety checkpoint. It retains the final pre-cleanup legacy tree in Git history.

## Runtime architecture

The Rust `shnas` binary provides:

- `shnas server` - HTTP API and static web application
- `shnas webdav` - WebDAV service
- `shnas notification-worker` - notification worker
- `shnas archive-dedup-worker` - archive and dedup worker
- `shnas media-worker` - media worker
- `shnas maintenance` - maintenance controller
- `shnas sync` - folder synchronization client
- `shnas docrender` - document rendering process

Docker Compose also manages Samba, OnlyOffice, the PDF engine, and supporting services.

## Important files

- `rust/src/` - Rust application source
- `rust/Cargo.toml`, `rust/Cargo.lock` - Rust package definition and lockfile
- `web/` - browser UI and PWA assets
- `compose.yaml` - production service topology
- `Dockerfile` - main Rust image
- `Dockerfile.docrender` - Rust docrender image
- `Dockerfile.pdf-engine` - PDF engine image
- `deploy/` - deployment configuration
- `SHNAS_SYNC.md` - Rust sync client usage

## Build and validation

```sh
cargo check --manifest-path rust/Cargo.toml
COMPOSE_PROJECT_NAME=shnas docker compose config --quiet
docker build -t shnas-rust:local .
docker build -f Dockerfile.docrender --build-arg SHNAS_RUST_IMAGE=shnas-rust:local -t shnas-docrender-rust:local .
```

Production health:

```sh
curl -fsS https://shnas.cloud/api/health
```

## Legacy recovery

The deleted historical implementation is retained by Git at safety checkpoint `f64e9bf`.
Use standard Git history commands against that commit only when a historical comparison is explicitly needed.
