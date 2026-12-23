# 스냅샷·백업·복구

관련 모듈: `snapshots.rs`, `backup.rs`, `recovery_evidence.rs`, `versions`(`mutations.rs`), `storage_backend.rs`.

## 스냅샷

스냅샷은 파일 목록과 크기·시각·해시를 담은 매니페스트(`.manifests/`)와 파일 사본으로 이루어집니다. 사본은 파일시스템이 지원하면 reflink로 만들어 공간을 거의 쓰지 않고, 아니면 복사합니다. 일정은 `/api/v2/snapshots/schedule`에서 정합니다. `verify`는 매니페스트와 실제 파일을 비교하고, `restore`와 `restore-path`는 전체나 일부 경로를 되돌립니다.

### 삭제 잠금과 보존 규칙

스냅샷마다 `locked_until`(초 단위 시각)이 있습니다. 이 시각이 지나기 전에는 소유자와 관리자 모두 스냅샷을 지울 수 없고(`snapshot-locked`, 409), 자동 정리(`prune_auto`)도 건너뜁니다. 랜섬웨어나 탈취된 세션이 복구 지점을 먼저 지우는 공격을 막는 장치입니다.

- `POST /api/v2/snapshots/lock` `{"v":1,"id":ID,"days":1..365}`로 잠급니다. 잠금은 늘릴 수만 있습니다. 지금보다 짧은 기간은 `snapshot-lock-shorten`(409)으로 거절되고, 잠금을 푸는 API는 없습니다. 기록은 감사 로그 `snapshot.locked`에 남습니다.
- 자동 스냅샷 예약에 `lock_days`(0–365)를 주면 예약이 만든 스냅샷이 그 기간만큼 바로 잠깁니다. 잠금 기간 동안 생기는 스냅샷 수(`ceil(lock_days*86400/interval)`)가 `keep_count`보다 많으면 `snapshot-lock-exceeds-keep`으로 거절합니다. 잠긴 스냅샷이 보관 개수를 넘겨 쌓이는 일을 막기 위해서입니다.
- 보존은 보관 개수 안에서 최근 8개, 최근 7일은 하루 1개, 그 뒤는 주 1개 순서로 남깁니다(`tiered_retention_indices`). 수동 스냅샷은 자동 정리 대상이 아닙니다.
- 스키마 87에서 `snapshots.locked_until`과 `snapshot_schedules.lock_days`가 추가되었습니다.

원격 복제는 아래 외부 백업 예약을 씁니다. S3, 다른 shNAS의 WebDAV, SFTP 등 rclone 대상으로 암호화된 사본을 보냅니다.

## 백업

### 백업 위치 연결

**관리 → 백업 예약 → 백업 위치**에서 터미널 없이 연결합니다. 저장하기 전에 시험 파일을 실제로 쓰고, 읽고, 지워 봅니다.

| 위치 | 준비할 것 |
| --- | --- |
| 연결된 디스크 | 서버의 `/mnt` 아래에 마운트한 USB·외장·추가 디스크. 다른 경로는 `.env`의 `NAS_BACKUP_DISKS`로 바꿉니다. `COMPOSE_FILE`에 `compose.disks.yaml`이 있어야 하며 `scripts/setup.py`가 자동으로 넣습니다. |
| 다른 NAS (SMB) | 주소, 공유 폴더 이름, 계정 |
| 다른 서버 (SFTP) | 주소, 계정, 비밀번호 또는 개인 키. 처음 연결할 때 확인한 서버 지문을 고정합니다. |
| WebDAV | 다른 shNAS나 Nextcloud의 주소와 계정. 인터넷 주소는 `https`만 됩니다. |
| Amazon S3 | 리전, 버킷, 액세스 키 |
| S3 호환 저장소 | Backblaze B2, Cloudflare R2, Wasabi, MinIO의 엔드포인트, 버킷, 액세스 키 |
| Google Drive | 본인 Google Cloud의 "데스크톱 앱" OAuth 클라이언트. 앱을 게시하지 않으면 로그인이 7일 뒤 풀립니다. |

- 위치마다 설정 파일을 `.shnas-rclone/connections/`에 따로 둡니다(권한 0600). 비밀번호와 키는 API로 다시 내보내지 않습니다.
- 디스크가 빠져 있으면 `backup-disk-not-connected`로 실패하며 본체 디스크에 대신 쓰지 않습니다. NAS 데이터와 같은 디스크도 거부합니다.
- 디스크가 고장 나거나 서버를 잃는 경우에 대비해 다른 장소에도 한 벌을 두세요.

### 형식과 고급 설정

