# shNAS Sync native desktop application candidate

Status: source and package candidate only, 2026-08-28. Exact production is r146i/schema62 since 2026-08-28/ext4. The application requires the unpromoted schema60 secure-pairing server APIs for browser enrollment.

## Product boundary

`clients/sync-desktop` is a native Rust desktop manager around the shared, already-tested `shnas-sync` engine. It adds the user-facing layer that the CLI intentionally did not provide:

- Linux, Windows, and macOS native-window source builds;
- tray controls, close-to-tray behavior, and an explicit per-user start-on-login option;
- up to 64 independently configured local folders;
- two-way, upload-only, or download-only modes;
- per-folder schedules, optional deletion propagation, and bandwidth limits;
- immediate sync, pause/resume, local-folder and server shortcuts, last-run state, and sanitized errors;
- browser-approved pairing and exact-token self-revocation through the sibling CLI.

The manager serializes sync jobs so many configured folders cannot create an accidental local disk storm. Pause, unpair, and normal shutdown terminate an active CLI child; the worker is joined before normal process exit. Configuration-changing tasks are serialized to prevent stale snapshots overwriting a newer configuration.

## Credential and local-state boundary

Desktop configuration contains profile metadata only. It has no token, password, TOTP, client secret, or recovery material. The sync token stays in the operating-system credential vault through the schema60 pairing client.

The local manager:

- accepts only a path-free HTTPS server URL;
- normalizes and bounds remote paths and rejects traversal components;
- stores an atomically replaced, size-bounded JSON configuration;
- uses private directories/files on Unix and rejects symlink substitution for its configuration, lock, and log controls;
- uses a single-instance lock and bounded log rotation;
- keeps temporarily disconnected removable folders loadable, reporting the folder error at run time;
- rolls back a newly issued server token if durable profile persistence fails after pairing;
- revokes the remote token before removing an unpaired profile locally.

Windows configuration replacement uses `MoveFileExW` with replace-existing and write-through flags. Unix replacement renames the completed temporary file and syncs the parent directory. These are platform-specific best efforts; power-loss behavior ultimately still depends on the local filesystem and operating system.

## Packaging

`packager.json` packages the GUI and CLI as one atomic binary pair. The repository workflow defines:

- Debian package on `ubuntu-latest`;
- WiX installer on `windows-latest`;
- DMG on `macos-15-intel`;
- per-artifact SHA-256 manifests and an immutable tagged release assembly.

The checked local artifact is ARM64 Debian `shnas-sync-desktop_1.0.0_arm64.deb`. It declares GTK, XDo, XKB/XKB-X11, and Ayatana/AppIndicator runtime dependencies and contains both exact release binaries, its desktop entry, and 32/192/512 pixel icons.

The workflow has not yet been run on GitHub for this candidate. Windows installer execution, macOS DMG execution, Apple Silicon packaging, code signing, notarization, auto-update, and a public support lifecycle remain release gates. Generated installers must not be described as an official signed release until those gates close.

## Verification snapshot

- desktop manager: 7/7 tests passed;
- shared sync CLI: 15/15 tests passed;
- Windows x86_64 GNU target: `cargo check --locked` passed;
- Linux ARM64 release GUI: survived a five-second isolated Xvfb launch from the extracted package;
- Debian control metadata, file modes, declared dependencies, and embedded-binary equality: passed;
- final local package SHA-256: `5b547effcdee660c20e8741979bfb40f659baad3a1fcbe1df6c3bf973871be46`.

These checks validate a local package candidate, not the schema60 server promotion. The server's exact-image parity result remains `inconclusive-noisy-host`; clean-host parity, schema54 restore rehearsal, writer quiescence, final evidence review, and explicit operator authorization remain mandatory before any server deployment.


---

## 정정 (2026-08-31, r171 시점 실측)

이 문서가 "unpromoted schema60 보안 기능을 요구한다"고 적고 있으나 **사실이 아닙니다.**
프로덕션은 현재 스키마 65이고 페어링에 필요한 것이 전부 live입니다:

```
테이블: sync_changes, sync_device_enrollments, sync_feed_state, sync_objects, sync_tokens
라우트: /api/v2/sync/enroll/{start,poll,ack,approve,deny,status}
```

패키지도 존재합니다. `.ops-backups/20260828-sync-desktop-candidate/shnas-sync-desktop_1.0.0_arm64.deb`
의 SHA-256이 아래 기록과 정확히 일치함을 확인했습니다:

```
5b547effcdee660c20e8741979bfb40f659baad3a1fcbe1df6c3bf973871be46
```

r171 세션 초반에 이 .deb가 존재하지 않는다고 판단했던 것은 **오판이었습니다**.
`.ops-backups/` 를 탐색 범위에서 빠뜨렸습니다.

### r171에서 실제로 수정한 sync 클라이언트 결함 2건

`rust/src/sync_client.rs`:

1. **다운로드에 Bearer 누락** — 토큰 기반 pull이 401 `authentication-required`.
   `sync_download`의 HEAD/GET 빌더 2개가 쿠키만 붙였습니다. 되돌리면 정확히 재현됨.
2. **불필요한 WebDAV MKCOL** — 토큰 two-way가 401 `WebDAV request failed`.
   home 스코프에도 `ensure_dav_folder`를 선행 호출했으나 토큰에는 WebDAV 접근이 없습니다.
   서버가 `uploads.rs`의 `create_dir_all`로 부모를 만들기 때문에 선행 MKCOL 자체가 불필요합니다.
   되돌리면 정확히 재현됨.

빌드 산출물: `dist/sync-client/bin/shnas-sync` (5,054,144 B), `shnas-sync-desktop` (8,342,984 B),
둘 다 ARM64 ELF. GUI 테스트 7/7, CLI 15/15.
