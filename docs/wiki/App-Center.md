# 앱 센터와 애드온

shNAS에 기능을 더하는 방법은 세 가지입니다. 이름이 비슷하지만 서로 다른 코드가 맡습니다.

| 종류 | 예 | 관리하는 코드 |
| --- | --- | --- |
| shNAS 기능 | 네트워크 드라이브, 백신, Office 편집, PDF 도구 | `rust/src/components.rs`, `scripts/components.py` |
| 기능 앱 | 백신, 문서 편집기, 한글 뷰어, Google 캘린더의 연결과 권한 | `rust/src/apps.rs` |
| 앱 센터의 앱 | 직접 추가한 Docker 앱 | `scripts/app_center.py` |

shNAS 기능은 컨테이너를 설치하고 지웁니다. 기능 앱은 설치된 서비스의 주소와 권한을 정합니다. 앱 센터의 앱은 shNAS 옆에서 따로 도는 프로그램이고, shNAS의 파일이나 데이터베이스를 보지 못합니다.

## 관련 코드

| 파일 | 하는 일 |
| --- | --- |
| `rust/src/components.json` | 골라서 설치하는 기능의 목록. 서버와 스크립트가 함께 읽음 |
| `rust/src/components.rs`, `web/components-r293.js` | 설치 여부, 웹의 요청, 화면 |
| `scripts/components.py`, `compose.components.yaml` | 실제 설치와 제거 |
| `rust/src/apps.rs` | 기능 앱의 등록, 권한, 연결 주소 |
| `rust/src/antivirus.rs` | 백신 검사 대기열과 판정 |
| `rust/src/app_center_proxy.rs` | `/api/v2/app-center/` 요청을 앱 센터 서비스로 전달 |
| `scripts/app_center.py` | 앱 센터 서비스. 설치, 게이트웨이, 방화벽 |
| `scripts/app_center_manifest.py` | 애드온 매니페스트 검사 |
| `deploy/app-center/` | 카탈로그, 설정 예제, systemd 서비스 |
| `web/app-center-r217.js` | 화면 |

## shNAS 기능

기본 설치에는 파일, 사진, 동기화, 백업처럼 모두가 쓰는 것만 있습니다. 무거운 기능은 필요할 때 설치합니다. 설치하지 않은 기능은 컨테이너가 없어 메모리와 디스크를 쓰지 않습니다.

| 이름 | 기능 | 컨테이너 | 메모리 | 디스크 |
| --- | --- | --- | --- | --- |
| `smb` | 네트워크 드라이브 | `samba` | 25MB | 340MB |
| `nfs` | NFS 공유 | `nfs` | 5MB | 없음 |
| `sftp` | [SFTP](SFTP.md) | `sftp` | 10MB | 없음 |
| `tv` | [TV로 보기](DLNA.md) | `dlna` | 5MB | 없음 |
| `antivirus` | 백신 | `clamav` | 1GB | 400MB |
| `documents` | 문서 미리보기, 본문 검색, OCR | `docrender` | 10MB | 1.9GB |
| `office` | Office 편집. 백신도 함께 설치 | `office` | 450MB | 5.4GB |
| `pdf` | PDF 도구 | `pdf-engine` | 850MB | 3.3GB |

메모리는 쉬고 있을 때 잰 어림값입니다.

웹에서는 **앱 센터 > shNAS 기능**에서 설치합니다. 서버에서는 설치 폴더에서 실행합니다.

```sh
sudo python3 scripts/components.py                # 목록
sudo python3 scripts/components.py add office
sudo python3 scripts/components.py remove office
```

제거하면 컨테이너와 이미지를 지웁니다. 설정과 볼륨은 남아서 다시 설치하면 이어서 쓸 수 있습니다. 저장한 파일은 건드리지 않습니다.