외부 백업은 rclone으로 보냅니다. 위 목록에 없는 대상은 서버의 rclone 설정 파일에 직접 추가하면 예약 화면에 나타납니다. 데이터는 보내기 전에 조각으로 나눠 AES-256-GCM으로 암호화하고, 조각 이름은 HMAC-SHA256 값이라 원격 저장소는 파일 이름도 알 수 없습니다.

| API | 기능 |
| --- | --- |
| `/api/v2/admin/backup-targets` | 대상 등록, `probe`로 연결 확인 |
| `/api/v2/admin/backups/run` | 즉시 실행 |
| `/api/v2/admin/backups/toggle` | 일정 켜기·끄기 |
| `/api/v2/admin/backups/restore` | 복원 |
| `/api/v2/admin/backups/drill` | 복원 훈련 |

rclone 설정은 `shnas-rclone-config-sync.path`가 변경을 감지해 동기화합니다.

## 새 서버에 되살리기

서버가 통째로 사라져도 **백업 위치**와 **복구 파일**이 있으면 새 서버에서 계정, 설정, 파일이 돌아옵니다.

### 미리 해 둘 일

1. 전체 NAS 보호로 백업을 켭니다. 계정이 들어 있는 시스템 설정 백업이 없으면 되살릴 수 없습니다.
2. `sudo python3 scripts/recovery_kit.py save my-nas.kit`으로 복구 파일을 만듭니다. 비밀번호는 12자 이상이어야 합니다.
3. 복구 파일과 비밀번호를 이 서버가 아닌 곳에 둡니다. `recovery_kit.py check my-nas.kit`으로 열리는지 확인할 수 있습니다.

복구 파일에는 백업 키, 2단계 인증 키, 서버 비밀값, 백업 위치의 접속 정보와 주소가 들어 있습니다. 사용자 파일은 없습니다. 웹 화면에서 연결한 위치의 로그인 정보도 들어갑니다. 백업 위치나 키를 바꾸면 새로 만드세요.

복구 파일이 없거나, 만든 뒤에 백업 위치나 서버 비밀값이 바뀌면 관리 화면의 보안 점검이 알려 줍니다. 웹 화면에서 연결한 위치는 로그인 정보를 바꾼 경우도 알려 줍니다. 백업 키만 바꾼 경우는 알아채지 못합니다. 이를 위해 데이터 폴더에 만든 시각과 서명된 위치 표시만 담긴 `.shnas-recovery-kit.json`이 생기며, 비밀 값은 들어 있지 않습니다.

### 되살리기

```sh
python3 scripts/setup.py --recover my-nas.kit
```

`--url` 같은 다른 설정은 새로 설치할 때와 같습니다. 이어서 화면에 나오는 명령을 순서대로 실행합니다. `recover restore`는 반드시 `docker compose up -d`보다 먼저 실행해야 합니다. 먼저 켜면 새 NAS가 만들어져서, 비어 있지 않은 폴더에는 되살리지 않습니다.

- 항목마다 읽을 수 있는 가장 최근 백업을 씁니다. `--until UNIX시각`을 붙이면 그 시각 이전의 백업을 씁니다. 랜섬웨어 피해 전으로 돌아갈 때 씁니다.
- 중간에 끊겨도 같은 명령을 다시 실행하면 이어집니다. 데이터베이스는 마지막에 옮깁니다.
- 모든 로그인은 해제됩니다. 비밀번호와 2단계 인증은 그대로입니다.
- 다른 디스크로 옮겨 둔 폴더는 기본 데이터 폴더 아래로 돌아옵니다.
- 결과의 `without_backup`은 백업이 없어 빈 폴더로 만든 항목, `left_out`은 이미 삭제된 사용자나 팀 폴더의 백업, `second_factor_lost`는 2단계 인증을 다시 등록해야 하는 계정입니다.
- `recover list 위치`는 아무것도 바꾸지 않고 찾은 백업만 보여 줍니다.

## 복구 증거

전체 NAS 보호를 켜 두면 나중에 만든 사용자와 팀 폴더도 같은 위치·주기·보관 개수로 자동으로 백업에 들어갑니다. 관리자가 지우거나 멈춘 항목은 다시 만들지 않습니다.

DB 사본, 보낼 묶음, 복원 훈련은 `NAS_BACKUP_BATCH_DIR`(기본 구성은 `/data/.backup-batches`)의 비공개 폴더에서 처리하고 끝나면 지웁니다. 훈련은 백업 크기만큼 실제로 복원하므로, 디스크에 그만큼 여유가 없으면 `storage-space-low`로 시작하지 않습니다.

`/api/v2/admin/recovery-evidence`는 마지막 성공 백업, 마지막 복원 훈련 등을 로컬 기록에서 보여 줍니다. 업로드 성공이나 검증만 한 기록은 "복원 시험 완료"로 올려 표시하지 않습니다.
