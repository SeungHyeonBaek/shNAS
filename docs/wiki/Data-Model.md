# 데이터 구조

shNAS의 상태는 데이터 폴더 하나와 그 안의 SQLite 데이터베이스 하나에 있습니다. 이 문서는 폴더마다 누가 쓰는지, 표가 무엇을 담는지, 파일과 표가 어긋나지 않게 하는 방법을 설명합니다.

## 관련 코드

| 파일 | 내용 |
| --- | --- |
| `rust/src/db.rs` | 연결, 스키마 버전, 마이그레이션 |
| `rust/src/schema46.sql` | 새 데이터베이스의 출발점(버전 46) |
| `rust/src/schema*_*.sql` | 큰 마이그레이션의 SQL |
| `rust/src/mutations.rs` | 이름 바꾸기, 이동, 휴지통, 버전의 일지 |
| `rust/src/lifecycle.rs` | 데이터베이스 검사, 비상 읽기 전용, 안전한 종료 |
| `rust/src/paths.rs` | 사용자가 건드릴 수 없는 이름 |
| `rust/src/config.rs` | `NAS_ROOT`, `NAS_DB` |

## 데이터 폴더

위치는 `NAS_ROOT`입니다. 컨테이너 안에서는 `/data`입니다.

### 사용자 파일

| 이름 | 범위 이름 | 내용 |
| --- | --- | --- |
| `homes/<사용자 id>/` | `home` | 개인 파일 |
| `shared/` | `shared` | 공유 공간. 게스트도 이곳을 씁니다 |
| `teams/<폴더>/` | `team:<폴더 id>` | 공유 폴더. 저장소 풀이 여기에 연결되기도 합니다 |

색인과 작업 대기열에서는 개인 공간을 `home:<사용자 id>`로 적습니다. 이 문자열을 이름공간이라고 부릅니다.

각 범위의 맨 위에는 서버가 쓰는 폴더가 생깁니다. API와 WebDAV는 이 이름을 거절합니다(`rust/src/paths.rs`).

| 이름 | 내용 |
| --- | --- |
| `.uploads` | 아직 완성되지 않은 업로드와 임시 파일 |
| `.trash` | 휴지통에 있는 실제 파일 |
| `.versions` | 이전 버전 |
| `.thumbs`, `.previews` | 만들어 둔 썸네일과 미리보기 |
| `.shnas-sync-state` | 동기화 프로그램이 컴퓨터 쪽에 만드는 폴더. 서버에서는 예약된 이름입니다 |

휴지통과 버전을 같은 범위 안에 두면 이름만 바꾸어 옮길 수 있습니다. 데이터를 복사하지 않습니다.

### 데이터베이스와 잠금

| 이름 | 쓰는 곳 | 내용 |
| --- | --- | --- |
| `.shnas.db`, `-wal`, `-shm` | 모든 Rust 역할 | 데이터베이스. `NAS_DB`로 옮길 수 있습니다 |
| `.shnas.db.migration.lock` | 모든 Rust 역할 | 마이그레이션을 한 프로세스만 하게 하는 잠금 |
| `.shnas.db.work-wake` | 작업을 넣는 쪽 | 작업자를 깨우는 신호 |
| `.shnas.db.work-budget/` | 작업자와 `web` | 프로세스 사이의 자원 잠금 |
| `.recovery/` | `web`, 유지보수 | 비상 읽기 전용 표시, 정상 종료 표시 |
| `.sync-locks/` | `web` | 동기화가 같은 파일을 바꿀 때의 경로 잠금 |

### 기능별 폴더