```mermaid
sequenceDiagram
  participant W as web
  participant I as .updater/inbox
  participant U as shnas-updater.service
  participant D as Docker
  W->>W: 감사 로그에 기록
  W->>I: 이름과 설치 여부만 남김
  I->>U: shnas-updater.path가 깨움
  U->>U: 디스크와 메모리 확인
  U->>D: 이미지 빌드 또는 내려받기
  U->>D: .env를 바꾸고 docker compose up
  alt 서버가 응답함
    U->>W: components.json에 완료
  else 응답 없음
    U->>D: 이전 .env로 되돌림
  end
```

- 웹 서버는 Docker를 만지지 못합니다. 정해진 이름 하나와 켜고 끄기만 요청할 수 있고, 호스트의 서비스가 이름을 다시 검사합니다.
- 고른 결과는 `.env`의 `COMPOSE_PROFILES`에 있습니다. `compose.components.yaml`이 이 값을 읽어 컨테이너를 고르고, 서버에는 `NAS_COMPONENTS`로 알려 줍니다.
- 설치하다가 전원이 끊기면 다음에 서비스가 돌 때(켠 뒤 1분) 이어서 끝내거나 그만두고, 화면에 알려 줍니다.
- 문서 기능이 없는 동안 올린 문서는 기다렸다가, 기능을 설치하면 색인합니다.
- `COMPOSE_FILE`에 `compose.components.yaml`이 없는 예전 설치는 모든 기능이 켜져 있습니다. 처음 제거할 때 이 파일을 추가합니다.
- 설치하지 않은 서비스의 주소는 서버가 시작할 때 지웁니다. 그래서 그 기능의 화면과 API가 저절로 꺼집니다.
- `components.json`에 새 기능을 더하고 `compose.components.yaml`에 프로필을 적으면 설치와 제거가 함께 됩니다. 화면의 이름과 설명은 `web/components-r293.js`에 적습니다. `scripts/components_ui_test.js`가 빠진 것을 찾아냅니다.

API는 `GET`, `POST /api/v2/admin/components`이고 관리자만 씁니다. 누가 무엇을 요청했는지는 감사 로그에 `component.add.requested`, `component.remove.requested`로 남습니다.

## 앱 센터의 구조

```mermaid
flowchart LR
  B[브라우저] --> C[HTTPS 앞단]
  C -->|관리 화면| W[web]
  W -->|control.sock| S[앱 센터 서비스]
  C -->|앱 주소<br/>apps.sock| S
  S -->|설치와 제거| D[Docker]
  S -->|세션 확인| W
  S -->|게이트웨이| A[앱 컨테이너]
```

앱 센터는 `shnas-app-center.service`로 실행되는 Python(aiohttp) 서비스입니다. Docker를 다루므로 컨테이너가 아니라 서버에서 root로 실행합니다. 밖으로 여는 포트는 없고, 데이터 폴더의 소켓으로만 요청을 받습니다.

| 소켓 | 보이는 곳 | 할 수 있는 일 |
| --- | --- | --- |
| `.app-center/control.sock` | web 컨테이너 | 설치, 제거, 목록 |
| `.app-center/gateway/apps.sock` | HTTPS 컨테이너 | 설치한 앱을 여는 일만 |

서비스는 요청을 그대로 믿지 않습니다. 받은 쿠키로 `/api/v2/me`를 다시 불러 세션을 확인합니다. 내용을 바꾸는 요청은 CSRF 토큰과 출처도 확인하고, shNAS가 읽기 전용 상태이면 거부합니다(`recovery-read-only`). 목록을 뺀 모든 기능은 관리자만 씁니다.

`rust/src/app_center_proxy.rs`가 넘기는 요청은 32KiB, 응답은 4MiB, 시간은 25초까지입니다. 헤더도 정해진 7개만 넘깁니다.

