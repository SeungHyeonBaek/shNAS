# 개발과 시험

빌드하고 시험하는 방법, CI가 막는 것, 자주 하는 변경의 순서를 설명합니다. 기여 절차는 [CONTRIBUTING.md](../../CONTRIBUTING.md)에 있고 라이선스는 MIT입니다.

## 관련 코드

| 파일 | 내용 |
| --- | --- |
| `rust/Cargo.toml`, `rust/rustfmt.toml` | 의존성, 빌드 프로필, 코드 모양 |
| `rust/.cargo/config.toml`, `rust/.cargo/audit.toml` | ARM 빌드 설정, 취약점 검사의 예외 |
| `.github/workflows/core.yml` | 주된 CI |
| `scripts/architecture_lint.py` | 구조 규칙 검사 |
| `scripts/asset_version_guard.js` | 웹 파일의 버전 표시 |
| `scripts/web_texts_test.js` | 화면의 글 검사 |

## 빌드

```sh
cargo build --manifest-path rust/Cargo.toml --locked
docker build -t shnas-rust:local .
```

Rust 1.99.1을 씁니다. `Dockerfile`과 CI가 이 버전을 고정합니다. 결과는 실행 파일 하나이고 역할은 명령 이름으로 고릅니다. 웹 화면은 빌드 단계가 없습니다.

| 프로필 | 쓰임 |
| --- | --- |
| `dev` | 개발용. 최적화 1단계 |
| `release-optimized` | 이미지용. thin LTO와 코드 생성 단위 1개. `Dockerfile`의 기본값입니다 |

ARM 서버에서 성능을 잴 때는 `cd rust`를 한 뒤 빌드하세요. AES 가속 설정이 `rust/.cargo/config.toml`에 있고, cargo는 현재 폴더를 기준으로 이 파일을 찾습니다. Docker 이미지에는 항상 적용됩니다. `RUSTFLAGS` 환경 변수를 쓰면 이 설정이 무시됩니다.

모든 컨테이너를 직접 빌드해 설치하려면 [설치](Install.md)를 따르세요. `compose.build.yaml`이 이미지 이름을 `:local`로 바꿉니다.

## 시험

```sh
cargo test --manifest-path rust/Cargo.toml --locked -- --test-threads=1
python3 scripts/r205_foundation_http.py --binary rust/target/debug/shnas --web web
```

| 종류 | 이름 | 하는 일 |
| --- | --- | --- |
| Rust 시험 | `rust/src/` 안 | 임시 폴더와 임시 데이터베이스로 함수를 시험합니다 |
| HTTP 시험 | `scripts/*_http.py` | 실제 실행 파일을 임시 폴더에서 띄우고 요청을 보냅니다 |
| 웹 단위 시험 | `scripts/*_test.js` | Node로 웹 스크립트를 시험합니다 |
| 브라우저 시험 | `scripts/*_browser.py`, `scripts/other_browsers.py` | Playwright로 실제 서버의 화면을 누릅니다. Chrome, WebKit, Firefox |
| 끝에서 끝까지 | `scripts/install_e2e.py`, `scripts/update_test.py`, `scripts/storage_pool_e2e.py` | 설치, 업데이트, RAID를 실제 도구로 해 봅니다 |

시험은 이미 실행 중인 서버나 실제 데이터를 건드리지 않게 만들어져 있습니다. 새 시험도 임시 폴더만 쓰세요.

### 퍼징

믿을 수 없는 입력을 읽는 해석기는 무작위 입력으로 시험합니다.

```sh
cargo test --manifest-path rust/Cargo.toml fuzz_tests
SHNAS_FUZZ_ITERS=1000000 cargo test --release --manifest-path rust/Cargo.toml fuzz_tests
```

대상은 업로드의 범위 헤더(`rust/src/uploads_fuzz_tests.rs`)와 WebDAV의 경로, 헤더, XML(`rust/src/webdav_fuzz_tests.rs`)입니다. 시드가 고정되어 있어 실패하면 같은 입력이 다시 나옵니다.

### 성능 측정

`scripts/http_benchmark.py`, `scripts/r204_benchmark.py`, `scripts/r210_catalog_benchmark.py`를 씁니다. 뒤의 두 개는 새로 만든 임시 서버와 폴더만 측정합니다.

## CI

| 워크플로 | 때 | 내용 |
| --- | --- | --- |
| `.github/workflows/core.yml` | 서버, 웹, 스크립트, Compose 변경 | 아래 표 |
| `.github/workflows/ui-behavior.yml` | 웹 변경 | 스타일 규칙, 화면 계약, 목록 넘기기 |
| `.github/workflows/install.yml` | 설치 관련 파일이 바뀐 PR | 깨끗한 기기에 README대로 설치하고 업데이트와 자동 되돌리기까지 확인합니다 |
| `.github/workflows/android.yml` | `android/` 변경 | 두 언어의 글, Java 컴파일, 단위 시험, 화면 그림 |
| `.github/workflows/sync-client.yml` | `sync-v*` 태그, 직접 실행 | 리눅스, 윈도우, 맥 설치 파일 |
| `.github/workflows/wiki.yml` | 모든 PR | 위키의 링크와 코드 경로, 그림 |
| `.github/workflows/workflow-lint.yml` | 워크플로 변경 | 워크플로 문법 |