| 이름 | 쓰는 곳 | 내용 |
| --- | --- | --- |
| `.vaults/` | `web` | 보안 폴더의 암호문. [보안 폴더](Vault.md) |
| `.snapshots/` | `web`, 유지보수 | 스냅샷과 복원 일지. [스냅샷](Snapshots.md) |
| `.media-artifacts/` | `media-worker` | 작업으로 만든 썸네일. [미리보기와 문서](Media-Documents.md) |
| `.public-derivatives/` | `web` | 공유 링크와 게스트용 미리보기 |
| `.public-ingress/` | `web` | 게스트가 올린 파일의 검사 전 대기 |
| `.office-ingress/` | `web` | 편집기가 돌려준 문서의 대기 |
| `.archive-downloads/` | `web` | 묶어서 내려받는 압축 파일 |
| `.antivirus/` | `catalog-worker` | 백신 검사 작업 파일 |
| `.provisioning/` | `web` | 새 사용자의 폴더를 준비하는 자리 |
| `.shnas-rclone/` | 유지보수 | 백업 위치의 연결 설정. `web`은 읽기만 합니다 |
| `.backup-batches/` | 유지보수 | 암호화한 백업 묶음의 임시 자리. [백업](Backup.md) |
| `.recovery-kit/` | `web`, 유지보수 | 복구 파일을 만드는 동안 주고받는 암호화된 요청 |
| `.shnas-recovery-kit.json` | `web`, `scripts/recovery_kit.py` | 복구 파일을 만든 기록 |
| `.recovering/` | `shnas recover` | 새 서버에 되살리는 동안의 임시 자리. [복구](Recovery.md) |
| `.resource-limits/` | `web`, 유지보수 | 문서 엔진의 메모리 요청 |

### 호스트 서비스와 만나는 폴더

컨테이너와 호스트의 systemd 서비스는 데이터 폴더의 파일로 이야기합니다.

| 이름 | 쓰는 곳 | 내용 |
| --- | --- | --- |
| `.app-center/` | 앱 센터 | 제어 소켓과 앱 주소용 소켓 |
| `.updater/` | 업데이트 서비스 | `status.json`. 서버는 `inbox`에만 요청을 씁니다 |
| `.storage-health/` | 디스크 상태 수집기, 풀 관리 도구 | 디스크 상태와 장치 목록 |
| `.observability/` | 호스트 상태 수집기 | `current.json` |
| `.shnas-pool-keys` | `scripts/storage_pool_agent.py` | 암호화한 풀의 키 사본. 복구 파일에 넣기 위한 것입니다 |

> **주의:** 숨은 폴더를 손으로 지우거나 옮기지 마세요. 데이터베이스의 행이 그 안의 파일을 가리킵니다.

## 데이터베이스 연결

모든 코드는 `db::open` 또는 `db::open_readonly`로 연결을 얻습니다. 값은 `rust/src/db.rs`에 있습니다.

| 설정 | 값 |
| --- | --- |
| 저널 | WAL |
| 동기화 | FULL(SQLite 기본값을 유지합니다. `rust/src/db_temp_lifetime_tests.rs`가 확인합니다) |
| 바쁠 때 기다리는 시간 | 15초 |
| 외래 키 | 켬 |
| `secure_delete` | 쓰기 연결에서 켬 |
| 쓰기 트랜잭션 | 처음부터 쓰기 잠금을 잡는 `IMMEDIATE` |
| 읽기 연결 | `query_only` |
| 보관하는 연결 | 데이터베이스마다 쓰기 8개, 읽기 16개 |
| 준비된 문장 | 연결마다 256개 |

`IMMEDIATE`를 기본으로 쓰는 이유가 있습니다. 읽기로 시작해 나중에 쓰기로 바꾸는 트랜잭션은 다른 쓰기와 겹치면 기다리지 않고 바로 실패합니다.

SQL 함수 `file_suffix`를 직접 등록합니다. 검색이 파일 종류를 확인할 때 파일마다 패턴을 약 60번 비교하던 시간을 줄입니다.

요청 처리 중에 데이터베이스를 쓰는 코드는 `spawn_blocking` 안에서 돌립니다. `rusqlite`가 동기 라이브러리이기 때문입니다.

## 표

### 계정과 로그인

| 표 | 내용 |
| --- | --- |
| `users` | 계정, 역할, 상태, 비밀번호 검증값, 할당량, 세션 세대 |
| `sessions`, `devices` | 로그인한 세션과 기억한 기기 |
| `security_credentials`, `recovery_codes`, `passkeys` | 2단계 인증, 복구 코드, 패스키 |
| `security_stepups` | 중요한 변경 앞의 재확인 증명 |
| `security_budgets` | 시도 횟수 제한 |
| `signup_requests`, `password_reset_requests` | 가입과 초기화 요청 |
| `oidc_login_states`, `oidc_identities`, `ldap_identities` | 외부 계정 연결 |
| `settings`, `feature_flags` | 서버 설정과 기능 켜기 |

