# 개발과 테스트

기여 절차는 [CONTRIBUTING.md](../../CONTRIBUTING.md)에 있습니다. 라이선스는 MIT입니다.

## 빌드

```sh
cargo build --manifest-path rust/Cargo.toml --locked
docker build -t shnas-rust:local .
```

Rust 1.99.1을 기준으로 합니다.

ARM 서버에서 성능을 잴 때는 `cd rust`를 한 뒤 빌드하세요. AES 가속 설정이 `rust/.cargo/config.toml`에 있고, cargo는 현재 폴더를 기준으로 이 파일을 찾습니다. Docker 이미지에는 항상 적용됩니다. `RUSTFLAGS` 환경 변수를 쓰면 이 설정이 무시됩니다.

## 테스트

```sh
cargo test --manifest-path rust/Cargo.toml --locked -- --test-threads=1
python3 scripts/r205_foundation_http.py --binary rust/target/debug/shnas --web web
```

`scripts/`에는 릴리스별 회귀 검사가 있습니다. `*_http.py`는 실제 바이너리를 띄워 HTTP로 검사하고, `*_test.js`는 웹 스크립트 단위 검사, `*_browser.py`는 브라우저 화면 검사입니다. 파서 퍼징은 `cargo test fuzz_tests`로 돌고, 긴 실행은 `SHNAS_FUZZ_ITERS=1000000 cargo test --release fuzz_tests`입니다. 실패하면 시드가 고정되어 있어 같은 입력이 다시 나옵니다. 성능 비교는 `http_benchmark.py`, `r204_benchmark.py`, `r204_peer_benchmark.py`, `performance_gate.py`를 씁니다.

## CI

`.github/workflows/`에 있습니다.

| 워크플로 | 내용 |
| --- | --- |
| `core.yml` | Rust 테스트와 빌드, HTTP 회귀, 웹 단위 검사, Python 스크립트 컴파일, 의존성 취약점 검사(`dependency-audit` 작업) |
| `android.yml` | 안드로이드 앱 빌드, 모든 문구가 영어와 한국어로 있는지 확인 |
| `sync-client.yml` | 동기화 클라이언트 빌드와 테스트 |
| `ui-behavior.yml` | 웹 UI 동작 검사 |
| `install.yml` | 깨끗한 GitHub 환경에 README대로 설치하고, 업데이트 버튼과 자동 되돌리기까지 실제 이미지로 확인. 설치 관련 파일이 바뀐 PR에서만 실행 |
| `workflow-lint.yml` | 워크플로 문법 검사 |

### 의존성 취약점 검사

`dependency-audit` 작업은 `cargo-audit`으로 `rust/Cargo.lock`을 RustSec 공지와 대조하고, 알려진 취약점이나 경고가 하나라도 있으면 실패합니다. 예외는 `rust/.cargo/audit.toml`에만 두고, 항목마다 왜 shNAS에 해당하지 않는지와 언제 다시 볼지를 적습니다. 현재 예외는 두 개입니다.

- `RUSTSEC-2023-0071`(rsa 0.9, Marvin): 개인 키 복호화 시간 차이 공격입니다. shNAS는 OIDC 토큰 서명을 공개 키로 검증만 하고 RSA 개인 키가 없습니다. rsa 0.10 정식판이 나오면 다시 봅니다.
- `RUSTSEC-2026-0387`(crypto-bigint 0.5): Web Push(`webpush.rs`)는 p256 0.14로 옮겼습니다. 남은 경로는 jsonwebtoken 11의 p256/p384 0.13이며 OIDC ES256/ES384 서명을 공개키로 검증할 때만 쓰여 비밀값이 관여하지 않습니다. jsonwebtoken이 p256 0.14로 올라가면 지웁니다.

로컬에서는 `cd rust && cargo audit --deny warnings`로 같은 검사를 돌립니다.

## 문서

이 위키는 `docs/wiki/`에 있습니다. 기능을 바꾸면 해당 페이지도 같이 고칩니다.
