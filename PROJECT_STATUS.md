# shNAS project status

## Current state

shNAS production is fully Rust-based.
The current tree contains only the active Rust implementation and supporting deployment/web assets.

- Production: `https://shnas.cloud`
- Repository: `/home/ubuntu/my/shNAS`
- Branch: `rewrite/rust-full-20260807`
- Database schema: 46
- Main production image: `shnas-rust:cutover-7fa8bb2`
- Docrender image: `shnas-docrender-rust:cutover-a7740e4`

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