`core.yml`의 작업은 세 개입니다.

| 작업 | 내용 |
| --- | --- |
| `core` | 코드 모양, 구조 규칙, Rust 시험, 파일 주인을 되돌리는 시험, 설치 시험, 웹 파일 버전, HTTP 시험, 실제 SFTP·WebDAV·S3 백업, 실제 mdadm RAID, 브라우저 시험(Chrome, WebKit, Firefox), HTTPS 게이트웨이, 업데이트, 동기화, 앱 센터 |
| `network-drive` | SMB 이미지를 빌드하고 실제 클라이언트로 연결합니다 |
| `dependency-audit` | 알려진 취약점 |

CI는 `RUSTFLAGS: -D warnings`로 빌드합니다. 쓰지 않는 코드도 실패입니다.

### 구조 규칙 검사

```sh
python3 scripts/architecture_lint.py
```

사람이 검토하면서 놓치기 쉬운 규칙을 코드에서 직접 셉니다. 주된 것은 아래와 같습니다.

- 데이터베이스를 직접 여는 곳의 수가 정해진 상한을 넘지 않습니다. 상한을 올리는 것은 검토할 일입니다.
- 요청을 처리하는 파일이 폴더 전체를 훑지 않습니다.
- 자주 부르는 HTTP 클라이언트는 `rust/src/http_clients.rs`의 것을 다시 씁니다.
- Compose의 Rust 서비스가 모두 같은 이미지 태그를 씁니다.
- Docker 소켓은 `docker-helper`에만 있습니다.
- `com.shnas.writer` 레이블과 유지보수가 멈추는 서비스 목록이 같습니다.
- `web/index.html`과 `web/sw.js`의 버전 표시가 같습니다.

시험 코드는 세지 않습니다. 이 구분은 `scripts/rust_source.py`가 합니다.

### 버전 번호

버전은 `rust/Cargo.toml` 한 곳에만 적습니다. `scripts/version_check.py`가 `rust/Cargo.lock`과 변경 기록의 첫 제목이 같은지, 코드에 손으로 적은 버전이 없는지 확인합니다.

### 의존성 취약점 검사

`dependency-audit`은 `cargo-audit`으로 `rust/Cargo.lock`을 RustSec 공지와 비교합니다. 취약점이나 경고가 하나라도 있으면 실패합니다. `clients/sync-cli/Cargo.lock`도 검사하지만 경고는 실패로 보지 않습니다.

예외는 `rust/.cargo/audit.toml`에만 둡니다. 항목마다 이유와 다시 볼 조건을 적습니다. 지금은 하나입니다.

| 공지 | 이유 | 다시 볼 때 |
| --- | --- | --- |
| `RUSTSEC-2026-0543` | `chrono`가 더 관리되지 않습니다. 취약점은 아니고 고친 버전도 없습니다. 날짜를 쓰는 약 22곳에서 씁니다 | `jiff`나 `time`으로 바꾸거나, 관리되는 버전 또는 보안 공지가 나올 때 |

로컬에서는 `cd rust && cargo audit --deny warnings`로 확인합니다.

## 기능을 더하는 순서

### API 경로

1. 기능의 모듈에 동기 함수로 처리 내용을 씁니다. 인자는 `Config`, `SessionUser`, 확인한 값입니다.
2. `rust/src/server.rs`에 핸들러를 만들고 라우터에 등록합니다. 설정과 관리자 기능은 `rust/src/control.rs`의 `match`에 더합니다.
3. 핸들러는 먼저 `auth::authenticate`를 부릅니다. 바꾸는 요청이면 CSRF 확인을 켭니다. 관리자 기능이면 역할도 확인합니다.
4. 사용자가 준 경로는 `rust/src/paths.rs`를 거칩니다. 범위의 권한은 읽기에 `auth::scope_root`, 쓰기에 `auth::scope_write_root`를 씁니다.
5. 파일이나 데이터베이스를 쓰는 부분은 `spawn_blocking` 안에서 돌립니다.
6. 응답은 `auth::v2_ok`, 오류는 `api_error`로 보냅니다. 새 오류 코드에 400이 아닌 상태가 필요하면 `api_error`에 더합니다.
7. 바꾸는 일은 감사 기록을 남깁니다. 새 행동 이름은 화면의 글도 필요합니다. `scripts/audit_label_test.js`가 확인합니다.
8. 게스트가 불러야 하면 `rust/src/auth.rs`의 `guest_may_call`에 더합니다. 기본은 거절입니다.
9. 시험을 쓰고 [API](API.md)를 고칩니다.

### 스키마

1. `rust/src/db.rs`의 `SCHEMA_VERSION`을 1 올립니다.
2. `migrate_N_to_M` 함수를 씁니다. 트랜잭션 하나에서 바꾸고 `schema_migrations`에 새 버전을 적습니다.
3. 버전을 고르는 `match`에 한 줄을 더합니다.
4. SQL이 길면 `rust/src/schema85_ransomware.sql`처럼 파일로 나누고 `include_str!`로 읽습니다.
5. 이전 버전의 데이터가 그대로 남는지 시험합니다.

