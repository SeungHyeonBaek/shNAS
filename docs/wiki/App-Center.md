# 앱 센터와 애드온

관련 코드: `scripts/app_center.py`, `scripts/app_center_manifest.py`, `deploy/app-center/catalog.json`, `rust/src/apps.rs`, `rust/src/antivirus.rs`, `web/app-center-r217.*`.

## 구조

앱 센터는 `shnas-app-center.service`로 실행되는 Python(aiohttp) 서비스입니다. shNAS 서버가 `/api/v2/app-center/` 요청을 데이터 폴더의 비공개 소켓(`.app-center/control.sock`)으로 이 서비스에 넘기므로(`rust/src/app_center_proxy.rs`) 따로 여는 포트가 없습니다. 서비스는 `/api/v2/me`로 shNAS 세션과 관리자 권한을 확인합니다. 설정은 `/etc/shnas/app-center/config.json`, 상태는 `state_root`(기본 `/var/lib/shnas-app-center`)에 둡니다.

앱은 각각 Docker 컨테이너로 실행되며 shNAS 프로세스 안으로 코드를 불러오지 않습니다. 설치·업데이트·제거·백업을 지원하고, 이미지는 아키텍처별 sha256 다이제스트로 고정합니다.

## 설치

shNAS를 한 번 켠 뒤 서버에서 실행합니다.

```sh
sudo python3 scripts/install_host_services.py --only app-center
```

전용 파이썬 환경을 만들므로 `python3-venv` 패키지와 인터넷 연결이 필요합니다. 주소와 데이터 폴더는 `.env`에서 읽습니다. `.env`를 바꾸거나 shNAS를 업데이트한 뒤에는 다시 실행하세요. `config.json`에서 직접 바꾼 `public_base` 같은 설정은 유지됩니다. 직접 운영하는 프록시에서 앱 센터로 바로 연결하려면 `listen_port`에 포트를 적습니다(예: `deploy/app-center/nginx-control.conf`).

## 앱을 어디서나 열기

앱마다 `https://<앱 id>.<앱 도메인>` 주소를 씁니다. `scripts/setup.py --url https://nas.example.com`으로 설치하면 앱 도메인은 `apps.nas.example.com`이고, 다른 이름은 `--app-domain`으로 정합니다. DNS에 `*.apps.nas.example.com` 레코드를 NAS와 같은 주소로 하나 추가하면 됩니다. 인증서는 설치한 앱에만, 처음 열 때 자동으로 발급됩니다.

이미 설치한 NAS는 `.env`에 `NAS_APP_DOMAIN=apps.<NAS 주소>`를 적고 `COMPOSE_FILE` 끝에 `:compose.apps.yaml`을 붙인 뒤 다음을 실행합니다. `compose.https.yaml`을 쓰고 있어야 합니다.

```sh
sudo python3 scripts/install_host_services.py --only app-center
docker compose up -d
```

직접 운영하는 프록시를 쓰면 `compose.apps.yaml` 대신 `*.<앱 도메인>`을 `config.json`의 `listen_port`로 전달합니다. 프록시는 `Host`와 WebSocket 헤더를 그대로 넘겨야 합니다.

- 앱은 앱 센터의 **열기**로만 들어갈 수 있습니다. 게이트웨이가 관리자 세션을 확인하고, 앱에는 shNAS 쿠키를 넘기지 않습니다. 관리자가 로그아웃하거나 권한을 잃으면 바로 막힙니다.
- 그래서 앱의 전용 휴대폰 앱(예: 미디어 서버 앱)은 이 주소로 연결할 수 없습니다. 브라우저에서만 씁니다.
- NAS 주소의 다른 포트에는 앱을 열지 마세요. 브라우저는 포트가 달라도 쿠키를 같이 씁니다. 하위 도메인은 shNAS 세션 쿠키가 `__Host-`로 시작해 앱이 읽거나 바꿀 수 없습니다.
- 게이트웨이 소켓(`.app-center/gateway/apps.sock`)만 HTTPS 컨테이너에 보입니다. 앱을 설치하고 지우는 소켓은 보이지 않습니다.

## 공식 카탈로그

r236부터 공식 카탈로그(`deploy/app-center/catalog.json`)는 비어 있습니다. 설치하는 사람이 없던 앱 12개를 기본 목록에서 뺐습니다. 필요한 앱은 로컬 애드온으로 추가하거나, 모든 사용자에게 필요한 앱이면 카탈로그에 PR로 추가합니다. 앱 센터 테스트는 `scripts/fixtures/app_center_test_catalog.json`의 고정된 레시피를 씁니다.

기본으로 설치되는 기능 앱(ClamAV 백신, ONLYOFFICE 문서 편집, rHWP 뷰어, Google Calendar)은 아래 "기능 앱"에 있고 그대로 유지됩니다.

## 로컬 애드온

사용자는 매니페스트 파일(`<id>.shnas.json`)로 자기 NAS에만 앱을 추가할 수 있습니다. 애드온은 shnas.cloud로 전송되지 않습니다. 매니페스트는 root 사용자, privileged, 호스트 경로 마운트, 포트 공개를 허용하지 않고 메모리·CPU 상한을 요구합니다. 형식과 검증 규칙은 [addons.md](../addons.md)에 있고, `python3 scripts/app_center.py --check-manifest FILE`로 미리 검사할 수 있습니다.

## 기능 앱

`apps.rs`는 문서 편집기, 백신 같은 선택 기능을 "앱"으로 등록하고 엔드포인트를 연결합니다. 백신은 ClamAV 컨테이너의 clamd INSTREAM 프로토콜을 쓰며, `antivirus.rs`가 검사 대기열, 판정 저장, 격리를 맡습니다. 스캐너가 없어져도 내 파일을 다루는 기능은 계속 동작합니다. 다만 검사하지 않은 파일은 밖으로 내보내지 않으므로 공유 링크, 게스트 다운로드, 문서 편집은 멈춥니다.

`./install.sh`는 메모리가 넉넉하면 백신을 함께 설치합니다(`.env`의 `COMPOSE_PROFILES=apps`, `NAS_ANTIVIRUS_URL=http://clamav:3310`). 처음 켤 때 검사 목록을 내려받느라 몇 분 걸립니다. 백신 없이 설치한 NAS에 추가하려면 `.env`에 이 두 줄을 넣고 `docker compose up -d --build`를 실행합니다.