자세한 규칙은 [로그인과 권한](Auth-Security.md)에 있습니다.

### 파일과 권한

| 표 | 내용 |
| --- | --- |
| `file_metadata` | 태그, 즐겨찾기, 마지막으로 연 시각 |
| `versions`, `trash` | 이전 버전과 휴지통 |
| `trash_file_metadata`, `trash_media_assets`, `trash_shared_owners` | 복원할 때 되돌릴 태그, 사진 정보, Shared 파일을 올린 사람 |
| `mutation_journal`, `trash_journal` | 진행 중인 파일 변경 |
| `shared_path_owners`, `shared_expiries`, `guest_file_credentials` | 공유 공간 파일의 주인, 만료, 게스트 비밀번호 |
| `file_comments`, `comment_mentions` | 댓글과 언급 |
| `content_identities` | 파일의 장치, inode, 크기, 시각, SHA-256 |
| `groups`, `group_members` | 그룹 |
| `team_folders`, `folder_grants` | 공유 폴더와 권한(`read`, `write`, `manage`) |
| `quota_reservations`, `user_usage`, `quota_shadow` | 예약한 용량과 사용량 |

파일의 이름, 크기, 폴더 구조는 파일 시스템이 원본입니다. 아래의 `file_catalog`는 빠르게 찾기 위한 사본입니다.

```mermaid
erDiagram
  users ||--o{ sessions : "로그인"
  users ||--o{ file_metadata : "태그"
  users ||--o{ trash : "버린 파일"
  users ||--o{ versions : "이전 버전"
  groups ||--o{ group_members : "구성원"
  users ||--o{ group_members : "소속"
  team_folders ||--o{ folder_grants : "권한"
  storage_pools |o--o{ team_folders : "저장 위치"
  trash ||--o{ trash_file_metadata : "되돌릴 태그"
```

### 업로드, 공유, 동기화

| 표 | 내용 |
| --- | --- |
| `upload_sessions`, `upload_parts` | 이어 올리기 상태와 받은 구간 |
| `upload_publications` | 완성된 파일을 제자리에 놓는 일지 |
| `media_index_outbox` | 새로 올린 사진을 색인에 넘기는 대기 |
| `shares`, `share_transfers` | 공유 링크와 내려받은 횟수 |
| `federation_peers`, `federation_outgoing`, `federation_incoming`, `federation_invites` | 다른 서버와 공유 |
| `sync_tokens`, `sync_token_scopes`, `sync_device_enrollments` | 동기화 기기와 허용 범위 |
| `sync_namespace_objects`, `sync_namespace_changes`, `sync_namespace_state` | 변경 목록 |
| `sync_replacements`, `sync_upload_receipts` | 동기화가 바꾼 파일의 일지와 영수증 |

### 색인과 검색

| 표 | 내용 |
| --- | --- |
| `file_catalog` | 파일 한 개에 한 행. 키는 이름공간과 경로 |
| `catalog_directories`, `catalog_state`, `catalog_dirty_directories` | 폴더별 세대와 다시 훑을 곳 |
| `catalog_terms` | 이름 검색용 조각 |
| `core_events` | 파일 변경 사건. 랜섬웨어 감시도 이것을 읽습니다 |
| `fulltext_documents`, `fulltext_segments`와 FTS5 표 | 본문 검색 |
| `media_assets`, `albums`, `album_photos` | 사진 색인(찍은 시각, 위치)과 앨범 |

`album_photos.asset_id`에는 일부러 외래 키를 걸지 않았습니다. 휴지통에 간 사진은 `media_assets`에서 행이 빠졌다가 같은 id로 돌아옵니다. 외래 키가 있으면 복원한 사진이 앨범에서 사라집니다(`rust/src/db.rs`의 주석).

### 보안 폴더, 백업, 저장소

| 표 | 내용 |
| --- | --- |
| `encrypted_vault_folders`, `encrypted_vault_items` | 보안 폴더의 암호화된 이름과 항목 |
| `snapshots`, `snapshot_schedules` | 스냅샷, 잠금 기한, 예약 |
| `backup_schedules`, `backup_runs`, `backup_run_progress` | 백업 예약과 실행 |
| `backup_prune_jobs`, `backup_restore_drills` | 오래된 백업 정리와 복구 연습 |
| `backup_keys`, `backup_envelopes` | 감싼 백업 키 |
| `restore_requests`, `restore_operations` | 복원 요청과 일지 |
| `storage_pools`, `storage_pool_members`, `storage_pool_intents` | RAID 풀과 할 일 |
| `native_storage_*`, `native_snapshot_records` | Btrfs, ZFS 바인딩과 스냅샷 |
| `namespace_locations`, `namespace_moves`, `namespace_write_barriers` | 공간을 다른 저장소로 옮기기 |

