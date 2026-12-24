# 전체 구조

shNAS는 Rust 서버 하나를 여러 역할로 나누어 실행합니다. 무거운 문서 변환과 외부 엔진은 따로 떼어 놓은 컨테이너에서 돌립니다.

## 관련 코드

| 파일 | 내용 |
| --- | --- |
| `compose.yaml` | 모든 컨테이너의 역할, 권한, 마운트 |
| `compose.build.yaml` | 이미지를 직접 빌드할 때 겹쳐 쓰는 설정 |
| `compose.https.yaml`, `compose.apps.yaml`, `compose.disks.yaml` | HTTPS 게이트웨이, 앱 주소, 백업용 디스크 |
| `Dockerfile`, `Dockerfile.docrender` | 서버 이미지와 문서 변환기 이미지 |
| `rust/src/main.rs` | 명령 이름으로 역할을 고르는 곳 |
| `rust/src/server.rs` | 웹 서버의 시작 순서와 라우터 |
| `rust/src/workers.rs` | 작업자들의 반복문 |
| `rust/src/docker_helper.rs`, `rust/src/maintenance.rs` | 컨테이너를 멈추고 다시 켜는 권한의 분리 |

## 컨테이너

### 같은 이미지로 실행하는 역할

`shnas-rust` 이미지 하나에 실행 파일 `shnas`가 들어 있습니다. Compose는 이 이미지를 명령만 바꾸어 여러 번 실행합니다.

| 서비스 | 명령 | 하는 일 |
| --- | --- | --- |
| `web` | `shnas server` | API, 웹 화면, 공유 링크, 캘린더와 주소록. `127.0.0.1:${NAS_WEB_PORT:-8080}`에만 엽니다 |
| `webdav` | `shnas webdav` | 파일 WebDAV. `127.0.0.1:${NAS_WEBDAV_PORT:-56535}`에만 엽니다 |
| `worker` | `shnas notification-worker` | 알림 발송, 네트워크 드라이브, NFS, SFTP, TV의 접근 목록 발행 |
| `catalog-worker` | `shnas catalog-worker` | 파일 목록 색인, 본문 검색 색인, 사용량 관찰, 백신 검사, 휴지통과 버전 정리 |
| `media-worker` | `shnas media-worker` | 사진 색인, 재생용 동영상 만들기 |
| `archive-dedup-worker` | `shnas archive-dedup-worker` | 대기열로 들어온 압축과 중복 정리. `NAS_ARCHIVE_DEDUP_ENABLED=1`일 때만 일합니다 |
| `maintenance-controller` | `shnas maintenance` | 백업, 복원, 스냅샷 예약, 감사 기록 봉인, 랜섬웨어 감시 |
| `docker-helper` | `shnas docker-helper` | Docker 소켓을 가진 유일한 서비스 |
| `nfs` | `shnas nfs-server` | Linux 컴퓨터에 폴더 공유. 데이터베이스와 키가 없습니다. [NFS](NFS.md) |
| `sftp` | `shnas sftp-server` | FileZilla, rclone 같은 프로그램의 연결. 데이터베이스와 키가 없습니다. [SFTP](SFTP.md) |
| `dlna` | `shnas dlna-server` | TV에 사진, 동영상, 음악 보이기. 읽기만 하고 데이터베이스와 키가 없습니다. [TV로 보기](DLNA.md) |

작업자가 무엇을 어떤 순서로 처리하는지는 [백그라운드 작업](Background-Jobs.md)에 있습니다.

### 골라서 설치하는 서비스

