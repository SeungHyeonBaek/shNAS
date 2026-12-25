# 보안 설계

shNAS가 무엇을 믿고 무엇을 믿지 않는지, 비밀 값을 어디에 두는지, 한 부분이 뚫렸을 때 어디서 멈추는지 설명합니다. 로그인 자체는 [로그인과 권한](Auth-Security.md)에, 서버도 읽지 못하는 폴더는 [보안 폴더](Vault.md)에 있습니다.

## 관련 코드

| 파일 | 하는 일 |
| --- | --- |
| `rust/src/security.rs` | 비밀번호 해시, 무작위 토큰, HMAC, AES-256-GCM |
| `rust/src/auth.rs` | 세션, CSRF, 공통 응답 헤더 |
| `rust/src/public_files.rs`, `rust/src/antivirus.rs` | 밖으로 나가는 파일의 검사와 전달 |
| `rust/src/audit_chain.rs` | 감사 기록 봉인과 확인 |
| `rust/src/ransomware.rs` | 짧은 시간에 파일이 많이 바뀌는 일 감지 |
| `rust/src/renderer_sandbox.rs`, `rust/src/render_process.rs` | 문서와 미디어 변환기 격리 |
| `rust/src/docker_helper.rs` | Docker 소켓을 가진 작은 프로세스 |
| `compose.yaml` | 컨테이너마다 다른 권한 |

## 막는 것과 막지 못하는 것

| 상황 | 결과 |
| --- | --- |
| 비밀번호를 여러 번 추측 | IP와 계정별 횟수 제한. 제한은 재시작해도 남음 |
| 다른 웹 사이트가 대신 요청을 보냄 | `SameSite=Strict` 쿠키와 CSRF 토큰으로 거부 |
| 데이터베이스만 유출 | 비밀번호, 복구 코드, 토큰은 검증값만 있음. TOTP 비밀은 암호문 |
| 악성 문서가 변환기의 결함을 이용 | 파일 접근, 네트워크, 메모리, 시간이 제한된 프로세스 안에 갇힘 |
| 검사하지 않은 파일을 공유 링크로 받음 | 내보내지 않음 |
| 누군가 감사 기록의 중간을 고치거나 지움 | 확인할 때 어긋난 위치가 드러남 |
| 한 계정이 파일을 대량으로 암호화 | 바뀐 뒤 감지하고 스냅샷과 알림을 남김 |
| 서버의 root 권한을 빼앗김 | **막지 못함.** 키, 파일, 실행 중인 프로그램을 모두 바꿀 수 있음 |
| 관리자 계정을 빼앗김 | 관리자가 할 수 있는 일은 모두 가능. 일부 작업은 재인증을 한 번 더 요구 |
| 로그인한 기기가 악성 프로그램에 감염 | **막지 못함.** 화면에 보이는 것은 읽힐 수 있음 |

보안 폴더의 내용은 서버의 root도 저장된 데이터만으로는 읽지 못합니다. 다만 화면 코드는 서버가 보내므로, 서버를 완전히 장악한 사람이 화면 코드를 바꾸는 경우까지는 막지 못합니다.

## 믿는 범위

```mermaid
flowchart LR
  B[브라우저와 앱] -->|HTTPS| P[앞단 프록시]
  P --> W[web]
  P --> D[webdav]
  W --> DB[(데이터 폴더와 DB)]
  D --> DB
  W -->|파일 바이트만| R[docrender]
  W -->|파일 바이트만| C[clamav]
  M[maintenance-controller] --> DB
  M -->|정해진 명령| H[docker-helper]
  H --> S[Docker 소켓]
  W -->|비공개 소켓| A[앱 센터 서비스]
  A --> S
```

- 브라우저가 보낸 값은 모두 믿지 않습니다. 경로는 `rust/src/paths.rs`에서 정리하고 심볼릭 링크를 따라가지 않습니다. 주소의 `%XX`는 HTTP 입구에서 한 번만 풉니다. 안쪽에서 다시 풀면 `a%20b.txt`를 지울 때 `a b.txt`가 지워집니다.
- 변환기와 백신은 파일 내용을 받지만 데이터 폴더와 키를 받지 않습니다.
- 앞단 프록시가 알려 주는 방문자 주소는 `NAS_TRUSTED_PROXIES`에 적힌 주소에서 온 연결일 때만 씁니다.
- Docker 소켓을 가진 쪽은 서버 전체를 다룰 수 있습니다. 그래서 `docker-helper`와 서버에서 직접 실행되는 [앱 센터](App-Center.md) 서비스만 가집니다.