### 작업, 알림, 기록

| 표 | 내용 |
| --- | --- |
| `core_jobs`, `core_job_dispatch` | 작업 대기열과 공평한 순서 |
| `worker_jobs` | 압축과 이전 방식 백업의 대기열 |
| `work_resource_budget` | 모든 프로세스가 함께 쓰는 한도 |
| `notification_config`, `notification_events`, `push_subscriptions` | 알림 설정과 발송 |
| `audit_log`, `audit_chain` | 활동 기록과 위조 확인용 봉인 |
| `antivirus_queue`, `antivirus_scans` 등 | 백신 검사 |
| `ransomware_state`, `ransomware_incidents` | 랜섬웨어 감시 |
| `app_catalog`, `app_installs` | 켤 수 있는 기능과 설치 상태 |
| `pim_collections`, `pim_objects`, `pim_changes` | 캘린더와 주소록 |
| `google_calendar_accounts`, `google_calendar_outbox` 등 | Google 캘린더 연결 |
| `dav_passwords`, `dav_locks`, `smb_passwords`, `sftp_logins`, `sftp_keys` | WebDAV, SMB, SFTP |
| `nfs_exports` | NFS로 공유한 폴더와 컴퓨터 주소 |
| `office_sessions` | 열려 있는 Office 문서의 키와 저장할 파일 |

`favorites`와 `legacy_migration_entries`는 버전 46 이전에서 남은 표입니다.

## 마이그레이션

지금 스키마 버전은 99입니다(`SCHEMA_VERSION`). 지원하는 가장 낮은 버전은 46입니다(`BASE_SCHEMA_VERSION`).

```mermaid
flowchart TD
  A[역할 시작] --> B[마이그레이션 잠금]
  B --> C{표가 있는가}
  C -->|없음| D[버전 46 스키마 만들기]
  C -->|있음| E[현재 버전 읽기]
  D --> E
  E --> F{99인가}
  F -->|낮음| G[한 단계 올리기]
  G --> E
  F -->|높음| X[시작 거절]
  F -->|같음| H[색인 확인 뒤 시작]
```

- 모든 역할이 시작할 때 같은 절차를 거칩니다. 잠금 덕분에 한 프로세스만 실제로 올리고 나머지는 기다립니다.
- 한 단계가 함수 하나이고 트랜잭션 하나입니다. 같은 트랜잭션에서 `schema_migrations`에 버전을 적으므로 중간에 꺼져도 그 단계만 다시 합니다.
- 버전이 99보다 높으면 `unsupported-schema-version`으로 멈춥니다. 새 버전을 쓴 뒤 옛 이미지로 돌아가려면 데이터베이스도 되돌려야 합니다. [업데이트](Updates.md)가 이 일을 합니다.
- 버전 46보다 낮으면 올리지 못합니다.
- 데이터를 바꾸지 않는 색인 추가는 버전을 올리지 않습니다. `ensure_performance_indexes`가 매번 `IF NOT EXISTS`로 만듭니다.
- root로 실행한 역할이 파일을 만들었으면 데이터 폴더 주인에게 소유권을 넘깁니다.

`shnas migrate`로 마이그레이션만 할 수도 있습니다. 새 단계를 쓰는 방법은 [개발과 시험](Development.md)에 있습니다.

처음 시작할 때 데이터 폴더에 모르는 파일이 있으면 `migration-required`로 멈춥니다. 다른 용도로 쓰던 폴더에 새 데이터베이스를 만드는 실수를 막습니다.

## 파일과 표를 맞추는 방법

파일 시스템과 SQLite는 한 트랜잭션으로 묶을 수 없습니다. 그래서 파일을 옮기기 전에 할 일을 일지에 적고, 시작할 때 끝나지 않은 일지를 처리합니다.

### 이름 바꾸기와 이동

