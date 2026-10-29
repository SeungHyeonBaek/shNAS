# 스냅샷·백업·복구

관련 모듈: `snapshots.rs`, `backup.rs`, `recovery_evidence.rs`, `versions`(`mutations.rs`), `storage_backend.rs`.

## 스냅샷

스냅샷은 파일 목록과 크기·시각·해시를 담은 매니페스트(`.manifests/`)와 파일 사본으로 이루어집니다. 사본은 파일시스템이 지원하면 reflink로 만들어 공간을 거의 쓰지 않고, 아니면 복사합니다. 일정은 `/api/v2/snapshots/schedule`에서 정합니다. `verify`는 매니페스트와 실제 파일을 비교하고, `restore`와 `restore-path`는 전체나 일부 경로를 되돌립니다.

## 백업

외부 백업은 rclone으로 보냅니다. 대상은 Google Drive, S3, SFTP, WebDAV 등 rclone이 지원하는 곳입니다. 데이터는 보내기 전에 조각으로 나눠 AES-256-GCM으로 암호화하고, 조각 이름은 HMAC-SHA256 값이라 원격 저장소는 파일 이름도 알 수 없습니다.

| API | 기능 |
| --- | --- |
| `/api/v2/admin/backup-targets` | 대상 등록, `probe`로 연결 확인 |
| `/api/v2/admin/backups/run` | 즉시 실행 |
| `/api/v2/admin/backups/toggle` | 일정 켜기·끄기 |
| `/api/v2/admin/backups/restore` | 복원 |
| `/api/v2/admin/backups/drill` | 복원 훈련 |

rclone 설정은 `shnas-rclone-config-sync.path`가 변경을 감지해 동기화합니다.

## 복구 증거

`/api/v2/admin/recovery-evidence`는 마지막 성공 백업, 마지막 복원 훈련 등을 로컬 기록에서 보여 줍니다. 업로드 성공이나 검증만 한 기록은 "복원 시험 완료"로 올려 표시하지 않습니다.