| 위치 | 내용 |
| --- | --- |
| `/etc/shnas/app-center/config.json` | 설정 |
| `/etc/shnas/app-center/catalog.json` | 공식 카탈로그 |
| `/var/lib/shnas-app-center/state.sqlite` | 설치 상태, 작업, 등록한 애드온, 기록 |
| `/var/lib/shnas-app-center/volumes/<앱>/` | 앱의 데이터 |
| `/var/lib/shnas-app-center/backups/<앱>/` | 앱 데이터의 백업 |

## 설치

shNAS를 한 번 켠 뒤 서버에서 실행합니다.

```sh
sudo python3 scripts/install_host_services.py --only app-center
```

전용 파이썬 환경을 만들므로 `python3-venv` 패키지와 인터넷 연결이 필요합니다. 주소와 데이터 폴더는 `.env`에서 읽습니다. `.env`를 바꾸거나 shNAS를 업데이트한 뒤에는 다시 실행하세요. `config.json`에서 직접 바꾼 설정은 유지됩니다.

직접 운영하는 프록시에서 앱 센터로 바로 연결하려면 `listen_port`에 포트를 적습니다. 서버 자신의 주소(127.0.0.1)에서만 듣습니다. 예시는 `deploy/app-center/nginx-control.conf`에 있습니다.

## 공식 카탈로그

공식 카탈로그(`deploy/app-center/catalog.json`)에는 실제로 쓰이는 앱만 둡니다. 지금은 비어 있습니다. 설치하는 사람이 없던 앱 12개를 r236에서 뺐습니다. 필요한 앱은 로컬 애드온으로 추가합니다. 모든 사용자에게 필요한 앱이면 카탈로그에 PR로 추가합니다.

카탈로그는 인터넷에서 따로 받지 않습니다. shNAS와 함께 배포되고, 설치 스크립트가 root만 읽을 수 있는 곳에 복사합니다. 파일 자체에 별도의 서명은 없으며, 배포물의 서명은 [업데이트](Updates.md)가 확인합니다. 앱의 이미지는 태그가 아니라 아키텍처별 sha256 다이제스트로 고정하므로, 같은 이름의 다른 이미지로 바뀌지 않습니다.

시험은 `scripts/fixtures/app_center_test_catalog.json`의 고정된 목록을 씁니다.

## 로컬 애드온

매니페스트 파일(`<id>.shnas.json`)로 자기 NAS에만 앱을 추가할 수 있습니다. 애드온의 정보는 shnas.cloud로 보내지 않습니다. 필드와 규칙은 [애드온 만들기](../addons.md)에 있습니다.

| 규칙 | 값 |
| --- | --- |
| 이미지 저장소 | `docker.io`, `ghcr.io`, `docker.gitea.com` |
| 이미지 | 다이제스트 필수. 태그 금지 |
| 실행 사용자 | root 금지 |
| 메모리, CPU | 64–4,096MiB, 0.1–2개 |
| 데이터 경로 | 최대 4개. 정해진 위치 아래만 |
| 한 NAS의 애드온 수 | 20개 |

모르는 필드가 있으면 거부합니다. 그래서 `privileged`, 호스트 폴더 연결, 포트 공개를 적을 방법이 없습니다. 서비스를 켜지 않고도 검사할 수 있습니다.

```sh
python3 scripts/app_center.py --check-manifest my-app.shnas.json
```

새 버전을 등록하려면 `version`이 더 커야 합니다(`version-not-newer`). 데이터가 달라지지 않도록 `volumes`와 `user`는 바꿀 수 없습니다(`addon-storage-changed`).

## 설치와 제거의 흐름

```mermaid
sequenceDiagram
  participant A as 관리자
  participant S as 앱 센터 서비스
  participant D as Docker
  A->>S: plan
  S-->>A: 권한 목록과 plan_id
  A->>S: execute와 확인한 plan_id
  S->>S: 계획을 다시 계산해 비교
  S->>D: 다이제스트로 이미지 받기
  S->>S: 관리자 세션 다시 확인
  S->>D: 네트워크와 컨테이너 만들기
  S->>S: 응답할 때까지 최대 90초 확인
  S-->>A: 작업 상태
```

