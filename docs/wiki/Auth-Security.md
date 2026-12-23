# 로그인과 권한

사용자가 누구인지 확인하고, 무엇을 할 수 있는지 정하는 방법을 설명합니다. 서버 전체의 방어와 키 목록은 [보안 설계](Security-Design.md)에 있습니다.

## 관련 코드

| 파일 | 하는 일 |
| --- | --- |
| `rust/src/auth.rs` | 로그인, 세션, CSRF, TOTP, 로그인 제한, 범위 확인 |
| `rust/src/security.rs` | 비밀번호 해시와 토큰 |
| `rust/src/security_stepup.rs` | 위험한 작업 전의 재인증 |
| `rust/src/passkeys.rs` | 패스키 |
| `rust/src/oidc.rs`, `rust/src/ldap.rs` | 외부 계정 |
| `rust/src/control.rs` | 계정 관리, 가입 신청, 비밀번호 재설정, 앱 비밀번호 |
| `rust/src/sync_tokens.rs` | 동기화 프로그램의 토큰 |

## 로그인 흐름

```mermaid
sequenceDiagram
  participant B as 브라우저
  participant S as web
  participant D as SQLite
  B->>S: 사용자 이름과 비밀번호
  S->>D: IP와 계정의 시도 횟수 확인
  alt 한도를 넘음
    S-->>B: 429 login-throttled
  else 계속
    S->>S: PBKDF2로 비밀번호 확인
    opt 2단계 인증이 켜져 있고 새 기기임
      S-->>B: 코드 요청
      B->>S: TOTP 또는 복구 코드
    end
    S->>D: 세션과 기기 기록
    S-->>B: 세션 쿠키와 CSRF 토큰
  end
```

없는 사용자 이름이어도 비밀번호 계산은 똑같이 합니다. 응답 시간으로 계정이 있는지 알아내지 못하게 하려는 것입니다.

## 비밀번호

비밀번호는 PBKDF2-HMAC-SHA256 600,000회, 16바이트 무작위 솔트로 계산해 `pbkdf2_sha256$회수$솔트$해시` 형식으로 저장합니다. 비교는 상수 시간으로 합니다.

- 저장된 회수가 310,000–1,000,000 밖이거나 형식이 틀리면 계산하기 전에 거부합니다. 조작된 값으로 CPU를 오래 쓰게 만들 수 없습니다.
- 예전 비용으로 저장된 비밀번호도 쓸 수 있습니다. 다음 웹 로그인에 성공하면 새 비용으로 다시 저장합니다.
- 동시에 계산하는 수는 `NAS_LOGIN_CONCURRENCY`(기본 4, 1–16)로 제한합니다. 넘으면 429 `login-busy`를 돌려줍니다.

새 비밀번호의 규칙은 `rust/src/control.rs`에 있습니다. 화면은 `GET /api/v2/security/policy`로 규칙을 읽습니다.

| 설정 | 기본값 | 뜻 |
| --- | --- | --- |
| `NAS_PASSWORD_MIN_LENGTH` | `compose.yaml` 15, 코드 8 | 최소 길이. 8보다 낮출 수 없음 |
| `NAS_PASSWORD_MAX_LENGTH` | 256 | 최대 바이트 |
| `NAS_PASSWORD_CLASSES` | 2 | 섞어야 하는 문자 종류 1–4 |
| `NAS_PASSWORD_MAX_AGE` | 0 | 지나면 변경을 요구. 0은 끔 |

서로 다른 문자가 4개보다 적거나, 흔한 비밀번호이거나, 사용자 이름이 들어 있으면 거부합니다. 오류는 `password-too-short`, `password-common`, `password-contains-username`, `password-too-simple`입니다.

## 세션과 쿠키