> **주의:** 직접 운영하는 프록시를 앞에 두면 `X-Forwarded-For`에 실제 접속 주소를 적어야 합니다. 방문자가 앞에 적어 넣은 주소는 무시합니다. 규칙은 [설정](Configuration.md#내-리버스-프록시)에 있습니다.

## 키와 비밀 값

`scripts/setup.py`가 설치할 때 무작위 값을 만들어 `.env`에 적습니다. 이 파일의 권한은 0600입니다. 값마다 필요한 컨테이너에만 전달합니다.

| 값 | 보호하는 것 | 잃으면 |
| --- | --- | --- |
| `NAS_SECRET` | 토큰 검증값, 서명된 짧은 주소, 감사 기록 봉인, 네트워크 드라이브 비밀번호, Google 캘린더 토큰, 브라우저 알림의 키 | 이 값으로 만든 토큰과 암호문을 더 쓸 수 없음. 앱을 다시 연결하고 비밀번호를 다시 만들어야 함 |
| `NAS_TOTP_KEYRING` | 사용자의 2단계 인증 비밀 | `two-factor-unavailable`. 관리자가 2단계 인증을 초기화해야 함 |
| `NAS_BACKUP_KEK`, `NAS_BACKUP_KEYRING` | [백업](Backup.md) 데이터 | 백업을 읽을 수 없음 |
| `NAS_BOOTSTRAP_TOKEN` | 이름이 `admin`인 첫 관리자의 로그인 | `.env`에서 다시 정하면 됨 |
| `NAS_DOCRENDER_SECRET` | web과 docrender 사이의 요청 | 양쪽을 새 값으로 맞추면 됨 |
| `NAS_OFFICE_JWT_SECRET` | web과 문서 편집기 사이의 요청 | 양쪽을 새 값으로 맞추면 됨 |
| `NAS_VAPID_PRIVATE_KEY` | 직접 넣었을 때만 있음. 브라우저 알림을 보내는 서버의 신원 | 브라우저마다 알림을 다시 켜야 함 |
| OIDC, LDAP, 메일, Google 캘린더 비밀 | 외부 서비스 연결 | 그 서비스에서 다시 발급 |
| RAID 풀 키 파일 | 암호화한 [저장소](Storage.md) | 디스크를 열 수 없음 |
| 보안 폴더 암호 | 보안 폴더 내용. **서버에 없음** | 되살릴 방법이 없음 |

서버는 `NAS_SECRET`이 비어 있거나 예제 값이면 시작하지 않습니다(`missing-nas-secret`, `insecure-nas-secret`). 하나의 비밀을 여러 곳에 쓰지만, 용도마다 다른 문자열을 넣어 HMAC을 계산합니다. 그래서 한 용도의 토큰을 다른 용도로 쓸 수 없습니다. 예를 들어 감사 기록은 `shnas/audit-chain/v1`, 재인증은 `shnas/step-up/v1`을 씁니다.

백업 키는 `maintenance-controller`에만 있습니다. 새 서버에 되살릴 때 필요한 값은 복구 파일에 모아 둡니다. 만드는 방법은 [복구](Recovery.md)에 있습니다.

> **주의:** `NAS_SECRET`과 백업 키는 복구 파일로 서버 밖에 보관하세요. 서버가 고장 나면 데이터베이스만으로는 다시 만들 수 없습니다.

설정값을 로그로 찍어도 비밀은 보이지 않습니다. OIDC와 LDAP 비밀은 `Debug` 출력에서 `[redacted]`로 바뀝니다.

## 컨테이너 격리

shNAS 프로그램이 들어 있는 컨테이너는 모두 읽기 전용 루트로 실행합니다. 리눅스 권한을 전부 뺀 뒤 꼭 필요한 것만 돌려주고, 새 권한을 얻는 것도 막습니다(`no-new-privileges`).

| 컨테이너 | 실행 조건 | 데이터 접근 |
| --- | --- | --- |
| `web`, `webdav` | 내부 주소에서만 듣고 앞단 프록시가 연결 | 읽기와 쓰기 |
| `worker`, `archive-dedup-worker`, `catalog-worker`, `media-worker` | 사용자 1000 | 맡은 일에 필요한 폴더 |
| `docrender` | 메모리 2GiB, CPU 2개, 프로세스 256개 | 없음 |
| `maintenance-controller` | root. 파일 소유권을 다루는 권한 3개만 | 전체와 백업 키 |
| `docker-helper` | root. 네트워크 없음, 메모리 64MiB | 없음. Docker 소켓만 |
| `samba` | 호스트 네트워크. 권한 5개 | 공유, 개인, 팀 폴더. DB와 키는 없음 |
| `nfs` | 호스트 네트워크. 사용자 1000, 권한 없음 | 공유, 팀 폴더. DB와 키는 없음. [NFS](NFS.md) |
| `sftp` | 호스트 네트워크. 권한 4개. 파일은 사용자 1000의 가둔 작업자만 엶 | 공유, 개인, 팀 폴더. DB와 키는 없음. [SFTP](SFTP.md) |
| `dlna` | 호스트 네트워크. 사용자 1000, 권한 없음 | 공유, 팀 폴더를 읽기 전용으로. DB와 키는 없음. [TV로 보기](DLNA.md) |
| `clamav` | 전용 사용자. 권한 없음, 메모리 2GiB, CPU 1.5개 | 없음 |
| `office`, `pdf-engine` | 외부 이미지 기반 | 없음 |

`office`, `pdf-engine`, `clamav`에는 읽기 전용 루트를 적용하지 않습니다. 세 컨테이너에는 데이터 폴더를 연결하지 않으며, `pdf-engine`은 문서 변환용 네트워크에만 붙습니다. 각 컨테이너의 역할은 [전체 구조](Architecture.md)에 있습니다.

### Docker 소켓을 따로 둔 이유

백업과 복원을 하려면 파일을 쓰는 컨테이너를 잠시 멈춰야 합니다. 그러려면 Docker 소켓이 필요한데, 이 소켓을 가진 프로그램은 서버 전체를 다룰 수 있습니다. 한편 `maintenance-controller`는 모든 파일을 읽고, 백업 키를 갖고, 인터넷과 통신합니다. `rust/src/docker_helper.rs`의 주석은 이 둘을 한곳에 두지 않으려고 나눴다고 설명합니다.

`docker-helper`는 `/run/shnas-docker/helper.sock`(권한 0600)에서 다음 명령만 받습니다.

| 명령 | 할 수 있는 일 |
| --- | --- |
| `writers` | 파일을 쓰는 컨테이너 8개의 상태 보기 |
| `start`, `stop` | 그 7개만 켜고 끄기 |
| `memory`, `set-memory` | PDF와 문서 편집기의 메모리 한도를 정해진 범위에서 바꾸기 |

컨테이너는 이름이 아니라 `com.shnas.writer=true` 라벨과 Compose 프로젝트로 찾습니다. 7개보다 모자라거나 남으면 아무것도 하지 않고 `maintenance-writer-inventory:`로 시작하는 오류를 냅니다. 메시지는 64KiB, 동시 연결은 8개, 읽기와 쓰기는 5초까지입니다.

## 변환기 샌드박스

썸네일과 미리보기는 ImageMagick, LibreOffice 같은 큰 프로그램이 만듭니다. 이런 프로그램은 복잡한 파일 형식을 해석하므로 결함이 있을 수 있다고 봅니다. 컨테이너 격리 안에서 한 겹을 더 두릅니다.

| 층 | 막는 것 |
| --- | --- |
| Landlock | 정해진 실행 파일과 글꼴 읽기, 입력 폴더 읽기, 작업 폴더 읽기와 쓰기만 허용 |
| seccomp | 네트워크 연결, 다른 프로세스 조작, 마운트, 네임스페이스, io_uring, 권한과 속성 변경, 파일을 바꾸는 `ioctl` |
| 프로세스 제한 | 메모리, 파일 크기, 프로세스 수, CPU 시간 |
| 환경 변수 | 전부 지우고 필요한 것만 전달. shNAS 비밀 값과 프록시 설정이 전해지지 않음 |

Landlock ABI 6 이상을 쓸 수 없는 커널에서는 격리 없이 실행하지 않고 `render-sandbox-unavailable`로 거부합니다. x86_64와 aarch64만 지원합니다.

기본 한도는 `rust/src/render_process.rs`에 있습니다.

| 설정 | 기본값 | 범위 |
| --- | --- | --- |
| `NAS_RENDER_MEMORY_MB` | 2048 | 128–8192 |
| `NAS_RENDER_FILE_MAX_BYTES` | 1GiB | 1MiB–2GiB |
| `NAS_RENDER_PROCESSES` | 256 | 16–1024 |
| `NAS_RENDER_THREADS` | 2 | 1–8 |

프로세스 수는 변환기 하나가 만든 것만 셉니다. 넘으면 그 변환을 `render-too-many-processes`로 끝냅니다. 리눅스의 `RLIMIT_NPROC`는 다른 컨테이너와 데스크톱까지 같은 사용자의 것을 모두 세므로 쓰지 않습니다.

변환기는 자기 프로세스 그룹에서 실행합니다. 시간이 다 되면 그룹 전체를 끝내므로 자식 프로세스가 남지 않습니다. 시간 초과는 `render-timeout`, 출력이 너무 크면 `render-output-too-large`입니다. 어떤 형식을 무엇으로 바꾸는지는 [미리보기와 문서](Media-Documents.md)에 있습니다.

## 검사하지 않은 파일은 내보내지 않음

게스트와 공유 링크로 나가는 파일은 `rust/src/public_files.rs` 한 곳을 지납니다. 여기서는 백신 검사를 통과한 **사본**의 열린 파일만 돌려줍니다.

```mermaid
sequenceDiagram
  participant V as 방문자
  participant W as web
  participant Q as 검사 대기열
  V->>W: 공유 파일 요청
  W->>W: 현재 파일이 검사한 파일과 같은지 비교
  alt 깨끗한 사본이 있음
    W-->>V: 검사한 사본을 전송
  else 검사가 필요함
    W->>Q: 대기열에 없으면 추가
    W-->>V: 503, 30초 뒤 다시 시도
  end
```

- 크기, 장치, inode, 수정 시각, 변경 시각이 모두 같아야 같은 파일로 봅니다.
- 검사한 뒤 원래 경로를 다시 열지 않습니다. 그 사이에 파일을 바꿔치기해도 검사한 내용만 나갑니다.
- 백신이 없으면 허용하지 않고 `antivirus-scan-unavailable`로 거부합니다. 내 파일을 내가 쓰는 일은 영향을 받지 않습니다.
- 게스트의 ZIP 묶음, 문서 편집기에 전달하는 파일도 같은 규칙을 따릅니다.

| 오류 | 상태 | 뜻 |
| --- | --- | --- |
| `antivirus-scan-pending` | 503 | 검사를 기다리는 중 |
| `antivirus-source-changed` | 503 | 검사한 뒤 파일이 바뀜 |
| `antivirus-scan-unavailable` | 503 | 백신이 없거나 판정하지 못함 |
| `antivirus-infected` | 422 | 악성 코드가 발견됨 |

검사 대기열과 사본 보관은 [앱 센터](App-Center.md)의 백신 부분에 있습니다.

## 응답 헤더

`rust/src/auth.rs`의 `apply_common_headers`가 화면과 API 응답에 붙입니다.

| 헤더 | 값 |
| --- | --- |
| `Content-Security-Policy` | 스크립트와 스타일은 자기 서버의 파일만. 인라인 스크립트와 `eval` 금지. 다른 사이트의 틀 안에 넣기 금지 |
| `X-Frame-Options` | `DENY` |
| `X-Content-Type-Options` | `nosniff` |
| `Referrer-Policy` | `no-referrer` |
| `Permissions-Policy` | 카메라, 마이크, 위치, 결제, USB 끔 |
| `Cache-Control` | `private, no-store` |

한글 문서 화면은 WebAssembly를 쓰고 shNAS 화면 안의 틀에서 열립니다. 그래서 이 화면에만 `'wasm-unsafe-eval'`과 `SAMEORIGIN`을 허용합니다.

`Strict-Transport-Security`는 서버가 아니라 앞단 프록시가 정합니다. 도메인으로 열 때는 `deploy/caddy/address/site.caddy`가 `NAS_SITE_HSTS` 값을 씁니다. 집 안에서만 쓰는 방식은 0으로 둡니다.

오류 응답에는 소문자, 숫자, `-`로 된 짧은 코드만 넣습니다. 파일 경로나 DB 오류 문장이 섞이면 `internal-error`로 바꾸고 원문은 서버 로그에만 남깁니다.

## 감사 기록

로그인, 공유, 권한 변경 같은 일은 `audit_log` 표에 쌓입니다. `audit_chain` 표는 각 줄을 앞줄의 값과 묶어 HMAC으로 봉인합니다.

```mermaid
flowchart LR
  G[시작값] --> A[기록 1의 HMAC]
  A --> B[기록 2의 HMAC]
  B --> C[기록 3의 HMAC]
  K[NAS_SECRET에서 만든 키] --> A
  K --> B
  K --> C
```

유지 관리 작업(`rust/src/workers.rs`)이 10초마다 새 줄을 한 번에 5,000개까지 봉인합니다. 관리자는 `GET /api/v2/audit/verify`로 처음부터 다시 계산해 확인합니다. 어긋나면 `broken_at`에 위치가, `reason`에 이유가 나옵니다.

| 이유 | 뜻 |
| --- | --- |
| `mac-mismatch` | 줄의 내용이 바뀜 |
| `actor-mismatch` | 한 일의 주인이 바뀜 |
| `row-deleted` | 봉인한 줄이 사라짐 |
| `unsealed-gap` | 봉인하지 않은 줄이 중간에 있음 |

사용자를 완전히 지우면 기록의 사용자 번호도 비워집니다. 봉인에는 번호 대신 요약값을 넣었으므로 이때도 확인은 통과하고, 그 수를 `purged_actors`로 알려 줍니다. 목록은 `GET /api/v2/audit`, 파일로 받기는 `GET /api/v2/audit.csv`입니다.

가장 최근 줄을 끝에서부터 잘라 내면 DB 안의 정보만으로는 알 수 없습니다. 이를 확인하려면 응답의 `head` 값을 서버 밖에 적어 두고 비교합니다.

## 대량 변경 감지

`rust/src/ransomware.rs`는 최근 60초의 파일 변경 기록을 폴더와 사용자별로 묶어 봅니다. 변경 수가 기준(기본 60건, 10–10,000에서 조정) 이상이고 다음 중 하나가 보이면 사건으로 봅니다.

- 랜섬웨어가 쓰는 확장자가 많거나, 확장자가 바뀐 파일이 절반 이상
- 몸값을 요구하는 안내 파일과 의심스러운 이름이 함께 있음
- 파일 내용을 최대 8개, 64KiB씩 읽었을 때 대부분이 암호문처럼 무작위이고 다른 징후도 있음

원래 압축된 사진, 영상, ZIP은 내용 검사에서 뺍니다. 사건이 되면 다음을 합니다.

1. `ransomware-guard`로 시작하는 보호 [스냅샷](Snapshots.md)을 만듭니다.
2. 설정을 켠 경우 그 계정을 잠그고 세션을 끊습니다. 기본은 꺼짐입니다. 마지막 관리자는 잠그지 않습니다.
3. 감사 기록을 남기고 [알림](Notifications.md)을 켠 관리자에게 알립니다.

같은 폴더에서는 한 시간에 한 번만 사건을 만듭니다. 상태와 설정은 `/api/v2/admin/ransomware`에 있습니다.

> **주의:** 이 기능은 이미 바뀐 뒤에 알아챕니다. 보호 스냅샷에는 바뀐 파일도 들어 있을 수 있습니다. 이전 내용은 파일 버전, 그 전에 만든 스냅샷, [백업](Backup.md)에서 되살립니다.

## 시험

| 시험 | 확인하는 것 |
| --- | --- |
| `rust/src/hardening_tests.rs` | 고친 보안 문제가 다시 생기지 않는지 |
| `rust/src/public_contract_tests.rs` | 게스트와 공유 링크가 검사한 파일만 받는지 |
| `rust/src/webdav_fuzz_tests.rs`, `rust/src/uploads_fuzz_tests.rs` | 경로, Range, WebDAV 헤더와 XML, 업로드 범위에 무작위 입력. 기본 2만 회 |
| `scripts/r206_security_http.py`, `scripts/r210_security_http.py` | 실행한 서버에 HTTP로 요청해 확인 |
| `scripts/r217_app_security_test.py` | 앱 센터의 권한과 게이트웨이 |
| `scripts/security_scan.sh` | Trivy로 의존성과 이미지의 알려진 취약점 검사 |

무작위 입력 시험은 고정된 시드를 쓰므로 실패를 다시 만들 수 있습니다. `SHNAS_FUZZ_ITERS=1000000`으로 횟수를 늘립니다.

## 취약점 알리기

공개 이슈에 적지 마세요. GitHub 저장소의 **Security → Report a vulnerability**로 비공개로 알립니다. 재현 방법, 영향, 버전을 함께 적어 주세요. 고친 내용은 `master`의 최신 릴리스에만 들어갑니다. 자세한 내용은 [SECURITY.md](../../SECURITY.md)에 있습니다.

## 알려진 한계

- 보안 폴더를 뺀 파일은 데이터 폴더에 그대로 저장됩니다. 디스크를 도난당할 때를 대비하려면 [저장소](Storage.md)의 암호화한 풀을 씁니다.
- 앱 센터 서비스는 Docker를 다루기 위해 서버에서 root로 실행됩니다. 필요하지 않으면 설치하지 않아도 됩니다.
- `NAS_SECRET`을 바꾸는 자동 교체 기능은 없습니다.