`plan_id`는 계획 전체의 해시입니다. 관리자가 확인한 뒤 앱이나 권한이 바뀌었으면 `plan-changed`로 거부합니다. 같은 `request_id`로 다시 보낸 요청은 새 작업을 만들지 않습니다. 작업은 한 번에 하나씩 하고, 8개까지 기다립니다.

| 작업 | 하는 일 |
| --- | --- |
| `install` | 이미지를 받고 컨테이너를 만들어 응답을 확인 |
| `update` | 데이터를 백업한 뒤 새 이미지로 다시 만듦 |
| `backup` | 앱을 잠깐 멈추고 데이터를 tar로 저장. 4GiB, 파일 10만 개까지 |
| `start`, `stop`, `restart` | 켜고 끄기 |
| `remove` | 컨테이너와 네트워크를 지움. **데이터는 남김** |

설치, 업데이트, 백업에는 디스크 여유가 3GiB 이상 필요합니다. 설치와 시작에는 앱의 메모리에 768MiB를 더한 여유가 필요합니다. 부족하면 `insufficient-disk`나 `insufficient-memory`입니다.

서비스가 다시 시작되면 하던 작업을 실패로 표시합니다(`service-restarted`). 업데이트가 실패해도 이전 버전으로 저절로 돌아가지 않습니다. 백업 파일은 남아 있습니다.

### API

모두 `/api/v2/app-center/` 아래에 있습니다.

| 경로 | 하는 일 |
| --- | --- |
| `GET catalog` | 앱 목록과 상태. 일반 사용자에게는 설정과 오류를 뺌 |
| `POST plan`, `POST execute` | 계획과 실행 |
| `GET jobs/{id}` | 작업 상태 |
| `POST addons/preview`, `POST addons/register` | 애드온 미리보기와 등록 |
| `GET addons/template`, `GET addons/{id}` | 예제와 등록한 매니페스트 |
| `POST launch` | 앱을 여는 주소 만들기 |
| `POST credentials` | 앱의 첫 비밀번호 보기 |

## 앱의 격리

| 항목 | 값 |
| --- | --- |
| 파일 시스템 | 읽기 전용 루트. `/tmp`는 메모리 128MiB |
| 데이터 | 그 앱의 폴더만. 사용자 파일은 연결하지 않음 |
| 권한 | 리눅스 권한 전부 제거, 새 권한 금지, root 금지 |
| 자원 | 메모리와 CPU 한도, 프로세스 256개 |
| 네트워크 | 앱마다 따로 만든 네트워크. IPv6 끔 |
| 로그 | 5MiB 파일 2개 |

인터넷은 기본으로 막습니다. 관리자가 설치할 때 허용할 수 있습니다. 허용해도 집 안 네트워크, 다른 컨테이너, 서버 자신에게는 새 연결을 만들 수 없습니다. 서비스가 시작할 때 `iptables`에 사설 주소를 막는 규칙을 넣습니다.

컨테이너와 네트워크에는 라벨을 붙입니다. 이름이 같아도 앱 센터가 만든 라벨이 없으면 건드리지 않습니다(`not-managed-container`).

## 앱을 어디서나 열기

앱마다 `https://<앱 id>.<앱 도메인>` 주소를 씁니다. `scripts/setup.py --url https://nas.example.com`으로 설치하면 앱 도메인은 `apps.nas.example.com`입니다. 다른 이름은 `--app-domain`으로 정합니다. DNS에 `*.apps.nas.example.com`을 NAS와 같은 주소로 하나 추가합니다.

인증서는 앱을 처음 열 때 발급합니다. 앞단 프록시가 발급하기 전에 앱 센터에 물어보고, 설치한 앱의 이름일 때만 진행합니다. 없는 이름으로 접속해 발급 한도를 쓰게 만들 수 없습니다.

