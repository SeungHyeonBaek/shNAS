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

## 공식 카탈로그

r236부터 공식 카탈로그(`deploy/app-center/catalog.json`)는 비어 있습니다. 설치하는 사람이 없던 앱 12개를 기본 목록에서 뺐습니다. 필요한 앱은 로컬 애드온으로 추가하거나, 모든 사용자에게 필요한 앱이면 카탈로그에 PR로 추가합니다. 앱 센터 테스트는 `scripts/fixtures/app_center_test_catalog.json`의 고정된 레시피를 씁니다.

기본으로 설치되는 기능 앱(ClamAV 백신, ONLYOFFICE 문서 편집, rHWP 뷰어, Google Calendar)은 아래 "기능 앱"에 있고 그대로 유지됩니다.

## 로컬 애드온

사용자는 매니페스트 파일(`<id>.shnas.json`)로 자기 NAS에만 앱을 추가할 수 있습니다. 애드온은 shnas.cloud로 전송되지 않습니다. 매니페스트는 root 사용자, privileged, 호스트 경로 마운트, 포트 공개를 허용하지 않고 메모리·CPU 상한을 요구합니다. 형식과 검증 규칙은 [addons.md](../addons.md)에 있고, `python3 scripts/app_center.py --check-manifest FILE`로 미리 검사할 수 있습니다.

## 기능 앱

`apps.rs`는 문서 편집기, 백신 같은 선택 기능을 "앱"으로 등록하고 엔드포인트를 연결합니다. 백신은 ClamAV 컨테이너의 clamd INSTREAM 프로토콜을 쓰며, `antivirus.rs`가 검사 대기열, 판정 저장, 격리를 맡습니다. 스캐너가 없어져도 파일 기능은 계속 동작하고 검사만 멈춥니다.
