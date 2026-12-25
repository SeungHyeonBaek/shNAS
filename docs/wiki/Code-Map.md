# 코드 지도

저장소의 폴더와 모듈이 무엇을 맡는지 한 줄씩 적은 문서입니다. 고칠 곳을 찾을 때는 [무엇을 고치려면](#무엇을-고치려면)부터 보세요.

## 큰 폴더

| 폴더 | 내용 |
| --- | --- |
| `rust/src/` | 서버, 작업자, 유지보수, 문서 변환기. 실행 파일 하나입니다 |
| `web/` | 빌드 없이 그대로 보내는 웹 화면 |
| `scripts/` | 설치, 업데이트, 호스트 서비스, 검사 |
| `deploy/` | 게이트웨이, systemd, SMB, 앱 센터 설정 |
| `android/` | Android 앱(Java) |
| `clients/` | 컴퓨터용 동기화 프로그램 |
| `docs/` | 이 위키와 로컬 애드온 안내 |
| `third_party/` | LibreOfficeKit 헤더 |

`rust/src`는 시험 코드를 포함해 약 10만 줄입니다. 시험은 대부분 같은 파일의 아래쪽 `mod tests`에 있습니다. 이름이 `_tests`로 끝나는 파일은 따로 떼어 놓은 시험입니다.

## 서버 모듈

모두 `rust/src/`에 있습니다.

### 시작과 공통

| 모듈 | 내용 |
| --- | --- |
| `main.rs` | 명령 이름으로 역할을 고릅니다 |
| `server.rs` | 시작 순서, 라우터, 파일 API의 핸들러 |
| `control.rs` | 설정, 계정, 그룹, 공유 폴더, 관리자 API |
| `config.rs` | 환경 변수를 읽고 확인합니다 |
| `db.rs` | 연결, 스키마, 마이그레이션 |
| `paths.rs` | 사용자가 준 경로를 안전한 경로로 바꿉니다 |
| `names.rs` | 다른 시스템에서 온 한글 이름 |
| `http_file.rs` | 범위 요청과 조건부 요청 |
| `http_clients.rs` | 내부와 외부 호출용 클라이언트 묶음 |
| `public_origin.rs` | NAS의 공개 주소 하나 |
| `account_reset.rs` | 서버 터미널에서 계정 초기화 |
| `operations.rs` | 버전, 진행 시각, 준비 상태 |
| `lifecycle.rs` | 데이터베이스 검사, 비상 읽기 전용, 안전한 종료 |
| `perf.rs`, `buffer_pool.rs` | 성능 숫자, 버퍼 재사용 |
| `components.rs` | 골라서 설치하는 기능. 목록은 `components.json` |
| `system_update.rs` | 업데이트 버튼의 요청을 호스트에 남깁니다 |

### 로그인과 보안

| 모듈 | 내용 |
| --- | --- |
| `auth.rs` | 로그인, 세션, CSRF, 범위 권한, 응답 형식 |
| `security.rs` | 비밀번호 해시, HMAC, 난수, 암호화 |
| `security_stepup.rs` | 중요한 변경 앞의 재확인 |
| `passkeys.rs`, `oidc.rs`, `ldap.rs` | 패스키, 외부 계정, 디렉터리 서버 |
| `audit_chain.rs` | 감사 기록의 봉인과 확인 |
| `antivirus.rs`, `ransomware.rs` | 백신 검사, 이상한 대량 변경 감지 |
| `public_files.rs` | 게스트와 링크로 나가는 파일의 단 하나의 문 |

### 파일

| 모듈 | 내용 |
| --- | --- |
| `files.rs` | 목록, 용량 계산 |
| `mutations.rs` | 이름 바꾸기, 이동, 휴지통, 버전, 할당량 예약 |
| `retention.rs` | 보관 기간이 지난 휴지통, 버전, Shared 파일 정리 |
| `uploads.rs`, `uploads_sync.rs` | 이어 올리기, 동기화용 완성 단계 |
| `archive_jobs.rs`, `documents.rs` | 압축 준비, 압축과 썸네일, 문서 미리보기 |
| `unpack.rs` | 압축 풀기 |
| `content_identity.rs` | 파일의 SHA-256을 기억합니다 |
| `catalog.rs`, `catalog_watcher.rs` | 파일 목록 색인, 변경 알림 |
| `fulltext.rs` | 본문 검색 |
| `comments.rs` | 댓글과 언급 |
| `shares.rs`, `link_rules.rs` | 공유 링크와 관리자의 규칙 |
| `federation.rs`, `federation_open.rs` | 다른 서버와 공유, 받은 공유 열기 |
| `vault.rs` | 보안 폴더의 암호문 저장 |

### 사진과 문서

| 모듈 | 내용 |
| --- | --- |
| `media.rs`, `photo_library.rs`, `albums.rs` | 갤러리와 동영상, 찍은 날짜, 앨범 |
| `places.rs`, `photo_map.rs` | 사진을 찍은 도시, 지도에서 가까운 사진 묶기 |
| `derivative_cache.rs` | 공개 미리보기의 캐시 |
| `docrender.rs` | 문서 변환기 서비스 |
| `render_process.rs`, `renderer_sandbox.rs` | 변환 프로세스의 한도와 격리 |
| `document_extract.rs` | 격리된 자식 프로세스의 글자 추출 |
| `editors.rs`, `office_sessions.rs`, `pdf_tools.rs` | Office, 한글, 글 편집기 연결, 열린 Office 문서와 저장할 파일, PDF 도구 |

### 프로토콜과 알림

| 모듈 | 내용 |
| --- | --- |
| `webdav.rs`, `webdav_propfind_cache.rs` | 파일 WebDAV의 로그인과 내려받기, 목록 캐시 |
| `webdav_props.rs`, `webdav_write.rs`, `webdav_locks.rs`, `webdav_xml.rs` | WebDAV의 목록과 속성, 쓰기, 잠금과 조건, 요청 해석 |
| `pimdav.rs`, `google_calendar.rs` | 캘린더와 주소록, Google 캘린더 |
| `smb.rs` | 네트워크 드라이브의 접근 목록 |
| `nfs.rs`, `nfs_server.rs`, `nfs_tree.rs` | NFS의 접근 목록, 서버, 폴더 안의 파일 작업 |
| `sftp.rs`, `sftp_server.rs`, `sftp_session.rs`, `sftp_protocol.rs`, `sftp_rsync.rs` | SFTP의 비밀번호와 계정, 서버, 연결 하나, 프로토콜, rsync |
| `ssh_key.rs` | 붙여 넣은 SSH 공개 키 읽기 |
| `confine.rs` | Landlock과 seccomp. 문서 변환과 SFTP 작업자가 씀 |
| `dlna.rs`, `dlna_server.rs`, `dlna_library.rs` | TV에 보이는 폴더, 서버, 목록과 파일 |
| `smtp.rs`, `webpush.rs` | 메일, 브라우저 알림 |

### 동기화

| 모듈 | 내용 |
| --- | --- |
| `sync_tokens.rs`, `sync_enrollment.rs` | 기기 토큰, 브라우저로 기기 연결 |
| `sync_catalog.rs`, `sync_feed.rs` | 동기화 API, 변경 목록 |
| `sync_replace.rs` | 바뀐 파일의 이전 내용 보존 |
| `sync_client.rs` | 컴퓨터 쪽 엔진. `clients/sync-cli`도 이 코드를 씁니다 |
| `sync_client_v2.rs` | 범위가 있는 변경 목록을 따르는 동기화 |
| `sync_client_binding.rs` | 폴더와 계정의 묶음. 토큰을 바꿔도 다른 계정으로 넘어가지 않습니다 |
| `sync_client_deletion.rs`, `sync_client_history.rs` | 되돌릴 수 있는 로컬 삭제, 바뀐 로컬 파일의 보관 |
| `sync_client_legacy.rs` | 이전 형식의 받다 만 파일 처리 |

### 작업과 유지보수

| 모듈 | 내용 |
| --- | --- |
| `workers.rs` | 작업자의 반복문 |
| `jobs.rs`, `scheduler.rs`, `resource_limits.rs` | 대기열, 동시 실행 수, 자원 한도 |
| `maintenance.rs` | 쓰는 서비스를 멈추는 잠금 |
| `docker_helper.rs`, `docker_api.rs` | 좁은 Docker 요청 |
| `apps.rs`, `app_center_proxy.rs` | 켤 수 있는 기능, 앱 센터로 전달 |

### 백업과 저장소

| 모듈 | 내용 |
| --- | --- |
| `snapshots.rs` | 스냅샷, 복원, 예약, 잠금 |
| `backup.rs`, `backup_connections.rs` | 백업 형식과 실행, 백업 위치 연결 |
| `recover.rs`, `recovery_kit.rs`, `recovery_evidence.rs` | 새 서버에 되살리기, 복구 파일, 복구 증거 |
| `storage_pools.rs`, `storage_health.rs` | RAID 풀 계획, 디스크 상태 판단 |
| `storage_backend.rs`, `storage_native.rs`, `storage_native_actions.rs`, `storage_native_jobs.rs` | Btrfs와 ZFS 기능 |
| `namespace_move.rs` | 공간을 다른 저장소로 옮기기의 규칙과 위치 확인 |
| `namespace_move_engine.rs`, `namespace_move_jobs.rs` | 단계별 실행, 승인과 작업 넣기 |
| `namespace_move_fs.rs`, `namespace_move_barrier.rs` | 복사와 대조, 원본이 정말 읽기 전용인지 확인 |
| `namespace_move_http.rs` | 공간 옮기기 API |

### 여러 모듈을 함께 보는 시험

| 파일 | 내용 |
| --- | --- |
| `catalog_rename_tests.rs`, `catalog_root_tests.rs`, `catalog_stage_tests.rs` | 색인의 이름 바꾸기, 위치 바꾸기, 저장 단계 |
| `db_temp_lifetime_tests.rs` | 연결의 임시 공간과 동기화 설정 |
| `hardening_tests.rs`, `public_contract_tests.rs` | 보안 회귀, 게스트와 링크의 파일 |
| `namespace_move_tests.rs`, `namespace_move_engine_tests.rs`, `namespace_move_integration_tests.rs` | 공간 옮기기 |
| `photo_library_tests.rs` | 사진 모음과 앨범 |
| `uploads_fuzz_tests.rs`, `webdav_fuzz_tests.rs` | 해석기 퍼징 |

### 스키마 파일

| 파일 | 내용 |
| --- | --- |
| `rust/src/schema46.sql` | 새 데이터베이스의 출발점 |
| `rust/src/schema75_antivirus.sql`, `rust/src/schema78_catalog.sql`, `rust/src/schema79_search.sql` | 백신, 색인, 검색 |
| `rust/src/schema80_namespace_moves.sql` | 공간 옮기기 |
| `rust/src/schema81_sync.sql`, `rust/src/schema82_sync_scopes.sql`, `rust/src/schema83_sync_bootstrap_completion.sql` | 동기화 |
| `rust/src/schema84_audit_chain.sql`, `rust/src/schema85_ransomware.sql` | 감사 기록, 랜섬웨어 |

## 웹 화면

모두 `web/`에 있습니다. 파일 이름의 `r217` 같은 부분은 처음 만든 때의 번호이고 지금 버전과 무관합니다. 구조는 [웹 화면](Web-UI.md)에 있습니다.

| 영역 | 파일 |
| --- | --- |
| 뼈대 | `index.html`, `app-ui-r217.js`, `shnas.css` |
| 글 | `strings-ko-r276.js`, `strings-en-r276.js`, `locale-r276.js` |
| 시작과 캐시 | `sw.js`, `manifest.json`, `start-guard-r272.js` |
| 모양과 움직임 | `behavior-r205.js`, `ui-design-r220.js`, `ui-details-r215.js`, `ui-overlays-r221.js`, `shnas-polish-r194.js`, `shnas-mobile-r195.js` |
| 파일 | `file-list-r302.js`, `thumbnails-r303.js`, `passkeys-r304.js`(로그인), `item-menu-r265.js`, `file-actions-r215.js`, `browse-position-r215.js`, `interaction-back-r215.js`, `save-file-r272.js` |
| 전송 | `transfer-upload-r216.js`, `upload-resume-r306.js`, `transfer-download-r216.js` |
| 사진과 재생 | `gallery-r215.js`, `photo-library-r273.js`, `photo-albums-r274.js`, `shnas-image-viewer-r213.js`, `shnas-player-r215.js`, `media-experience-r215.js`, `video-reasons-r307.js`, `media-focus-r213.js`, `media-navigation-r215.js` |
| 보안 폴더 | `vault-r276.js` |
| 캘린더와 연락처 | `pim-r266.js` |
| 연결 | `network-drive-r263.js`, `internet-drive-r264.js`, `connect-kit-r264.js` |
| 설정 | `settings-r296.js`, `security-r296.js` |
| 관리 | `admin-panels-r215.js`, `admin-forms-r296.js`, `operations-r203.js`, `setup-checklist-r232.js`, `system-update-r249.js` |
| 다른 NAS, 공개 링크 | `nas-sharing-r286.js`, `share-links-r291.js` |
| 백업과 저장소 | `backup-locations-r239.js`, `recovery-r205.js`, `recovery-kit-r268.js`, `storage-pools-r266.js`, `storage-native.js`, `storage-moves.js` |
| 앱 센터 | `app-center-r217.js`, `components-r293.js` |
| PDF 도구 | `pdf-tools-r296.js` |
| 편집기 | `office.html`, `office.js`, `text.html`, `text.js`, `hwp.html`, `hwp.js`, `hwp-preview.html`, `hwp-preview.js`, `rhwp-studio-r186.html`, `editor-picker.js`, `editor-page.js`, `text-code.js` |
| 파일 요청 페이지 | `request.js` |
| 외부 코드 | `vendor/`(pdf.js, pptx-preview, rhwp) |

## 스크립트

| 쓰임 | 파일 |
| --- | --- |
| 설치 | `scripts/install.py`, `scripts/setup.py`, `scripts/install_host_services.py`, `install.sh` |
| 업데이트 | `scripts/update.py`, `scripts/official_update.py`, `scripts/release_admin.py` |
| 복구 | `scripts/recovery_kit.py` |
| 앱 센터 | `scripts/app_center.py`, `scripts/app_center_manifest.py`, `scripts/extension_plan.py` |
| 호스트 서비스 | `scripts/storage_pool_agent.py`, `scripts/storage_health_collector.py`, `scripts/observability_collector.py`, `scripts/shnas_ups_handler.py` |
| 웹 파일 준비 | `scripts/precompress_assets.py`, `scripts/verify_public_assets.py`, `scripts/asset_version_guard.js` |
| 규칙 검사 | `scripts/architecture_lint.py`, `scripts/version_check.py`, `scripts/style_system_check.py`, `scripts/web_texts_test.js`, `scripts/android_text_check.py` |
| 위키 | `scripts/wiki_site.py` |
| 문서 변환 어댑터 | `scripts/native/office_convert.c` |
| 시험 | `scripts/*_http.py`, `scripts/*_test.js`, `scripts/*_test.py`, `scripts/*_browser.py` |
| 성능 측정 | `scripts/http_benchmark.py`, `scripts/r204_benchmark.py`, `scripts/r210_catalog_benchmark.py` |

## 배포 파일

| 위치 | 내용 |
| --- | --- |
| `compose.yaml` | 컨테이너 전체 |
| `Dockerfile` | 서버 이미지. 웹 파일도 여기에 들어갑니다 |
| `Dockerfile.docrender`, `Dockerfile.pdf-engine`, `Dockerfile.clamav` | 엔진 이미지 |
| `deploy/caddy/` | HTTPS 게이트웨이. `address`는 도메인, `home`은 집 안, `apps`는 앱 주소용입니다 |
| `deploy/nginx/` | nginx로 앞을 세울 때의 설정 |
| `deploy/samba/` | SMB 이미지와 설정을 만드는 `network_drive.py` |
| `deploy/systemd/` | 호스트 서비스와 타이머 |
| `deploy/app-center/` | 앱 센터 서비스, 앱 목록 `catalog.json` |
| `deploy/releases/` | 공식 업데이트의 공개 키, 이전 릴리스의 Compose 파일 |

## 앱과 동기화 프로그램

| 위치 | 내용 |
| --- | --- |
| `android/app/src/main/java/cloud/shnas/android/ShellActivity.java` | 웹 화면을 담는 화면 |
| `android/app/src/main/java/cloud/shnas/android/UploadEngine.java` | 이어 올리기 |
| `android/app/src/main/java/cloud/shnas/android/AutoBackupWorker.java` | 사진 자동 백업 |
| `android/app/src/main/java/cloud/shnas/android/VaultCrypto.java` | 보안 폴더 암호화 |
| `android/app/src/main/java/cloud/shnas/android/TrustedOrigin.java` | 연결해도 되는 주소의 판단 |
| `clients/sync-cli/` | 명령줄 동기화 프로그램 `shnas-sync` |
| `clients/sync-desktop/` | 창과 트레이가 있는 관리 프로그램 |

자세한 내용은 [앱](Clients.md)과 [동기화](Sync.md)에 있습니다.

## 무엇을 고치려면

| 하려는 일 | 볼 곳 |
| --- | --- |
| API 경로 더하기 | `rust/src/server.rs`의 라우터, 관리자 기능이면 `rust/src/control.rs`. 순서는 [개발과 시험](Development.md) |
| 오류 코드와 HTTP 상태 바꾸기 | `rust/src/server.rs`의 `api_error`, 화면의 글은 `web/strings-ko-r276.js`와 `web/strings-en-r276.js` |
| 표나 열 더하기 | `rust/src/db.rs`의 `SCHEMA_VERSION`과 새 마이그레이션 |
| 로그인과 세션 규칙 | `rust/src/auth.rs`, 재확인이 필요한 일은 `rust/src/security_stepup.rs` |
| 폴더 권한 | `rust/src/auth.rs`의 범위 검사, 권한 저장은 `rust/src/control.rs`, SMB에는 `rust/src/smb.rs`, NFS에는 `rust/src/nfs.rs`, SFTP에는 `rust/src/sftp.rs` |
| 파일을 옮기거나 지우는 방식 | `rust/src/mutations.rs`. WebDAV도 같은 함수를 씁니다 |
| 업로드 | 서버 `rust/src/uploads.rs`, 웹 `web/transfer-upload-r216.js`, Android `android/app/src/main/java/cloud/shnas/android/UploadEngine.java` |
| 새 문서 형식 미리보기 | `rust/src/docrender.rs`, `rust/src/documents.rs`, 도구가 필요하면 `Dockerfile.docrender` |
| 검색 결과 | 이름은 `rust/src/catalog.rs`, 본문은 `rust/src/fulltext.rs` |
| 새 백그라운드 작업 | 넣기는 `rust/src/jobs.rs`, 처리는 `rust/src/workers.rs`, 자원은 `rust/src/scheduler.rs`와 `rust/src/resource_limits.rs`의 작업 목록 |
| 백업 형식과 위치 | `rust/src/backup.rs`, `rust/src/backup_connections.rs`. 되살리기는 `rust/src/recover.rs` |
| 화면의 글 | `web/strings-ko-r276.js`와 `web/strings-en-r276.js`. 늦게 불러오는 페이지는 그 페이지의 스크립트 |
| 색, 간격, 모양 | `web/shnas.css` 하나 |
| 새 환경 변수 | `rust/src/config.rs`, `compose.yaml`, `.env.example`, [설정](Configuration.md) |
| 컨테이너의 권한이나 마운트 | `compose.yaml`. 쓰는 서비스를 더하면 `rust/src/docker_helper.rs`의 목록도 바꿉니다 |
| 설치 과정 | `scripts/install.py`, `scripts/setup.py` |
| 앱 센터에 공식 앱 더하기 | `deploy/app-center/catalog.json`, 형식은 `docs/addons.md` |
| 새 알림 종류 | `rust/src/workers.rs`의 발송, 브라우저는 `rust/src/webpush.rs` |