`rust/src/schema46.sql`은 고치지 않습니다. 새로 설치한 서버도 46에서 시작해 모든 단계를 거칩니다. 색인만 더할 때는 `ensure_performance_indexes`에 넣고 버전을 올리지 않습니다. 원리는 [데이터 구조](Data-Model.md)에 있습니다.

### 화면의 글

1. `web/strings-ko-r276.js`와 `web/strings-en-r276.js`의 같은 자리에 같은 이름으로 한 줄씩 더합니다. 이름은 `영역.이름` 모양입니다.
2. 스크립트에서는 `t('영역.이름')`, HTML에서는 `data-i18n="영역.이름"`으로 씁니다.
3. 열 때만 불러오는 페이지의 글은 그 페이지의 스크립트에 둡니다. `web/pim-r266.js`가 예입니다.
4. `node scripts/web_texts_test.js`를 돌립니다. 한 언어에만 있거나, 없는 글을 부르거나, 쓰지 않는 글이 있으면 실패합니다.

### 화면

1. 처음 화면에 필요 없는 페이지는 새 스크립트로 만들고 `window`에 객체 하나만 내놓습니다.
2. `web/app-ui-r217.js`의 `loadUIFeature`에 파일 이름과 준비되었는지 보는 조건을 더합니다. 이 함수는 한 번만 불러오고, 20초 안에 준비되지 않으면 실패로 알립니다.
3. 주소로 바로 여는 페이지이면 같은 파일의 `ROUTE_PAGES`에 이름을 더합니다.
4. 메뉴와 빈 자리는 `web/index.html`에 둡니다.
5. 모양은 `web/shnas.css`의 토큰으로만 만듭니다. `scripts/style_system_check.py`가 다른 스타일 파일과 새 색을 막습니다.
6. 불러오는 사이에 사용자가 다른 페이지로 가거나 로그아웃했는지 확인합니다. `dispatchUI`가 하는 방식을 따르세요.

화면의 구조와 디자인 규칙은 [웹 화면](Web-UI.md)에 있습니다.

### 웹 파일의 버전 표시

웹 파일은 주소의 `?v=` 값으로 캐시를 구분합니다. 이 값이 있으면 브라우저가 1년 동안 보관하므로, 내용을 바꾸고 값을 그대로 두면 사용자는 옛 파일을 봅니다.

```sh
node scripts/asset_version_guard.js --base origin/master --bump YYYYMMDD-rNNN-주제
```

이 명령은 바뀐 파일을 부르는 모든 곳의 값과 `web/sw.js`의 캐시 이름, `web/index.html`의 릴리스 표시를 함께 올립니다. CI는 올리지 않은 변경, 한 파일에 붙은 서로 다른 값, 없는 파일을 막습니다.

### 백그라운드 작업

1. 작업 종류의 이름을 정하고 `jobs::enqueue`나 `jobs::enqueue_in`으로 넣습니다.
2. `rust/src/scheduler.rs`와 `rust/src/resource_limits.rs`의 목록에 종류를 더합니다. 없는 종류는 `resource-budget-invalid-work`로 거절합니다.
3. `rust/src/workers.rs`의 알맞은 작업자에서 `claim`으로 가져갑니다.
4. 오래 걸리면 중간에 `heartbeat`로 임대를 늘립니다. 거짓이 돌아오면 결과를 저장하지 말고 멈춥니다.
5. 같은 작업이 두 번 돌아도 결과가 같게 만듭니다.

규칙은 [백그라운드 작업](Background-Jobs.md)에 있습니다.

## 문서

이 위키의 원본은 `docs/wiki/`입니다. 기능을 바꾸면 해당 페이지도 같은 PR에서 고칩니다.

```sh
python3 scripts/wiki_site.py check
```

이 명령은 페이지 사이의 링크, 백틱으로 적은 코드 경로, 목차를 확인합니다. CI도 PR마다 같은 검사를 합니다.

위키 웹사이트는 같은 스크립트로 만듭니다. 결과는 스크립트와 그림이 모두 들어 있는 정적 파일이라 어느 웹 서버에나 둘 수 있습니다.

```sh
pip install markdown==3.10 playwright==1.65.3 && playwright install chromium
python3 scripts/wiki_site.py build /tmp/wiki
python3 -m http.server --directory /tmp/wiki
```

그림이 필요 없으면 `--no-diagrams`를 붙이고 `playwright`를 빼도 됩니다. 모양은 `docs/site/`에 있습니다. 새 페이지는 `docs/wiki/Home.md`의 표에 있어야 합니다.

## 알려진 한계

- Rust 시험은 `--test-threads=1`로 돌립니다. CI도 같습니다.
- `scripts/storage_pool_e2e.py`처럼 root와 실제 커널 기능이 필요한 시험은 일반 개발 환경에서 돌지 않습니다.
- 동기화 프로그램의 설치 파일은 PR마다 만들지 않습니다.