이미 설치한 NAS는 `.env`에 `NAS_APP_DOMAIN=apps.<NAS 주소>`를 적고 `COMPOSE_FILE` 끝에 `:compose.apps.yaml`을 붙인 뒤 다음을 실행합니다. `compose.https.yaml`을 쓰고 있어야 합니다.

```sh
sudo python3 scripts/install_host_services.py --only app-center
docker compose up -d
```

직접 운영하는 프록시를 쓰면 `compose.apps.yaml` 대신 `*.<앱 도메인>`을 `config.json`의 `listen_port`로 넘깁니다. 프록시는 `Host`와 WebSocket 헤더를 그대로 넘겨야 합니다.

### 게이트웨이

앱 센터의 **열기**를 누르면 60초 동안 한 번만 쓸 수 있는 주소를 만듭니다. 그 주소로 들어오면 앱 도메인에만 쓰는 쿠키(`__Host-shnas_app`)를 1시간 동안 줍니다.

- 요청마다 원래 shNAS 세션이 살아 있고 관리자인지 다시 확인합니다. 로그아웃하거나 권한을 잃으면 바로 막힙니다. 열린 WebSocket은 15초마다 확인합니다.
- shNAS의 쿠키는 앱에 넘기지 않습니다. 앱이 shNAS 쿠키와 같은 이름의 쿠키를 만드는 것도 막습니다.
- 앱 주소로 바로 들어오면 앱 센터에서 열라는 안내만 나옵니다.

> **주의:** NAS 주소의 다른 포트에 앱을 열지 마세요. 브라우저는 포트가 달라도 쿠키를 같이 씁니다. 하위 도메인은 shNAS 세션 쿠키가 `__Host-`로 시작해 앱이 읽거나 바꿀 수 없습니다.

## 기능 앱

기능 앱은 다른 회사의 코드를 shNAS 프로세스에 불러오지 않습니다. 옆 컨테이너의 주소와 허용한 권한만 기록합니다. shNAS는 이미 가진 코드로 그 주소에 요청합니다.

| 앱 | 권한 | 연결 |
| --- | --- | --- |
| `clamav` | 파일 검사 | clamav 컨테이너 |
| `onlyoffice` | 문서 편집, 변환 | office 컨테이너 |
| `rhwp` | 한글 문서 미리보기, 변환 | docrender 컨테이너 |
| `google-calendar` | 일정 동기화 | shNAS 안에서 실행 |

- 앱이 선언할 수 있는 권한은 `rust/src/apps.rs`의 `CAPABILITIES`에 있는 7개뿐입니다. 관리자는 선언한 것 중 일부만 허용할 수 있습니다.
- 주소는 `호스트:포트`만 받습니다. 사설 주소나 점이 없는 컨테이너 이름이어야 합니다. 외부 주소를 거부하므로 파일 내용이 인터넷으로 나가는 통로가 되지 않습니다.
- 끄거나 권한을 빼면 다음 요청부터 바로 쓰지 않습니다. 허용 여부를 캐시하지 않고 매번 데이터베이스에서 읽습니다.
- `.env`에 주소가 있으면 처음 시작할 때 저절로 등록합니다. 관리자가 한 번이라도 바꾼 앱은 `.env`보다 관리자의 선택을 따릅니다.

목록은 `GET /api/v2/apps`, 바꾸는 일은 `/api/v2/admin/apps/{plan,install,state,uninstall}`입니다. 문서 편집기는 [미리보기와 문서](Media-Documents.md)에, Google 캘린더는 [WebDAV와 일정](Protocols.md)에 있습니다.

## 백신

`rust/src/antivirus.rs`가 ClamAV에 파일 내용을 보내고 판정을 받습니다(clamd의 `INSTREAM`). 백신 컨테이너는 데이터 폴더와 키를 받지 않습니다.