| 쿠키 | 용도 | 속성 |
| --- | --- | --- |
| `__Host-nas_session` | https 세션 | HttpOnly, Secure, SameSite=Strict |
| `nas_session` | http로만 쓰는 NAS의 세션 | HttpOnly, SameSite=Strict |
| `nas_csrf` | 화면이 읽어 요청에 넣는 값 | 화면에서 읽을 수 있음 |
| `nas_device_…` | 이 계정으로 로그인한 적이 있는 기기 | HttpOnly |

`__Host-`로 시작하는 쿠키는 다른 하위 도메인이 만들거나 바꿀 수 없습니다. 그래서 하위 도메인에서 여는 [앱 센터](App-Center.md)의 앱이 세션을 바꿔치기하지 못합니다. https 요청에서는 예전 이름(`nas_session`)을 받지 않습니다.

- 세션 번호는 32바이트 무작위 값입니다. 기본 유효 시간은 `NAS_SESSION_TTL` 43,200초(12시간)입니다.
- 한 기기에는 살아 있는 세션을 하나만 둡니다.
- `users.session_epoch`를 올리면 그 사용자의 세션이 한꺼번에 무효가 됩니다. 비밀번호 변경, 세션 전체 끊기, 인증 수단 변경이 이 값을 올립니다.
- 비밀번호를 바꿔야 하는 계정에는 `restricted` 세션을 줍니다. 이 세션으로는 파일 API를 쓸 수 없습니다(`password-change-required`).

### CSRF

내용을 바꾸는 요청은 `x-csrf-token` 헤더가 세션에 저장된 값과 같아야 합니다. 다르면 `csrf-invalid`입니다. 비교는 상수 시간으로 합니다. 규칙은 [API](API.md)에도 있습니다.

### 세션 보기와 끊기

| 주소 | 하는 일 |
| --- | --- |
| `POST /api/v2/me/sessions/revoke` | 내 세션 전체 끊기 |
| `/api/v2/sessions/{id}` | 세션 하나 끊기 |
| `/api/v2/devices/{id}` | 기기 하나 끊기 |

## 로그인 제한

횟수는 `security_budgets` 표에 저장하므로 서버를 다시 켜도 남습니다. IP와 사용자 이름은 그대로 적지 않고 `NAS_SECRET`으로 계산한 HMAC만 적습니다. 줄 수는 최대 20,000개입니다.

| 대상 | 한도 |
| --- | --- |
| 비밀번호, IP마다 | 5분에 30회 |
| 비밀번호, 계정마다 | 5분에 10회, 1시간에 60회 |
| 비밀번호, IP와 계정의 조합 | 5분에 실패 5회 |
| 게스트 로그인, IP마다 | 5분에 20회 |
| 패스키 로그인 | 전체 1분에 600회, IP마다 120회, 계정마다 20회 |
| 재인증 | 사용자마다 5분에 12회, IP마다 120회 |
| OIDC 시작 | IP마다 1분에 20회 |

한도를 넘으면 429와 함께 `retry-after`를 보냅니다. 이미 로그인한 세션과 패스키 로그인은 비밀번호 한도의 영향을 받지 않습니다. 누군가 내 계정에 일부러 틀린 비밀번호를 넣어도 다른 길이 남습니다. [WebDAV와 일정](Protocols.md)도 같은 비밀번호 한도를 쓰되, 성공한 요청은 횟수에서 빼 줍니다.

방문자 주소를 어떻게 아는지는 [보안 설계](Security-Design.md)의 믿는 범위에 있습니다.

## 2단계 인증

RFC 6238 방식의 TOTP(SHA-1, 6자리, 30초)를 씁니다. 앞뒤로 한 칸의 시간 차이를 허용합니다.

- 비밀은 20바이트이고, `NAS_TOTP_KEYRING`의 키로 AES-256-GCM 암호화해 저장합니다. 암호문에 키 버전이 들어 있어 새 키로 바꿔도 예전 비밀을 읽습니다.
- 새로 등록할 때 쓰는 키는 `NAS_TOTP_ACTIVE_KEY_VERSION`이 정합니다.
- 한 번 쓴 코드는 다시 쓸 수 없습니다(`two-factor-replayed`).
- 등록은 10분 안에, 시작한 세션에서 끝내야 합니다.
- 복구 코드는 10개입니다. 비밀번호처럼 해시로 저장하고 한 번만 쓸 수 있습니다.

