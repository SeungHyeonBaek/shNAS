# 개발과 테스트

기여 절차는 [CONTRIBUTING.md](../../CONTRIBUTING.md)에 있습니다. 라이선스는 MIT입니다.

## 빌드

```sh
cargo build --manifest-path rust/Cargo.toml --locked
docker build -t shnas-rust:local .
```

Rust 1.88을 기준으로 합니다.

## 테스트

```sh
cargo test --manifest-path rust/Cargo.toml --locked -- --test-threads=1
python3 scripts/r205_foundation_http.py --binary rust/target/debug/shnas --web web
```

`scripts/`에는 릴리스별 회귀 검사가 있습니다. `*_http.py`는 실제 바이너리를 띄워 HTTP로 검사하고, `*_test.js`는 웹 스크립트 단위 검사, `*_browser.py`는 브라우저 화면 검사입니다. 성능 비교는 `http_benchmark.py`, `r204_benchmark.py`, `r204_peer_benchmark.py`, `performance_gate.py`를 씁니다.

## CI

`.github/workflows/`에 세 가지가 있습니다.

| 워크플로 | 내용 |
| --- | --- |
| `core.yml` | Rust 테스트와 빌드, HTTP 회귀, 웹 단위 검사, Python 스크립트 컴파일 |
| `sync-client.yml` | 동기화 클라이언트 빌드와 테스트 |
| `ui-behavior.yml` | 웹 UI 동작 검사 |

## 문서

이 위키는 `docs/wiki/`에 있습니다. 기능을 바꾸면 해당 페이지도 같이 고칩니다. 지난 릴리스 기록은 `docs/history/`에 있습니다.