```mermaid
stateDiagram-v2
  [*] --> 대기: 파일이 바뀜 또는 검사 요청
  대기 --> 검사중: 작업자가 맡음
  검사중 --> 깨끗함: 사본 보관
  검사중 --> 감염: 증거 사본 보관
  검사중 --> 건너뜀: 너무 큼
  검사중 --> 대기: 검사하는 동안 파일이 바뀜
  검사중 --> 오류: 3번 실패
  깨끗함 --> 대기: 사본을 비운 뒤 다시 필요함
```

1. 파일을 비공개 폴더(`.antivirus`)에 복사하면서 원본이 바뀌지 않았는지 확인합니다.
2. 사본을 32KiB씩 백신에 보냅니다.
3. 판정을 적기 전에 원본이 그대로인지 다시 확인합니다.
4. 깨끗하면 사본을 보관합니다. 공유 링크와 게스트에게는 이 사본을 보냅니다.

사본을 쓰는 이유는 검사한 내용과 보내는 내용을 같게 하려는 것입니다. 보내는 규칙은 [보안 설계](Security-Design.md)에 있습니다.

| 설정 | 기본값 | 뜻 |
| --- | --- | --- |
| `NAS_AV_MAX_BYTES` | 2GiB | 검사할 수 있는 최대 크기 |
| `NAS_AV_TIMEOUT_SECONDS` | 120 | 파일 하나의 제한 시간 |
| `NAS_AV_MAX_CONCURRENT` | 4 | 동시에 검사하는 수 |
| `NAS_AV_STORAGE_MAX_BYTES` | 8GiB | 보관하는 사본의 합계 |
| `NAS_AV_STORAGE_MAX_ARTIFACTS` | 20,000 | 보관하는 사본의 수 |
| `NAS_AV_QUARANTINE` | 켜짐 | 감염된 파일의 증거 사본 보관 |

보관 공간이 모자라면 오래 쓰지 않은 깨끗한 사본부터 지웁니다. 그 파일은 다음에 필요할 때 다시 검사합니다. 감염된 파일의 증거 사본은 저절로 지우지 않습니다.

> **주의:** 감염된 파일을 찾아도 원본은 그대로 둡니다. 네트워크 드라이브처럼 다른 프로그램이 같은 이름의 파일을 동시에 바꿀 수 있어서, 엉뚱한 파일을 지울 위험이 있기 때문입니다. 밖으로 나가는 길만 막히므로 원본은 직접 지우세요.

표는 `antivirus_queue`(대기열), `antivirus_scans`(판정), `antivirus_blobs`(사본), `antivirus_evidence`(증거)입니다. 상태는 `GET /api/v2/admin/antivirus`, 다시 검사는 `POST /api/v2/admin/antivirus/rescan`입니다.

### 백신 켜기

[shNAS 기능](#shnas-기능)에서 백신을 설치합니다. 서버에서는 `sudo python3 scripts/components.py add antivirus`를 실행합니다.

처음 켤 때 검사 목록을 받느라 몇 분 걸립니다. 목록을 받지 못하면 백신을 시작하지 않습니다. 빈 목록으로 켜면 모든 파일이 깨끗하다고 나오기 때문입니다(`clamav-entrypoint.sh`). 이후에는 하루 12번 새 목록을 확인합니다.

백신이 꺼지면 공유 링크, 게스트 다운로드, 문서 편집이 멈춥니다. 내 파일을 다루는 기능은 계속됩니다.

## 알려진 한계

- 앱 주소는 브라우저와 관리자만 쓸 수 있습니다. 앱의 전용 휴대폰 앱은 이 주소에 로그인할 수 없습니다.
- 일반 사용자에게 앱을 열어 주는 기능은 없습니다.
- 앱의 데이터는 shNAS의 [백업](Backup.md)이 아니라 앱 센터의 `backup`으로 저장합니다.
- 2GiB보다 큰 파일은 기본 설정에서 검사하지 못하므로 공유 링크로 내보낼 수 없습니다. ClamAV의 한도도 2GiB이므로 shNAS 설정만 올려서는 바뀌지 않습니다.