한 번 끝까지 로그인한 기기는 자동으로 기억합니다. 따로 고르는 단계는 없습니다. 기억한 기기에서는 `NAS_DEVICE_TRUST_TTL`(기본 90일) 동안 코드를 묻지 않습니다. 비밀번호를 바꾸거나 인증 수단을 바꾸면 기억한 기기도 모두 지워집니다.

### 관리자 필수 정책

`admin_mfa_required` 설정이 켜져 있으면 TOTP나 패스키가 없는 관리자는 `/api/v2/admin/*`을 쓸 수 없습니다(`admin-mfa-required`). 새로 설치한 서버는 처음 켤 때 이 설정을 켭니다(`rust/src/server.rs`). 예전 버전에서 올린 서버는 쓰던 설정을 유지합니다. 바꾸는 곳은 `/api/v2/admin/security/mfa-policy`입니다. 자신의 인증 수단을 먼저 등록해야 켤 수 있습니다(`admin-mfa-enroll-first`).

## 패스키

webauthn-rs 0.5.5로 WebAuthn을 처리합니다. 경로는 `/api/v2/passkeys/{register,auth,reauth}/{start,finish}`입니다. 패스키로 로그인하면 비밀번호와 TOTP를 묻지 않습니다.

- https 주소가 필요합니다. `NAS_PUBLIC_ORIGIN`에서 정하거나 `NAS_PASSKEY_RP_ID`, `NAS_PASSKEY_ORIGIN`으로 따로 정합니다. 없으면 `passkey-not-configured`입니다.
- Android 앱의 출처는 `NAS_PASSKEY_ANDROID_ORIGINS`에 적습니다.
- 한 사용자는 32개까지 등록합니다.
- 진행 중인 요청은 메모리에 5분 동안 둡니다. 그 사이 서버를 다시 켜면 처음부터 다시 합니다.
- 없는 계정에도 같은 모양의 응답을 보냅니다. 무작위로 보이는 키 번호를 섞어 계정이 있는지 알 수 없게 합니다.

## 재인증

로그인한 세션만으로는 부족한 작업이 있습니다. 이때 사용자는 비밀번호, TOTP, 패스키로 다시 확인하고 한 번만 쓸 수 있는 증명을 받습니다. 증명은 5분 동안 유효합니다.

```mermaid
flowchart LR
  A[위험한 작업] --> B{증명이 있는가}
  B -->|없음| C[다시 인증]
  C --> D[목적과 대상에 묶인 증명]
  D --> E[작업 요청에 첨부]
  B -->|있음| E
  E --> F[같은 트랜잭션에서<br/>증명 소비와 변경]
```

증명은 사용자, 세션, 인증 수단의 버전, 목적, 대상에 묶입니다. 한 사용자의 네트워크 드라이브 비밀번호를 만들려고 받은 증명으로 패스키를 지울 수 없습니다. 데이터베이스에는 토큰의 HMAC만 저장합니다.

| 목적 | 필요한 작업 |
| --- | --- |
| `totp-enroll`, `totp-disable`, `recovery-regenerate` | 2단계 인증 등록, 해제, 복구 코드 다시 만들기 |
| `passkey-register`, `passkey-revoke` | 패스키 등록과 삭제 |
| `dav-password`, `network-drive-password` | 앱 비밀번호 만들기 |
| `recovery-kit` | 관리자가 복구 파일 받기 |
| `admin-totp-reset` | 관리자가 다른 사용자의 2단계 인증 초기화 |
| `native-storage` | [저장소](Storage.md)의 디스크 작업 |

