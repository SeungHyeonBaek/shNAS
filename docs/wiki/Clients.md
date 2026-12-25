# 앱

안드로이드 앱, 명령줄 동기화, 데스크톱 동기화 프로그램의 구조와 빌드를 설명합니다. 웹 앱은 [웹 화면](Web-UI.md)에, 동기화 규약은 [동기화](Sync.md)에 있습니다.

## 관련 코드

| 폴더 | 프로그램 | 언어 |
| --- | --- | --- |
| `android/app` | 안드로이드 앱 | Java 17 |
| `clients/sync-cli` | `shnas-sync` 명령줄 | Rust |
| `clients/sync-desktop` | `shnas-sync-desktop` 트레이 프로그램 | Rust, egui |

| | 로그인 | 비밀을 두는 곳 | 주소 |
| --- | --- | --- | --- |
| 안드로이드 | 비밀번호와 2단계, 패스키 | AndroidKeyStore 키로 암호화 | https만 |
| 명령줄 동기화 | 브라우저 승인 | 운영체제 보관소 | 등록은 https만 |
| 데스크톱 동기화 | 명령줄 프로그램에 맡김 | 직접 저장하지 않음 | https만 |

iPhone 전용 앱은 이 저장소에 없습니다. Safari에서 홈 화면에 추가해 씁니다. 순서는 [iPhone과 iPad](iPhone.md)에 있습니다.

## 안드로이드

지금 버전은 0.3.0(코드 52)입니다. 안드로이드 8(API 26) 이상에서 돌고 API 36에 맞춰 빌드합니다. 화면은 대부분 서버의 웹 앱을 `WebView`로 보여 줍니다. 로그인, 업로드, 자동 백업, 보안 폴더의 암호 작업은 네이티브 코드가 맡습니다.

```mermaid
flowchart TD
    A[ServerActivity<br/>서버 주소] --> B[LoginActivity<br/>로그인]
    B --> C[ShellActivity<br/>웹 화면]
    B --> D[SecureStore<br/>암호화한 세션]
    C -->|허용된 다리| E[UploadEngine<br/>업로드 큐]
    F[WorkManager<br/>자동 백업] --> E
    E --> G[ApiClient]
    G --> H[shNAS 서버]
    C --> H
```

소스는 `android/app/src/main/java/cloud/shnas/android` 아래에 있습니다.

| 클래스 | 맡은 일 |
| --- | --- |
| `ServerAddress`, `TrustedOrigin` | 서버 주소와 출처 확인 |
| `SecureStore`, `SessionStore` | 비밀 저장, 세션 |
| `ShellActivity` | 웹 화면과 네이티브 연결 |
| `ApiClient` | HTTP, 업로드 도메인 |
| `UploadEngine`, `UploadDb`, `UploadScheduler` | 큐, 상태, 백그라운드 실행 |
| `AutoBackupScheduler`, `MediaBackupScanner` | 사진 자동 백업 |
| `VaultCrypto` | 보안 폴더 암호화 |

### 서버와 로그인

처음 켤 때 서버 주소를 한 번 정합니다. 서버를 바꾸면 앱의 데이터를 모두 지웁니다. 한 서버의 세션이나 업로드가 다른 서버로 가지 않게 하려는 것입니다.

`WebView`에서 앱 기능을 부르는 다리(`ShNASAndroid`)는 부를 때마다 지금 페이지가 정한 서버의 것인지 확인합니다. 다른 사이트를 열면 쓸 수 없습니다. 출처는 스킴, 호스트, 포트가 모두 같아야 합니다.

패스키는 안드로이드 9 이상에서 Credential Manager로 씁니다. 등록할 때는 본인 확인을 한 번 더 합니다. 서버 쪽은 [계정과 로그인](Auth-Security.md)에 있습니다.

### 저장

쿠키와 CSRF 값은 AES-256-GCM으로 암호화합니다. 키는 AndroidKeyStore에 있어 앱 밖으로 나오지 않습니다. 앱 데이터는 구글 백업에서 빼고, 암호화하지 않은 HTTP는 막아 둡니다.

### 업로드

업로드는 앱의 SQLite 큐에 들어갑니다. 화면을 닫거나 휴대폰을 다시 켜도 이어집니다.

| 항목 | 값 |
| --- | --- |
| 동시에 올리는 파일 | 3개. 보안 폴더는 2개 |
| 파일 하나의 동시 조각 | 2개 |
| 조각 크기 | 8MiB |
| 다시 시도 | 8번, 0.75초부터 두 배씩 15초까지 |

안드로이드 14부터는 사용자 시작 작업(`UploadJobService`)으로, 그 전에는 포그라운드 서비스(`UploadForegroundService`)로 돕니다. 시스템이 앱을 멈춰도 큐의 상태를 보고 이어 갑니다.

작업 ID를 그대로 `idempotency_key`로 보내므로 다시 시작해도 같은 세션을 찾습니다. 서버 규약은 [업로드](Uploads.md)에 있습니다. `upload.<서버>` 도메인이 있으면 짧은 토큰으로 그쪽에 보내고, 연결되지 않으면 원래 주소로 보냅니다. 그 도메인에는 쿠키를 보내지 않습니다.

