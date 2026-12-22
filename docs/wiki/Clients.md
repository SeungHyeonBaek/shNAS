# 클라이언트

## Android

`android/`는 Java로 작성한 앱입니다. 현재 배포 버전은 0.2.49(versionCode 51)입니다.

| 기능 | 클래스 |
| --- | --- |
| 서버 연결, 로그인과 세션 | `ServerActivity`, `LoginActivity`, `SessionStore`, `SecureStore` |
| 웹 UI 셸 | `ShellActivity`, `TrustedOrigin` |
| 업로드 큐 | `UploadEngine`, `UploadDb`, `UploadForegroundService`, `UploadJobService`, `UploadQueueActivity` |
| 사진·동영상 자동 백업 | `AutoBackupActivity`, `AutoBackupWorker`, `MediaBackupScanner`, `BootReceiver` |
| 보안 폴더 업로드 암호화 | `VaultCrypto` |
| 미디어 전체 화면 | `MediaFullscreenController`, `MediaViewport` |

앱 자체 화면(서버 연결, 로그인, 업로드 목록, 사진 자동 백업)은 `Ui`의 공통 부품으로 만듭니다. 색은 `res/values/colors.xml`과 `values-night`에 있고 `web/shnas.css`와 같은 값을 쓰며, 휴대폰의 밝은 모드와 어두운 모드를 따릅니다. 문구는 영어(`values`)와 한국어(`values-ko`)를 함께 고칩니다.

업로드는 사용자 시작 작업(`RUN_USER_INITIATED_JOBS`)과 포그라운드 서비스로 실행되어 화면을 꺼도 이어집니다. `/.well-known/assetlinks.json`으로 앱 링크를 검증합니다.

## 동기화 CLI와 데스크톱 앱

`clients/sync-cli`와 `clients/sync-desktop`은 Rust로 작성한 양방향 동기화 클라이언트입니다. 현재는 소스 후보 단계이고 서명된 배포본은 없습니다.

페어링은 장기 토큰을 복사하지 않습니다. 클라이언트가 비밀값의 해시만 보내면 서버가 짧은 사용자 코드를 주고, 사용자가 브라우저에서 승인하면 토큰이 암호화된 상태로 전달됩니다. 클라이언트는 토큰을 OS 자격 증명 저장소에 넣은 뒤 ACK를 보내고, 그때 토큰이 활성화됩니다. 자세한 흐름은 [동기화 사용 가이드](../../SHNAS_SYNC.md)에 있습니다.

## 동기화 범위(v2)

동기화 토큰은 이제 `home`뿐 아니라 쓰기 권한이 있는 공유 폴더 범위로도 발급할 수 있습니다. 웹은 `/api/v2/folders`에서 쓸 수 있는 범위를 받아 선택지로 보여 주고, `{v:2,name,ttl_days,scope}`로 토큰을 만듭니다. 서버가 지원하는 기능은 `/api/v2/sync/capabilities`로 확인합니다.