```mermaid
sequenceDiagram
  participant W as web
  participant D as SQLite
  participant F as 파일 시스템
  W->>D: 일지 prepared (장치, inode, SHA-256)
  W->>F: 덮어쓰지 않는 이름 바꾸기
  W->>F: 옮긴 파일이 같은 파일인지 확인
  W->>D: 딸린 표 갱신, 감사 기록, 일지 committed
```

이름 바꾸기는 `renameat2`의 `RENAME_NOREPLACE`를 씁니다. 목적지가 이미 있으면 아무것도 바뀌지 않습니다. 마지막 단계는 트랜잭션 하나입니다. 태그, 사진 색인, 댓글, 공유 공간 주인, 콘텐츠 정보가 함께 바뀝니다.

`web`이 도중에 꺼지면 다음 시작 때 `reconcile_mutation_journal`이 판단합니다.

| 발견한 상태 | 처리 |
| --- | --- |
| 목적지만 있고 같은 파일 | 표 갱신을 마저 합니다 |
| 원래 자리에만 있음 | 시작하지 않은 일로 보고 일지를 지웁니다 |
| 그 밖 | `failed`로 남기고 감사 기록에 `recovery_failed`를 적습니다 |

### 같은 방식의 일지

| 일지 | 대상 |
| --- | --- |
| `trash_journal` | 휴지통으로 보내기, 되돌리기, 완전히 지우기 |
| `upload_publications` | 완성된 업로드를 제자리에 놓기. [업로드](Uploads.md) |
| `sync_replacements` | 동기화가 파일 내용을 바꾸기. [동기화](Sync.md) |
| `restore_operations`, `.snapshots/.restore-journals` | 스냅샷 복원. [스냅샷](Snapshots.md) |

### 색인이 어긋날 때

SMB, NFS, SFTP, 호스트에서 직접 바꾼 파일은 일지를 거치지 않습니다. `catalog-worker`가 파일 시스템 알림과 주기적인 전체 비교로 `file_catalog`를 다시 맞춥니다. [검색](Search.md)에 자세히 있습니다.

## 데이터베이스 검사

| 때 | 검사 | 실패하면 |
| --- | --- | --- |
| 시작할 때 | `PRAGMA quick_check(20)` | 비상 읽기 전용 |
| 실행 중 | 약 한 시간마다 뒤에서 전체 검사 | 다시 통과할 때까지 쓰기를 거절합니다 |
| 읽기 전용을 끌 때 | `quick_check` | 끄기를 거절합니다 |

전체 검사가 오래 걸리는 큰 데이터베이스에서는 간격을 검사 시간의 200배까지 늘립니다(`rust/src/lifecycle.rs`).

`shnas lifecycle-shutdown`은 쓰는 서비스를 멈추고, WAL을 본 파일에 합치고, 검사한 뒤 디스크에 확실히 적습니다. 정전 대비 장치의 신호를 받는 `scripts/shnas_ups_handler.py`가 이것을 부릅니다.

## 한도와 오류

| 코드 | 뜻 |
| --- | --- |
| `migration-required` | 빈 데이터베이스인데 데이터 폴더에 모르는 항목이 있습니다 |
| `legacy-schema-migration-required` | 표는 있는데 버전 기록이 없습니다 |
| `unsupported-schema-version` | 이 프로그램이 모르는 버전입니다 |
| `destination-exists` | 목적지에 이미 파일이 있습니다 |
| `mutation-identity-conflict` | 옮긴 자리의 파일이 일지에 적은 파일과 다릅니다 |
| `internal-storage-invalid` | `.trash` 같은 내부 폴더가 폴더가 아니거나 심볼릭 링크입니다 |
| `storage-space-low` | 남은 공간이 `NAS_MIN_FREE_BYTES`(기본 512MiB) 아래로 내려갑니다(`rust/src/mutations.rs`) |

## 알려진 한계

- 데이터베이스는 로컬 디스크에 두어야 합니다. WAL은 프로세스 사이의 공유 메모리와 파일 잠금을 씁니다.
- 파일을 옮기기 전에 SHA-256을 계산합니다. 큰 파일은 이름 바꾸기에도 전체를 읽는 시간이 듭니다.
- 아래 버전으로 내리는 마이그레이션은 없습니다.
- 끝난 `mutation_journal` 행은 `committed`로 남습니다.
