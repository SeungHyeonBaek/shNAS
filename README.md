# shNAS

shNAS는 개인·소규모 팀용 자체 호스팅 NAS입니다. Rust 백엔드 하나가 파일, 공유, 보안폴더, 캘린더·주소록, 백업, 스냅샷을 처리하고, 웹과 Android 앱이 같은 API를 사용합니다.

## 구성

| 경로 | 내용 |
| --- | --- |
| `rust/` | 핵심 서버(axum). 인증, 파일·보안폴더, 공유, WebDAV, CalDAV/CardDAV, 백업, 스토리지 풀 |
| `web/` | 웹 UI. 빌드 단계 없이 정적 파일로 제공됩니다. |
| `scripts/official_update.py` | shnas.cloud에서 서명된 공식 업데이트를 확인·다운로드·적용 |
| `android/` | Android 클라이언트 |
| `clients/` | 동기화 CLI와 데스크톱 동기화 앱 |
| `deploy/` | systemd 유닛, nginx 설정, 릴리스 공개키 |
| `docs/` | 공개 사용·운영 가이드. [docs/wiki/Home.md](docs/wiki/Home.md) |

## 직접 실행

Docker와 Docker Compose가 필요합니다.

```sh
cp .env.example .env
# .env의 replace-with-... 값을 모두 무작위 값으로 바꿉니다. 예: openssl rand -base64 32
docker build -t shnas-rust:local .
# compose.yaml의 서비스 이미지를 직접 빌드한 태그로 바꾼 뒤 실행합니다.
docker compose up -d web
```

웹 UI는 `http://127.0.0.1:8080`에서 열립니다. 외부에 공개할 때는 TLS 리버스 프록시 뒤에 두세요.

## 개발

```sh
# 백엔드 테스트 (Rust 1.88)
cargo test --manifest-path rust/Cargo.toml --locked -- --test-threads=1

# 웹 UI 검사 (디자인 시스템과 동작 계약)
python3 scripts/style_system_check.py
node scripts/r214_ui_contract_test.js
```

웹 UI는 `web/` 파일을 고친 뒤 새로고침하면 됩니다. CI가 실행하는 전체 검사는 [.github/workflows](.github/workflows)에 있습니다.

## 확장하기

- **공식 업데이트**: 공식 릴리스는 shnas.cloud 중앙 서버에서 서명되어 배포됩니다. 사용 방법은 [업데이트 가이드](docs/wiki/Updates.md)를 보세요.
- **연동**: 백신(ClamAV), 문서 편집(OnlyOffice), 미리보기 렌더러, Google Calendar는 관리 > 앱·연동에서 켭니다. 서버 쪽은 `rust/src/apps.rs`의 기능 레지스트리입니다.
- **핵심 기능**: `rust/src`의 해당 모듈을 수정합니다. 시작 전에 [CONTRIBUTING.md](CONTRIBUTING.md)를 읽어 주세요.

## 업데이트

공식 업데이트는 `https://shnas.cloud/updates/stable.json`에서 배포합니다. 릴리스는 Ed25519로 서명되고 NAS는 [deploy/releases/official-ed25519.pem](deploy/releases/official-ed25519.pem)의 공개키로 검증합니다.

```sh
python3 scripts/official_update.py check
```

## 라이선스

[MIT](LICENSE)