TOTP나 패스키가 있으면 비밀번호만으로는 재인증할 수 없습니다(`step-up-existing-factor-required`). 쓸 수 있는 방법은 `GET /api/v2/security/reauth/methods`로 확인하고, `POST /api/v2/security/reauth`나 패스키의 `reauth` 경로로 증명을 받습니다. 증명은 `x-shnas-step-up` 헤더나 본문의 `step_up_token`에 넣습니다. 웹에서는 `requestStepUp(purpose,target)`이 이 과정을 처리합니다.

인증 수단이나 로그인 비밀번호가 바뀌면 다른 세션, 기억한 기기, WebDAV 앱 비밀번호, 네트워크 드라이브 비밀번호, 동기화 토큰을 끊습니다. 인증 수단을 바꿀 때는 지금 쓰는 세션만 남기고, 비밀번호를 바꾸면 모두 다시 로그인합니다.

## 외부 계정

### OIDC

인가 코드 흐름에 PKCE(S256)를 씁니다. `/.well-known/openid-configuration`으로 주소를 찾고, https 주소만 쓰며, 리디렉션은 따라가지 않습니다.

- `state`, `nonce`, 검증값은 32바이트 무작위 값입니다. 데이터베이스에는 HMAC과 암호문만 10분 동안 둡니다.
- 토큰의 서명, 발급자, 대상, `nonce`, 시각을 확인합니다. RSA, ECDSA, EdDSA 서명을 받습니다.
- 계정은 이메일이 아니라 발급자와 `sub` 값으로 연결합니다. 이메일이 같아도 다른 계정에 들어가지 못합니다.
- 필수 그룹을 정하면 `groups` 값을 확인합니다. 자동 가입은 기본으로 꺼져 있습니다.
- OIDC로 로그인하면 shNAS의 TOTP를 묻지 않습니다. 2단계 인증은 외부 서비스가 맡습니다.

이미 있는 계정에 연결할 때는 `/api/v2/oidc/link/start`를 씁니다. 관리자는 `/api/v2/admin/oidc/links`에서 연결을 관리합니다. 연결을 끊으면 그 사용자의 세션도 끊습니다.

### LDAP

`ldaps://`나 StartTLS를 쓰는 `ldap://`만 허용합니다(`insecure-ldap-transport`). 서비스 계정으로 사용자를 찾은 뒤, 찾은 사용자로 다시 접속해 비밀번호를 확인합니다.

- 사용자 필터에는 `{username}`이 정확히 하나 있어야 합니다. 넣는 값은 이스케이프합니다.
- 결과가 정확히 한 명일 때만 계속합니다.
- 계정은 `entryUUID` 같은 바뀌지 않는 값으로 연결합니다.
- 비밀번호 로그인과 같은 한도를 쓰고, shNAS의 TOTP도 묻습니다.

OIDC나 LDAP 설정이 일부만 있으면 서버가 시작하지 않습니다(예: `incomplete-ldap-configuration`). 설정 이름은 [설정](Configuration.md)에 있습니다.

## 앱 비밀번호와 토큰

브라우저가 아닌 프로그램에는 따로 만든 비밀번호를 줍니다.

| 종류 | 형식과 저장 | 쓸 수 있는 곳 |
| --- | --- | --- |
| WebDAV 앱 비밀번호 | 24바이트 무작위 값. 해시만 저장. 하나만 유효 | [WebDAV와 일정](Protocols.md) |
| 네트워크 드라이브 비밀번호 | 다섯 글자씩 네 묶음. SMB용 해시를 암호화해 저장 | [네트워크 드라이브](Network-Drive.md) |
| 동기화 토큰 | `st1.` 또는 `st2.`로 시작. HMAC만 저장. 최대 16개, 기본 90일 | [동기화](Sync.md)와 이어 올리기 |

모두 만들 때 한 번만 보여 줍니다. TOTP를 켠 계정이나 2단계 인증이 필수인 관리자는 WebDAV에 계정 비밀번호를 쓸 수 없고 앱 비밀번호만 쓸 수 있습니다. 2단계 인증을 우회하는 길이 되지 않게 하려는 것입니다.

## 역할과 범위