아래 서비스와 `nfs`, `sftp`, `dlna`는 [앱 센터](App-Center.md#shnas-기능)에서 설치한 것만 있습니다. 없어도 나머지는 그대로 동작합니다.

| 서비스 | 내용 |
| --- | --- |
| `docrender` | 문서와 사진 변환기. 내부 포트 8090. `Dockerfile.docrender`가 서버 이미지의 `shnas`를 복사하고 LibreOffice, ImageMagick, Poppler, Tesseract를 더합니다 |
| `office` | OnlyOffice Document Server |
| `pdf-engine` | PDF 도구(Stirling PDF) |
| `samba` | 네트워크 드라이브(SMB). `deploy/samba/`에서 빌드합니다 |
| `clamav` | 백신 엔진. 공유 링크와 Office 편집에 필요합니다 |

### Compose 밖에서 실행하는 것

앱 센터와 디스크 관리 도구는 호스트의 systemd 서비스입니다. `scripts/install_host_services.py`가 설치합니다.

| 서비스 | 내용 |
| --- | --- |
| `deploy/app-center/shnas-app-center.service` | 앱 설치와 실행. [앱 센터](App-Center.md) |
| `deploy/systemd/shnas-storage-pool.service` | RAID 풀 만들기와 관리. [저장소](Storage.md) |
| `deploy/systemd/shnas-storage-health.service` | 디스크 상태 수집 |
| `deploy/systemd/shnas-observability.service` | 호스트 상태 수집. [운영과 문제 해결](Operations.md) |
| `deploy/systemd/shnas-updater.service` | 업데이트 버튼의 실제 작업. [업데이트](Updates.md) |

## 요청이 지나가는 길

```mermaid
flowchart LR
  B[브라우저와 앱] --> G[HTTPS 게이트웨이]
  G --> W[web]
  W -->|유닉스 소켓| A[앱 센터 서비스]
  W -->|/dav/| D[webdav]
  G -.->|직접 연결할 때| D
  W --> E[docrender, office, pdf-engine]
  W --> S[(SQLite)]
  D --> S
  W --> F[(사용자 파일)]
  D --> F
  K[작업자들] --> S
  K --> F
```

1. 게이트웨이가 TLS를 풀고 `web`으로 넘깁니다. `compose.https.yaml`의 Caddy(`deploy/caddy/`)를 쓰거나 직접 운영하는 프록시를 씁니다. nginx 설정 예는 `deploy/nginx/shnas-gateway.conf`에 있습니다.
2. `web`은 `NAS_TRUSTED_PROXIES`에 적힌 주소가 보낸 전달 헤더만 믿습니다. `compose.https.yaml`은 Caddy의 주소를 고정해서 그 주소 하나만 적습니다.
3. `web`이 세션, CSRF 토큰, 권한, 경로를 검사합니다. 규칙은 [API](API.md)와 [로그인과 권한](Auth-Security.md)에 있습니다.
4. `/dav/`는 `webdav` 컨테이너로 넘깁니다. 주소는 `NAS_DAV_PROXY_URL`이고 기본값은 `http://webdav:8081`입니다. 게이트웨이가 `webdav`에 바로 연결하게 할 수도 있습니다.
5. `/api/v2/app-center/`는 데이터 폴더의 소켓 `.app-center/control.sock`으로 넘깁니다(`rust/src/app_center_proxy.rs`). 앱 센터는 세션, 관리자 역할, CSRF 토큰을 `web`에 되물어 스스로 확인합니다. 그래서 앱 센터는 포트를 열지 않습니다.
6. 문서 변환이 필요하면 `web`이 `docrender`, `office`, `pdf-engine`을 부릅니다. 결과는 [미리보기와 문서](Media-Documents.md)의 규칙으로 저장합니다.

네트워크 드라이브(SMB), NFS, SFTP, TV는 이 길을 지나지 않습니다. `samba`, `nfs`, `sftp`, `dlna` 컨테이너가 호스트 네트워크에서 직접 연결을 받고 파일 권한은 발행된 목록을 따릅니다. [네트워크 드라이브](Network-Drive.md), [NFS](NFS.md), [SFTP](SFTP.md), [TV로 보기](DLNA.md)에 자세히 있습니다.

### web의 공통 처리

`rust/src/server.rs`의 라우터는 모든 요청에 세 가지를 적용합니다.

| 처리 | 내용 |
| --- | --- |
| 측정 | 요청 시간과 데이터베이스 시간을 기록합니다(`rust/src/perf.rs`) |
| 읽기 전용 문 | 비상 읽기 전용 상태이면 `GET`, `HEAD`, `OPTIONS`가 아닌 요청을 503 `emergency-read-only`로 거절합니다 |
| 압축 | 1024바이트보다 큰 `application/json` 응답만 brotli나 gzip으로 줄입니다 |

연결에는 `TCP_NODELAY`를 켭니다. 코드 주석에는 켜기 전에 Nagle 알고리즘 때문에 44ms가 늦어졌다는 측정이 적혀 있습니다.

## 권한의 경계

컨테이너를 나눈 가장 큰 이유는 한 곳이 뚫렸을 때 얻는 것을 줄이는 데 있습니다.

| 서비스 | 가진 것 | 갖지 않은 것 |
| --- | --- | --- |
| `web` | 사용자 파일, 데이터베이스, `NAS_SECRET`, `NAS_TOTP_KEYRING` | 백업 키, Docker 소켓 |
| 작업자 | 데이터 폴더(`media-worker`는 `homes`와 `shared`를 읽기만), 데이터베이스, `NAS_SECRET` | 백업 키, 2단계 인증 키, Docker 소켓 |
| `maintenance-controller` | root, 모든 파일, `NAS_BACKUP_KEK`, `NAS_BACKUP_KEYRING` | Docker 소켓 |
| `docker-helper` | Docker 소켓 | 네트워크, 사용자 파일, 키 |
| `docrender` | 변환할 바이트, `DOCRENDER_SECRET` | 사용자 폴더, 데이터베이스 |
| `samba` | `shared`, `homes`, `teams`, 접근 목록 파일 | 데이터베이스, 키 |
| `clamav` | 검사할 바이트 | 사용자 폴더 |

Rust 컨테이너는 모두 읽기 전용 파일 시스템으로 실행합니다. 리눅스 권한은 전부 버리고(`cap_drop: ALL`) 새 권한을 얻지 못하게 합니다(`no-new-privileges`). 임시 파일은 크기가 정해진 `/tmp`에만 씁니다. 작업자는 사용자 번호 1000으로 실행합니다.

`maintenance-controller`만 다릅니다. 소유자가 다른 파일을 읽고 복원한 파일의 소유자를 되돌려야 하므로 root로 실행하고 `DAC_OVERRIDE`, `FOWNER`, `CHOWN`을 받습니다.

키의 전체 목록과 막지 못하는 상황은 [보안 설계](Security-Design.md)에 있습니다.

### Docker 소켓을 떼어 놓은 이유

Docker 소켓을 가진 프로세스는 그 기기를 마음대로 할 수 있습니다. 그런데 유지보수 서비스는 모든 파일을 읽고, 백업 키를 가지고, 인터넷과 통신합니다. 두 힘이 한곳에 있지 않도록 `docker-helper`를 따로 두었습니다(`rust/src/docker_helper.rs`의 주석).

- `docker-helper`는 네트워크가 없습니다. 전용 볼륨의 소켓 `/run/shnas-docker/helper.sock`으로만 요청을 받습니다.
- 요청은 한 줄 JSON이고 종류는 `writers`, `start`, `stop`, `memory`, `set-memory`뿐입니다.
- `start`와 `stop`은 파일을 쓰는 서비스 아홉 개(`web`, `webdav`, `samba`, `nfs`, `sftp`, `worker`, `media-worker`, `archive-dedup-worker`, `catalog-worker`)에만 듣습니다. 각각 정확히 하나가 있어야 합니다.
- `set-memory`는 `pdf-engine`과 `office`의 메모리 한도만 정해진 범위 안에서 바꿉니다.

`compose.yaml`의 레이블 `com.shnas.writer`와 코드의 목록이 같은지는 `scripts/architecture_lint.py`가 검사합니다.

### 쓰는 서비스를 모두 멈추는 작업

복원처럼 파일과 데이터베이스를 함께 바꾸는 작업은 쓰는 서비스를 모두 멈춘 뒤에 합니다. `rust/src/maintenance.rs`의 `Guard`가 맡습니다.

```mermaid
sequenceDiagram
  participant M as maintenance-controller
  participant H as docker-helper
  participant W as 쓰는 서비스 7개
  M->>H: 목록 확인과 stop
  H->>W: 정지
  M->>M: 잠금 파일과 증명 기록(300초)
  M->>H: 모두 멈췄고 바뀌지 않았는지 확인
  M->>M: 복원 작업
  M->>H: start
  H->>W: 시작
```

증명 파일은 `maintenance-authority` 볼륨에 있고 다른 컨테이너는 이 볼륨을 볼 수 없습니다. 작업이 길면 남은 시간이 3분의 1 아래로 내려갈 때 증명을 갱신합니다. 이미 다른 작업이 잠금을 잡고 있으면 `maintenance-in-progress`로 끝납니다. 예약 백업은 서비스를 멈추지 않습니다. 백업이 일관된 상태를 읽는 방법은 [백업](Backup.md)에 있습니다.

## 네트워크와 볼륨

| 이름 | 연결된 서비스 | 쓰임 |
| --- | --- | --- |
| 기본 네트워크 | 대부분의 서비스 | 내부 호출 |
| `document-engine` | `web`, `pdf-engine` | PDF 엔진을 다른 서비스와 떼어 놓습니다 |
| 호스트 네트워크 | `samba`, `nfs`, `sftp`, `dlna` | 집 네트워크에서 컴퓨터와 TV가 NAS를 찾고, 서버가 그 기기의 진짜 주소를 봅니다 |
| `samba-control` | `worker`, `samba`, `web`(읽기) | 접근 목록과 SMB 상태 |
| `nfs-control` | `worker`, `nfs`, `web`(읽기) | 접근 목록과 NFS 상태 |
| `sftp-control` | `worker`, `sftp`(읽기) | SFTP 계정과 폴더. 비밀번호의 해시가 있어 `web`에는 연결하지 않습니다 |
| `sftp-status` | `sftp`, `web`(읽기) | SFTP 상태와 서버 지문 |
| `sftp-keys` | `sftp` | SSH 서버의 키 |
| `dlna-control` | `worker`, `dlna`, `web`(읽기) | TV에 보이는 폴더와 상태 |
| `docker-helper-socket` | `docker-helper`, `maintenance-controller` | 좁은 Docker 요청 |
| `maintenance-authority` | `maintenance-controller` | 유지보수 증명 |

데이터 폴더의 배치는 [데이터 구조](Data-Model.md)에 있습니다.

## 시작 순서와 상태 확인

### 컨테이너 순서

`web`은 `docrender`, `office`, `pdf-engine`이 건강해진 뒤 시작합니다. `webdav`는 `web`과 `docrender`를 기다립니다. `worker`, `archive-dedup-worker`, `catalog-worker`, `media-worker`, `samba`, `nfs`, `sftp`, `dlna`는 `web`을 기다립니다.

`maintenance-controller`와 `docker-helper`는 아무것도 기다리지 않습니다. 새로 설치할 때 root인 유지보수 서비스가 데이터베이스를 먼저 만들면 소유자가 틀어집니다. 그래서 유지보수 서비스는 데이터베이스 파일이 생길 때까지 500ms마다 확인하며 기다립니다(`rust/src/workers.rs`).

### web이 시작할 때 하는 일

`rust/src/server.rs`의 `run`이 아래 순서로 처리합니다.

1. 설정을 읽습니다. `NAS_SECRET`이 없거나 예시 값이면 시작하지 않습니다.
2. 데이터베이스가 있으면 깨지지 않았는지 검사합니다(`rust/src/lifecycle.rs`). 깨졌으면 비상 읽기 전용이 됩니다.
3. 읽기 전용이 아니면 스키마를 맞추고, 비어 있으면 첫 관리자를 만듭니다.
4. `shared`, `homes`, `teams` 폴더를 만듭니다. SMB와 NFS 컨테이너보다 먼저 만들지 않으면 Docker가 root 소유로 만듭니다.
5. 도중에 멈춘 작업을 정리합니다. 스냅샷, 복원, 공유 전송, 이름 바꾸기, 휴지통, 업로드 순서입니다.
6. 60초마다 도는 정리 작업과 Google 캘린더 동기화를 켭니다.
7. 요청을 받습니다.

5번의 원리는 [데이터 구조](Data-Model.md)에 있습니다.

### 상태 확인

| 서비스 | 방법 | 간격, 제한, 재시도, 시작 유예 |
| --- | --- | --- |
| `web` | `/api/health` | 30초, 5초, 3회, 5초 |
| `docrender` | `scripts/r205_renderer_health.py`가 Office 준비와 글자 추출을 시험 | 30초, 5초, 3회, 10초 |
| `office` | `/healthcheck` | 30초, 10초, 5회, 180초 |
| `pdf-engine` | `/api/v1/info/status` | 30초, 10초, 5회, 120초 |
| `clamav` | `clamdscan --version` | 60초, 10초, 3회, 180초 |
| `nfs` | `shnas nfs-healthcheck`가 상태 파일을 확인 | 30초, 5초, 3회, 10초 |
| `sftp` | `shnas sftp-healthcheck`가 상태 파일을 확인 | 30초, 5초, 3회, 15초 |
| `dlna` | `shnas dlna-healthcheck`가 상태 파일을 확인 | 30초, 5초, 3회, 10초 |

`/api/health`는 읽기 전용 상태에서도 200을 돌려주고 본문의 `status`를 `read_only`로 바꿉니다. 읽기는 여전히 되므로 컨테이너를 다시 시작할 이유가 없습니다.

작업자는 Compose 상태 확인이 없습니다. 대신 반복문이 직접 진행 시각을 `/tmp/shnas-progress-<역할>`에 적습니다. `shnas healthcheck <역할>`로 그 시각을 확인합니다(`rust/src/operations.rs`).

### 비상 읽기 전용

`rust/src/lifecycle.rs`가 관리합니다. 데이터베이스 검사가 실패하거나, 파일 시스템이 읽기 전용으로 바뀌거나, 운영자가 켜면 쓰기를 막습니다. 표시는 데이터 폴더의 `.recovery/emergency-read-only.json`에 남습니다. 이 파일을 해석하지 못해도 읽기 전용으로 봅니다.

SMB, NFS, SFTP는 서버의 문을 지나지 않습니다. 그래서 유지보수 서비스가 읽기 전용인 동안 `samba`, `nfs`, `sftp` 컨테이너를 멈춥니다. 켜고 끄는 명령은 [운영과 문제 해결](Operations.md)에 있습니다.

## 설계에서 고른 것

| 선택 | 이유 |
| --- | --- |
| 실행 파일 하나에 역할 여러 개 | 모든 역할이 같은 스키마와 같은 규칙을 씁니다. `scripts/architecture_lint.py`가 Compose에 이미지 태그가 하나뿐인지 검사합니다 |
| 메모리 할당기 mimalloc | musl의 기본 할당기는 전역 잠금을 씁니다(`rust/src/main.rs`) |
| `MIMALLOC_PURGE_DELAY=0` | 쓰지 않는 메모리를 바로 돌려줍니다. `Dockerfile`에는 부하 뒤 약 240MiB 대신 85MiB라는 측정이 적혀 있습니다 |
| 문서 추출을 자식 프로세스로 실행 | `document-extract` 명령은 설정과 tokio를 켜기 전에 처리하고, 격리된 채 파일을 해석합니다 |
| 이미지 다이제스트 고정 | 기본 이미지와 외부 엔진이 모르는 사이에 바뀌지 않습니다 |

## 알려진 한계

- 데이터베이스가 SQLite 파일 하나입니다. `web`을 여러 대의 서버로 늘릴 수 없습니다.
- 작업자 컨테이너가 멈춰 있어도 Compose는 이상으로 표시하지 않습니다. 오래 진행되지 않은 작업은 관리자 화면의 준비 상태 경고 `jobs-not-progressing`으로 드러납니다.
- 일부 묶음 작업은 `web`의 메모리에만 있습니다. 압축 내려받기 준비가 그렇고, `web`이 다시 시작하면 사라집니다.
