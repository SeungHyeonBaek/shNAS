# shNAS

**한국어** · [English](README.en.md)

shNAS는 개인·소규모 팀용 자체 호스팅 NAS입니다. Rust 백엔드 하나가 파일, 공유, 보안폴더, 캘린더·주소록, 백업, 스냅샷을 처리하고, 웹과 Android 앱이 같은 API를 사용합니다.

Synology, TrueNAS와 무엇이 다르고 무엇이 부족한지는 [비교 문서](docs/wiki/Comparison.md)에 적었습니다.

## 구성

| 경로 | 내용 |
| --- | --- |
| `rust/` | 핵심 서버(axum). 인증, 파일·보안폴더, 공유, WebDAV, CalDAV/CardDAV, 백업, 스토리지 풀 |
| `web/` | 웹 UI. 빌드 단계 없이 정적 파일로 제공됩니다. |
| `scripts/app_center.py` | 앱 센터 서비스(Python, aiohttp). Docker 앱 설치·업데이트·백업과 로컬 애드온 |
| `scripts/app_center_manifest.py` | 애드온 매니페스트 검증과 앱 센터 공통 함수 |
| `scripts/update.py` | 소스로 설치한 NAS를 안전하게 업데이트하고, 실패하면 되돌림 |
| `scripts/official_update.py` | shnas.cloud에서 서명된 공식 업데이트를 확인·다운로드·적용 |
| `android/` | Android 클라이언트 |
| `clients/` | 동기화 CLI와 데스크톱 동기화 앱 |
| `deploy/` | 앱 카탈로그, systemd 유닛, nginx 설정, 릴리스 공개키 |
| `docs/` | 사용, 운영, 구현 문서. [위키](https://shnas.cloud/wiki/)에서 읽거나 [docs/wiki/Home.md](docs/wiki/Home.md)에서 시작 |

## 직접 실행

64비트 리눅스(x86 또는 ARM), Docker, 빈 디스크 공간 12GB가 필요합니다. 설치할 때 메모리는 3GB 이상이 좋습니다.

```sh
git clone https://github.com/SeungHyeonBaek/shNAS.git
cd shNAS
./install.sh
```

어디에서 접속할지, 무엇을 함께 설치할지 물어보고 설정, 빌드, 실행을 끝낸 뒤 **열 주소와 첫 비밀번호**를 보여 줍니다. 그냥 Enter를 누르면 같은 집 안의 PC와 휴대폰에서 `https://shnas.local`이나 `https://192.168.0.10` 같은 주소로 열리게 설치됩니다. 중간에 멈춰도 다시 실행하면 이어서 합니다.

처음에는 파일, 사진, 동기화, 백업만 켜져 가볍습니다. 네트워크 드라이브, 백신, 문서 미리보기, Office 편집, PDF 도구는 **앱 센터**에서 필요할 때 설치하고 언제든 제거합니다. 공유 링크를 보내려면 백신이 필요합니다.

집 안 주소는 이 NAS가 직접 만든 인증서를 쓰기 때문에 브라우저가 처음에 한 번 경고합니다. 설치할 때 나오는 인증서 파일을 기기에 넣으면 경고가 사라집니다. 인터넷에서는 열리지 않습니다.

설치가 끝나면 **관리 → 백업 예약 → 백업 위치**에서 외장 디스크, 다른 NAS, S3 호환 저장소, Google Drive를 연결하세요.

백업을 켠 다음에는 **복구 파일**을 만들어 이 서버가 아닌 곳에 보관하세요. 백업은 암호화되어 있어서, 서버가 고장 났을 때 이 파일이 없으면 열 수 없습니다.

```sh
sudo python3 scripts/recovery_kit.py save my-nas.kit
```

서버를 잃었을 때는 새 서버에서 `python3 scripts/setup.py --recover my-nas.kit`을 실행하고 화면에 나오는 명령을 따라 하면 계정과 파일이 돌아옵니다. 자세한 내용은 [복구 안내](docs/wiki/Recovery.md#새-서버에-되살리기)에 있습니다.

디스크 상태(SMART), RAID 풀, 운영 경고, 앱 센터, 웹에서 누르는 업데이트 버튼은 설치할 때 물어봅니다. 나중에 추가하려면 `sudo python3 scripts/install_host_services.py`를 실행하세요.

### 네트워크 드라이브

관리 화면의 "기능"에서 네트워크 드라이브를 켜고 설정에서 비밀번호를 만들면, Windows 탐색기나 Mac Finder에서 내 파일과 팀 폴더를 바로 엽니다. 집 안 네트워크와 VPN에서만 열립니다. [자세한 내용](docs/wiki/Network-Drive.md)

Linux 컴퓨터와 TV 플레이어는 관리 화면에서 [NFS](docs/wiki/NFS.md)로 연결합니다.

FileZilla, WinSCP, rclone, restic, rsync는 앱 센터에서 SFTP를 설치하면 연결됩니다. [자세한 내용](docs/wiki/SFTP.md)

TV와 셋톱박스는 앱 센터에서 "TV로 보기"를 설치하면 앱 없이 재생합니다. [자세한 내용](docs/wiki/DLNA.md)

### 내 주소로 접속하기

집 밖에서 쓰려면 설치할 때 2번을 고르거나 주소를 함께 넣으세요. 인증서 발급과 갱신, Office 편집기, WebDAV, 패스키가 그 주소에 맞춰 설정됩니다.

```sh
./install.sh --url https://nas.example.com                 # 공개 주소. 80·443 포트가 열려 있어야 함
./install.sh --url https://nas.home.arpa --self-signed     # 집 안에서만 쓰는 이름
./install.sh --url https://nas.example.com --own-proxy     # 이미 쓰는 리버스 프록시나 터널이 있을 때
```

앱 센터에서 설치한 앱은 `앱이름.apps.nas.example.com`처럼 앱마다 다른 주소로 열립니다. DNS에 `*.apps.nas.example.com`을 NAS와 같은 주소로 한 번만 추가하세요. 자세한 내용은 [앱 센터 문서](docs/wiki/App-Center.md#앱을-어디서나-열기)에 있습니다.

이미 설치했다면 [설정 문서](docs/wiki/Configuration.md#접속-주소와-https)를 보세요.

## 개발

```sh
# 백엔드 테스트 (Rust 1.99.1)
cargo test --manifest-path rust/Cargo.toml --locked -- --test-threads=1

# 앱 센터 테스트
python3 -m pip install aiohttp==3.14.3
cd scripts
python3 r223_addon_test.py --output /tmp/addon-checks.json
python3 r217_app_security_test.py --binary ../rust/target/debug/shnas --output /tmp/app-security.json
```

웹 UI는 `web/` 파일을 고친 뒤 새로고침하면 됩니다. CI가 실행하는 전체 검사는 [.github/workflows](.github/workflows)에 있습니다.

## 확장하기

- **로컬 애드온**: Docker 이미지 하나로 동작하는 앱은 매니페스트 파일 하나로 앱 센터에 추가할 수 있습니다. 애드온은 등록한 NAS에만 설치됩니다. [docs/addons.md](docs/addons.md)
- **공식 업데이트**: 공식 릴리스는 shnas.cloud 중앙 서버에서 서명되어 배포됩니다. 사용 방법은 [업데이트 가이드](docs/wiki/Updates.md)를 보세요.
- **공식 앱 카탈로그**: `deploy/app-center/catalog.json`은 비어 있는 상태로 배포됩니다. 모든 사용자에게 제공할 앱은 여기에 PR로 추가합니다.
- **핵심 기능**: `rust/src`의 해당 모듈을 수정합니다. 시작 전에 [CONTRIBUTING.md](CONTRIBUTING.md)를 읽어 주세요.

## 업데이트

설치한 폴더에서 실행합니다. `--check`를 붙이면 새로 바뀐 내용만 보여 줍니다.

```sh
sudo python3 scripts/update.py
```

새 버전을 만드는 동안 NAS는 계속 켜져 있고, 교체할 때만 잠깐 멈춥니다. 교체 직전에 데이터베이스를 복사하고, 새 버전이 제대로 켜지지 않으면 이전 버전과 이전 데이터베이스로 자동으로 되돌립니다. 저장한 파일은 건드리지 않습니다. 호스트 서비스를 설치하면 관리 화면의 **shNAS 업데이트**에서 버튼으로도 할 수 있습니다. 자세한 내용은 [업데이트 가이드](docs/wiki/Updates.md)를 보세요.

미리 만든 이미지로 설치한 NAS의 공식 업데이트는 `https://shnas.cloud/updates/stable.json`에서 배포합니다. 릴리스는 Ed25519로 서명되고 NAS는 [deploy/releases/official-ed25519.pem](deploy/releases/official-ed25519.pem)의 공개키로 검증합니다.

```sh
python3 scripts/official_update.py check
```

## 라이선스

[MIT](LICENSE)

사진 지도의 해안선과 국경은 퍼블릭 도메인인 [Natural Earth](https://www.naturalearthdata.com)의 자료입니다. 사진의 장소에 쓰는 도시 목록은 [GeoNames](https://www.geonames.org)의 자료이며 [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)을 따릅니다.
