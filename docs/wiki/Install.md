# 설치

`./install.sh` 하나로 설정, 빌드, 실행을 끝냅니다. 이 쪽은 필요한 것, 설치가 하는 일, 주소를 고르는 방법, 제거, 자주 생기는 문제를 설명합니다.

관련 코드:

| 파일 | 하는 일 |
| --- | --- |
| `install.sh` | `python3`이 있는지 보고 `scripts/install.py`를 실행 |
| `scripts/install.py` | 기기 확인, 질문, 빌드, 시작, 결과 안내 |
| `scripts/setup.py` | 비밀 키를 만들고 `.env`를 씀 |
| `scripts/install_host_services.py` | 서버에서 직접 도는 systemd 서비스를 설치 |
| `scripts/components.py`, `rust/src/components.json` | 골라서 설치하는 기능. [앱 센터](App-Center.md#shnas-기능) |
| `compose.yaml`, `compose.build.yaml`, `compose.components.yaml`, `compose.https.yaml`, `compose.apps.yaml`, `compose.disks.yaml` | 컨테이너 구성 |
| `deploy/caddy/Caddyfile` | HTTPS와 경로 나누기 |

## 필요한 것

| 항목 | 기준 | 부족하면 |
| --- | --- | --- |
| 운영체제 | 리눅스 | 설치를 멈춤 |
| 프로세서 | 64비트 x86(`x86_64`) 또는 ARM(`aarch64`) | 설치를 멈춤 |
| 빈 디스크 | 12GB | 설치를 멈춤 |
| 메모리 | 3GB. 이미지를 빌드할 때 필요함 | 스왑을 켜라고 알리고 계속 |
| Docker와 Docker Compose | 실행 중이어야 함 | 설치 방법을 보여 주고 멈춤 |
| 포트 80, 443 | 집 안 주소나 도메인으로 열 때 | 멈추고 `--own-proxy`를 안내 |

기준 값은 `scripts/install.py`의 `FREE_GB`, `MEMORY_GB`에 있습니다. 빌드가 끝난 뒤 기본 기능만 켜 두면 메모리를 약 100MB 씁니다.

## 설치하기

```sh
git clone https://github.com/SeungHyeonBaek/shNAS.git
cd shNAS
./install.sh
```

두 가지를 묻습니다. 어디에서 접속할지, 무엇을 함께 설치할지입니다. Enter만 누르면 집 안에서 쓰는 방식과 가장 가벼운 구성이 됩니다.

| 구성 | 들어 있는 것 |
| --- | --- |
| 가볍게 | 파일, 사진, 동기화, 백업 |
| 추천 | 위에 더해 네트워크 드라이브, 백신, 문서 미리보기 |
| 모두 | 위에 더해 NFS, SFTP, TV로 보기, Office 편집, PDF 도구 |

나중에 [앱 센터](App-Center.md#shnas-기능)에서 언제든 더하거나 뺄 수 있습니다.

> **주의:** 공유 링크를 보내려면 백신이 있어야 합니다. 검사하지 않은 파일은 밖으로 내보내지 않기 때문입니다.

질문 없이 설치하려면 옵션을 붙입니다.

| 명령 | 결과 |
| --- | --- |
| `./install.sh --home` | 같은 집 안의 PC와 휴대폰에서 엶 |
| `./install.sh --url https://nas.example.com` | 도메인으로 어디에서나 엶 |
| `./install.sh --local` | 이 컴퓨터에서만 엶 |
| `./install.sh --yes` | 아무것도 묻지 않음. 고른 것이 없으면 `--home`과 가벼운 구성 |
| `./install.sh --features smb,antivirus` | 함께 설치할 기능을 고름. `light`, `all`도 됨 |
| `./install.sh --host-services` | 호스트 서비스도 함께 설치 |

그 밖의 옵션은 `scripts/setup.py`로 그대로 넘어갑니다. 안내 문장은 시스템 언어가 한국어면 한국어로 나옵니다.

### 설치가 하는 일

```mermaid
flowchart TD
  A[기기와 Docker 확인] --> B[접속 방식과 기능 선택]
  B --> C[포트 확인]
  C --> D[setup.py가<br/>.env와 데이터 폴더 준비]
  D --> E[첫 계정을 화면에 표시]
  E --> F[web 이미지 빌드]
  F --> G[docker compose up -d]
  G --> H[최대 180초 동안<br/>/api/health 확인]
  H --> I[호스트 서비스 설치 여부 질문]
  I --> J[열 주소 표시]
```

1. 기기와 Docker를 확인합니다. Docker에 권한이 필요하면 `sudo docker`를 씁니다.
2. 80번과 443번 포트를 다른 프로그램이 쓰는지 봅니다. 8080번이 쓰이고 있으면 8090~8989 가운데 빈 번호를 고릅니다.
3. `scripts/setup.py`가 `.env`를 만듭니다. 비밀 키는 이때 무작위로 정해집니다.
4. 첫 사용자 이름과 비밀번호를 보여 줍니다.
5. 데이터 폴더의 주인을 컨테이너가 쓰는 계정(uid 1000)으로 바꿉니다. 필요할 때만 `sudo`를 씁니다.
6. 이미지를 빌드합니다. 처음에는 기기에 따라 10분에서 1시간쯤 걸립니다.
7. 컨테이너를 켜고 `/api/health`가 응답할 때까지 기다립니다.
8. 디스크 상태, RAID, 경고, 업데이트 버튼, 앱 센터를 설치할지 묻습니다.

중간에 멈추면 `./install.sh`를 옵션 없이 다시 실행합니다. 이미 있는 `.env`는 바꾸지 않습니다. 그래서 `.env`가 있을 때 옵션을 붙이면 거절합니다. 주소를 바꾸려면 [설정](Configuration.md#접속-주소와-https)을 보세요.

릴리스 이미지는 공개 저장소에 올라가 있지 않습니다. `compose.build.yaml`이 이 컴퓨터에서 이미지를 만듭니다.

## 첫 로그인

- 사용자 이름은 기본이 `owner`입니다. `--user`로 바꿀 수 있습니다.
- 비밀번호는 무작위입니다. 설치 화면에 나오고, `.env`의 `NAS_PASSWORD`에도 있습니다.
- `NAS_USER`와 `NAS_PASSWORD`는 계정이 하나도 없을 때 첫 관리자를 만드는 데만 씁니다. 나중에 `.env`에서 바꿔도 비밀번호는 바뀌지 않습니다.
- 사용자 이름이 `admin`이거나 비밀번호가 `admin`인 채로 만들면 첫 로그인 때 비밀번호를 바꿔야 합니다.

로그인하면 "초기 설정 점검"이 다음에 할 일을 알려 줍니다. 적어도 다음 세 가지는 해 두세요.

1. [백업](Backup.md) 위치를 연결하고 전체 NAS 보호를 켭니다.
2. [복구 파일](Recovery.md)을 만들어 이 서버가 아닌 곳에 둡니다.
3. 관리자 계정에 [2단계 인증](Auth-Security.md)을 켭니다.

백신을 설치했다면 공유 링크와 문서 편집은 백신이 검사 목록을 내려받은 뒤에 됩니다. 처음 한 번 몇 분 걸립니다.

## 접속 방식

| | 집 안 (`--home`) | 도메인 (`--url`) | 내 프록시 (`--url --own-proxy`) |
| --- | --- | --- | --- |
| 주소 | `https://shnas.local`과 숫자 주소 | `https://nas.example.com` | `https://nas.example.com` |
| 인증서 | NAS가 직접 만듦 | Let's Encrypt 등 공개 인증서 | 프록시가 맡음 |
| 인터넷에서 접속 | 안 됨 | 됨 | 프록시에 따름 |
| 패스키, Google 캘린더 | 꺼짐 | 켜짐 | 켜짐 |
| 앱 센터의 앱을 다른 기기에서 열기 | 안 됨 | 됨 | `--app-domain`과 프록시 설정이 필요 |
| 필요한 것 | 없음 | DNS, 80·443 포트 | 프록시 설정 |

`--url`에 `--self-signed`를 붙이면 공개 인증서 대신 직접 만든 인증서를 씁니다. `nas.home.arpa`처럼 집 안에서만 쓰는 이름에 알맞습니다.

### 집 안 방식

`compose.https.yaml`의 Caddy가 `deploy/caddy/home/site.caddy`로 동작합니다.

- 사설 주소와 VPN 주소에서 온 접속만 받습니다. 다른 곳에서 오면 응답 없이 끊습니다.
- 숫자 주소와 집 안에서 쓰는 이름(`.local`, `.lan`, `.home`, `.internal`, `.home.arpa`, `.ts.net`)만 받습니다. 다른 웹사이트의 이름이 이 기기를 가리키게 해도 열리지 않습니다.
- 인증서는 접속할 때 만듭니다. `http://<주소>/shnas-home.crt`는 공개 인증서만 내려 주며, 기기에 설치하면 브라우저 경고가 사라집니다.
- 80번과 443번은 IPv4로만 엽니다. Docker가 IPv6 방문자의 주소를 가려서 집 안인지 판단할 수 없기 때문입니다.
- 공유기에서 이 기기의 주소를 고정하세요.

`https://shnas.local`은 이름 찾기(mDNS)로 열립니다. 이름은 [네트워크 드라이브](Network-Drive.md)의 이름과 같습니다.

### 도메인 방식

도메인이 이 기기를 가리키고 공유기에서 80번과 443번 포트가 열려 있어야 합니다. 앱 센터의 앱은 `앱이름.apps.nas.example.com`처럼 앱마다 다른 주소를 씁니다. DNS에 `*.apps.nas.example.com`을 한 번 추가하세요. 이 주소는 `--app-domain`으로 바꿉니다. `example.com`처럼 NAS 주소가 그 아래에 들어가는 도메인은 쓸 수 없습니다.

### 이미 쓰는 프록시가 있을 때

`--own-proxy`는 HTTPS 컨테이너를 켜지 않습니다. 프록시를 다음과 같이 잇습니다.

| 경로 | 보낼 곳 |
| --- | --- |
| `/dav/` | `127.0.0.1:56535` |
| `/office-server/` | `127.0.0.1:56533` |
| 나머지 | `127.0.0.1:8080` |

> **주의:** 프록시는 `X-Forwarded-For`에 실제 접속 주소를 적어야 합니다. 이유는 [설정](Configuration.md#내-리버스-프록시)에 있습니다.

## setup.py 옵션

`scripts/setup.py`만 따로 실행할 수도 있습니다. 이때는 `.env`만 만들고 컨테이너는 켜지 않습니다. 이어서 할 명령을 화면에 보여 줍니다.

| 옵션 | 뜻 |
| --- | --- |
| `--user 이름` | 첫 관리자. 영문 소문자로 시작하는 3~32자. `admin`은 안 됨 |
| `--data-root 폴더` | 파일을 둘 곳. 기본은 설치 폴더의 `data` |
| `--port 번호` | 서버가 이 컴퓨터에서 여는 포트. 기본 8080 |
| `--home [주소]` | 집 안 방식. 주소를 안 쓰면 스스로 찾음. 사설 IPv4만 됨 |
| `--url 주소` | 도메인 방식 |
| `--own-proxy`, `--self-signed` | 위 설명 참고. 둘 중 하나만 |
| `--app-domain 도메인` | 앱 센터의 앱이 쓸 도메인 |
| `--office-url 주소` | Office 편집기를 다른 주소로 열 때 |
| `--features 목록` | 함께 설치할 기능. `light`(기본), `all`, 또는 `smb`, `nfs`, `sftp`, `tv`, `antivirus`, `documents`, `office`, `pdf`를 쉼표로 이음. `--recover`와 함께 쓰면 기본이 `all` |
| `--recover 파일` | [복구 파일](Recovery.md#새-서버에-되살리기)의 키로 새 서버를 준비 |
| `--password-file 파일` | 복구 파일의 비밀번호를 파일에서 읽음 |

`setup.py`가 지키는 규칙은 다음과 같습니다.

- 데이터 폴더는 비어 있어야 합니다. 백업 연결 정보(`.shnas-rclone`)만 있어도 됩니다.
- `.env`는 소유자만 읽을 수 있게(0600) 만듭니다. `.env.example`의 자리 표시가 하나라도 남으면 실패합니다.
- `COMPOSE_FILE`에 필요한 파일을 적습니다. 그래서 이후에는 `docker compose up -d`만 실행하면 됩니다.
- 컨테이너 네트워크는 `10.231.76`부터 `10.231.255`까지 가운데 비어 있는 자리를 고릅니다.

`COMPOSE_FILE`에 들어가는 파일은 다음과 같습니다.

| 파일 | 언제 |
| --- | --- |
| `compose.yaml`, `compose.build.yaml`, `compose.components.yaml` | 항상 |
| `compose.disks.yaml` | `/mnt`에 나중에 붙인 디스크를 컨테이너가 볼 수 있을 때 |
| `compose.https.yaml` | `--home`이나 `--url`. `--own-proxy`면 뺌 |
| `compose.apps.yaml` | HTTPS를 shNAS가 맡고 도메인이 있을 때 |

## 호스트 서비스

컨테이너는 서버의 디스크를 보거나 다른 컨테이너를 켤 수 없습니다. 그런 일은 서버에서 직접 도는 서비스가 맡습니다. 모두 선택입니다.

| 이름 | 하는 일 | 자세히 |
| --- | --- | --- |
| `storage-health` | 디스크 상태와 빈 공간 | [저장소](Storage.md#디스크-상태) |
| `storage-pool` | RAID 풀 | [저장소](Storage.md#raid-풀) |
| `observability` | 서비스, 백업, 인증서 경고 | [운영](Operations.md) |
| `app-center` | Docker 앱 설치 | [앱 센터](App-Center.md) |
| `updater` | 웹에서 누르는 업데이트 | [업데이트](Updates.md) |

```sh
sudo python3 scripts/install_host_services.py                    # 모두
sudo python3 scripts/install_host_services.py --only updater     # 하나만
```

shNAS를 한 번 켠 뒤에 설치합니다. `.env`를 바꾼 뒤에도 다시 실행하세요. 필요한 패키지와 파일 위치는 [저장소](Storage.md#호스트-서비스-설치)에 있습니다.

## 제거

파일을 남기고 프로그램만 지우는 순서입니다. 설치 폴더에서 실행합니다.

```sh
sudo python3 scripts/install_host_services.py --remove   # 호스트 서비스를 설치했을 때
docker compose down                                      # 컨테이너를 멈추고 지움
```

- 파일과 데이터베이스는 데이터 폴더(`.env`의 `NAS_DATA_ROOT`)에 그대로 남습니다. Docker 볼륨이 아니라 서버의 폴더이기 때문입니다.
- `install_host_services.py --remove`는 RAID 풀과 앱 센터의 앱 데이터를 지우지 않습니다.
- `.env`를 데이터 폴더와 함께 보관하세요. 2단계 인증과 백업을 여는 키가 들어 있습니다.
- `docker compose down -v`를 쓰면 이름 있는 볼륨도 지워집니다. 인증서, 네트워크 드라이브 상태, 백신 목록이 여기에 있습니다. 사용자 파일은 없습니다.

> **주의:** 데이터 폴더의 기본 위치는 설치 폴더 안의 `data`입니다. 설치 폴더를 통째로 지우면 파일도 함께 지워집니다.

다시 설치할 때는 같은 `.env`와 데이터 폴더를 두고 `./install.sh`를 실행합니다. `.env` 없이 설치하면 새 키가 만들어지고, `setup.py`는 비어 있지 않은 데이터 폴더를 거절합니다.

## 자주 생기는 문제

| 증상 | 이유와 해결 |
| --- | --- |
| "다른 프로그램이 80, 443번 포트를 쓰고 있습니다" | 그 프로그램을 끄거나 `--url 주소 --own-proxy`로 설치 |
| "Docker가 실행 중이 아닙니다" | `sudo systemctl start docker` |
| 빌드 중에 멈추거나 `Killed`가 나옴 | 메모리 부족. 스왑을 3GB 이상 켜고 다시 실행 |
| "서버가 응답하지 않습니다" | `docker compose logs web`에서 이유를 확인 |
| 브라우저가 인증서를 경고함 | 집 안 방식에서는 정상. `shnas-home.crt`를 설치 |
| `shnas.local`이 안 열림 | 이름 찾기를 막는 공유기나 VPN. 숫자 주소를 사용 |
| 집 안 주소가 갑자기 안 열림 | NAS의 주소가 바뀜. `.env`의 `NAS_SITE_HOST`를 고치고 `docker compose up -d` |
| 공유 링크와 문서 편집이 안 됨 | 백신이 없거나 목록을 받는 중. `docker compose ps`에서 `clamav` 확인 |
| `.env`가 있어 옵션을 거절함 | 정상. 옵션 없이 실행하거나 `.env`를 직접 고침 |
| `--recover`를 거절함 | `install.sh`가 아니라 `scripts/setup.py --recover`를 사용 |

켜진 뒤에 생기는 문제는 [운영](Operations.md)을 보세요.

## 알려진 한계

- 설치한 뒤에 접속 방식을 바꾸는 명령은 없습니다. `.env`를 직접 고칩니다.
- 집 안 방식에서는 패스키와 Google 캘린더 연결을 쓸 수 없습니다. 둘 다 도메인이 필요합니다.
- 설치에는 인터넷이 필요합니다. 이미지를 빌드할 때 필요한 프로그램을 내려받습니다.