계정의 역할은 `admin`과 `user` 두 가지입니다. 게스트는 역할이 아니라 계정에 붙은 표시입니다.

| 범위 | 접근할 수 있는 사람 |
| --- | --- |
| `home` | 본인 |
| `shared` | 로그인한 사용자. 게스트는 허용한 동작만 |
| `team:<번호>` | 읽기, 쓰기, 관리 권한을 받은 사용자나 그룹 |
| `home:<사용자 번호>` | 관리자 |

`/api/v2/admin/*`은 관리자만 씁니다. 마지막 관리자는 끄거나 강등할 수 없습니다(`last-active-admin`).

게스트 접근은 기본으로 꺼져 있습니다. 켜면 `POST /api/v2/guest`로 들어와 공유 폴더만 볼 수 있습니다. 게스트가 부를 수 있는 API는 허용 목록(`guest_may_call`)으로 정합니다. 목록에 없으면 거부하므로, 새 API를 더해도 저절로 열리지 않습니다. 게스트가 올린 파일의 4자리 확인 코드는 HMAC으로 저장합니다. 자세한 내용은 [공유와 게스트](Sharing.md)에 있습니다.

## 첫 관리자와 가입

데이터베이스를 처음 만들 때 `NAS_USER`와 `NAS_PASSWORD`로 관리자를 만듭니다. 비밀번호를 정하지 않으면 무작위로 정합니다.

사용자 이름이나 비밀번호가 `admin`이면 추측하기 쉬우므로 첫 로그인 때 비밀번호를 바꿔야 합니다. 이름이 `admin`인 계정은 그때 `NAS_BOOTSTRAP_TOKEN`도 입력해야 합니다(`bootstrap-token-required`). 설치 과정은 [설치](Install.md)에 있습니다.

다른 사람은 `/api/v2/signup`으로 가입을 신청하고 관리자가 승인합니다. 기다리는 신청은 `NAS_SIGNUP_MAX_PENDING`(기본 50)개까지입니다. 이미 있는 이름으로 신청해도 같은 응답을 보냅니다.

## 계정 되찾기

```mermaid
sequenceDiagram
  participant U as 사용자
  participant S as 서버
  participant A as 관리자
  U->>S: 재설정 요청
  S-->>U: 항상 같은 202 응답
  A->>S: 요청 승인
  S-->>A: 한 번만 보이는 토큰
  A-->>U: 직접 전달
  U->>S: 토큰과 새 비밀번호
```

- 토큰은 24시간 유효하고 한 번만 쓸 수 있습니다. 서버에는 해시만 있습니다.
- 관리자는 사용자의 새 비밀번호를 알 수 없습니다.
- 승인하면 그 사용자의 세션을 끊습니다.
- 요청은 IP마다 `NAS_RESET_RATE_WINDOW`(기본 3,600초) 동안 `NAS_RESET_RATE_LIMIT`(기본 5)회까지입니다.
- 비밀번호를 재설정해도 2단계 인증은 그대로입니다. 인증 앱을 잃었으면 복구 코드를 쓰거나 관리자가 따로 초기화합니다.

혼자 쓰는 관리자가 모든 수단을 잃은 경우는 [복구](Recovery.md)를 보세요.

## 보안 점검

관리자 화면의 보안 점검은 `GET /api/v2/admin/security-advisor`의 결과를 보여 줍니다. 100점에서 심각한 문제는 25점, 경고는 10점, 알림은 3점을 뺍니다. 2단계 인증이 없는 관리자, 90일 동안 쓰지 않은 관리자, 만료가 없는 공유 링크, 오래된 백업 등을 찾습니다.

## 알려진 한계

- 사용자가 스스로 비밀번호를 되찾는 메일은 없습니다. 관리자의 승인이 필요합니다.
- TOTP는 SHA-1, 6자리, 30초만 지원합니다.
- http로만 쓰는 서버에서는 패스키를 쓸 수 없고 쿠키에 `Secure`가 붙지 않습니다.