### 자동 백업

기본은 꺼짐입니다. 켜면 WorkManager가 15분마다 새 사진과 동영상을 찾습니다. 기본으로 Wi-Fi에서만 올리고, 충전 중에만 올리게 할 수도 있습니다.

파일의 SHA-256을 먼저 보내 서버에 같은 사진이 있으면 올리지 않습니다. 받는 위치는 `Photos/Camera Uploads/연도/월`입니다. 휴대폰에서 지운 사진을 서버에서도 지우지는 않습니다. 서버의 사진 처리는 [사진](Photos.md)에 있습니다.

### 빌드와 검사

```bash
cd android
./gradlew clean testDebugUnitTest assembleDebug lintDebug
```

APK는 `android/app` 아래 `build/outputs/apk/debug`에 나옵니다. 버전은 `android/app/build.gradle`에 있습니다. 화면 검사는 Robolectric으로 그림을 만들며 x86-64에서만 돕니다.

`.github/workflows/android.yml`은 글자 검사(`scripts/android_text_check.py`), 컴파일, 단위 검사를 하고 화면 그림을 올립니다. 출시용 서명과 배포 단계는 없습니다.

글자는 `values`(영어)와 `values-ko`(한국어)에 있고 둘을 함께 고쳐야 합니다. 색은 `android/app/src/main/res/values/colors.xml`에 있으며 `web/shnas.css`의 색과 맞춥니다.

## 명령줄 동기화

`shnas-sync`는 서버와 같은 동기화 엔진을 씁니다. `clients/sync-cli/src/main.rs`가 `rust/src/sync_client.rs`를 경로로 불러옵니다. 엔진을 고치면 두 프로그램에 함께 들어갑니다.

```bash
shnas-sync pair --server https://nas.example.com --local ~/NAS
shnas-sync --server https://nas.example.com --local ~/NAS --dry-run --once
shnas-sync --server https://nas.example.com --local ~/NAS --interval 60
```

`pair`는 브라우저에서 승인을 받고 토큰을 운영체제 보관소에 `shnas-sync` 이름으로 넣습니다. macOS 키체인, Windows 자격 증명 관리자, 리눅스 Secret Service입니다. `--scope`로 홈, Shared, 팀 폴더를 고릅니다. 연결은 서버, 로컬 폴더, 범위, 원격 폴더의 조합마다 따로입니다. 동기화할 때도 같은 값을 주어야 저장한 토큰을 찾습니다. 이미 연결돼 있으면 덮어쓰지 않습니다. `unpair`는 서버의 토큰을 끊은 뒤 보관소에서 지웁니다.

보관소가 없는 서버에서는 `SHNAS_SYNC_TOKEN` 환경 변수를 씁니다. 환경 변수가 보관소보다 먼저입니다. 토큰, 비밀번호, 2단계 코드를 명령줄 인자로 받지 않습니다. 인자는 다른 프로세스에서 보이고 셸 기록에 남기 때문입니다. 전체 옵션은 [`SHNAS_SYNC.md`](../../SHNAS_SYNC.md)에 있습니다.

```bash
cargo build --release --locked --manifest-path clients/sync-cli/Cargo.toml
```

## 데스크톱 동기화

트레이에 있으면서 폴더 여러 개를 차례로 맞춥니다. 파일을 직접 옮기지 않고 `shnas-sync`를 `--once`로 실행합니다. 화면과 엔진이 나뉘어 있어서 화면이 멈춰도 동기화 기록은 안전합니다.

- 명령줄 프로그램은 `SHNAS_SYNC_CLI`, 같은 폴더, `PATH` 순으로 찾습니다.
- 폴더 설정은 `desktop.json`에 있습니다. 64개까지이고 비밀은 넣지 않습니다.
- `desktop.lock`으로 한 번만 실행되게 합니다.
- `sync.log`는 4MiB가 되면 새 파일로 넘깁니다.
- 일시 정지, 바로 동기화, 로그인할 때 시작을 지원합니다.

데스크톱 프로그램은 홈만 맞춥니다. Shared나 팀 폴더는 명령줄 프로그램으로 맞춥니다.

### 설치 파일

`.github/workflows/sync-client.yml`이 `sync-v*` 태그나 수동 실행으로 만듭니다.

| 운영체제 | 형식 |
| --- | --- |
| 리눅스 | deb |
| Windows | 설치 파일(WiX) |
| macOS | DMG |

`SHA256SUMS`를 함께 올립니다. 설정은 `clients/sync-desktop/packager.json`에 있고, 리눅스는 `clients/sync-desktop/Dockerfile.build`로도 만들 수 있습니다.

> **주의:** 워크플로에 코드 서명 단계가 없습니다. Windows와 macOS는 실행할 때 확인되지 않은 프로그램이라고 알립니다.

## 알려진 한계

- 안드로이드 앱은 서버 하나만 씁니다.
- 자동 백업의 15분은 최소 간격입니다. 안드로이드가 배터리를 아끼려고 더 늦출 수 있습니다.
- 데스크톱 프로그램은 폴더를 하나씩 차례로 맞춥니다.
- 데스크톱 프로그램의 화면은 한국어뿐입니다.
