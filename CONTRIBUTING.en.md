# Contributing to shNAS

[한국어](CONTRIBUTING.md) · **English**

## Getting started

1. Find or open an issue describing what you want to change. Small bug fixes can go straight to a pull request.
2. Create a feature branch from `master`.
3. Run the tests related to your change. The commands are in [README.en.md](README.en.md#development).
4. In the pull request, describe the problem you solved, the scope of the change and how you verified it. Keep automated tests and manual checks separate.

## Code rules

- The backend follows the existing module structure in `rust/src`. Every new HTTP feature must go through authentication (`auth`) and path checks (`paths::safe_path`).
- Run `cargo fmt --manifest-path rust/Cargo.toml` before committing. CI rejects code that is not formatted.
- A database schema change comes with a migration and tests.
- The web UI uses the design tokens and component rules in `web/shnas.css`. Do not invent new colors, radii or shadows.
- When you change a JS or CSS file, run `node scripts/asset_version_guard.js --base origin/master --bump YYYYMMDD-rNNN-topic` to bump its `?v=` values, the cache name in `web/sw.js` and the release meta together. CI rejects changed assets that keep an old token and URLs that point at missing files.
- Never commit secrets, real user data or personal addresses. Configuration examples belong in `.env.example` only.
- Do not commit build output, screenshots or verification logs.

## Adding apps

- An app for your own NAS only should be a [local add-on](docs/addons.en.md). No pull request is needed.
- An official app for every user is added to `deploy/app-center/catalog.json` in the same format, by pull request. Pin the image digests for both arm64 and amd64, and check that it runs as a non-root user.

## Security issues

Do not report security vulnerabilities in public issues. Use the process in [SECURITY.md](SECURITY.md).
