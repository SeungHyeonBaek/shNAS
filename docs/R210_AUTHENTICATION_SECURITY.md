# 인증수단 변경과 패스키 요청 제한

이 변경은 개선계획서 SEC01과 SEC04의 서버·웹·Android 인증 연동을 구현한다. 운영 DB에 시험 계정을 만들지 않으며, 회귀 시험은 독립 임시 DB와 로컬 서버에서 실행한다.

## 인증수단 변경 계약

일반 로그인과 `sessions.reauthenticated`만으로 인증수단을 변경하지 않는다. 기존 인증수단을 재증명한 뒤 짧게 유효한 일회성 `step_up_token`을 발급한다. 서버에는 토큰의 목적 분리 HMAC만 저장한다. 증명은 사용자, 세션 ID, 세션 epoch, 인증수단 버전, 작업 목적, 대상에 결합된다. 유효기간은 300초이며, 변경 트랜잭션 안에서 한 번 소비한다.

`POST /api/v2/security/reauth` 요청 예:

```json
{"v":1,"purpose":"totp-enroll","method":"totp","code":"123456"}
```

비밀번호 외 인증수단이 없는 최초 등록은 `method: "password"`와 `current_password`로 확인한다. TOTP가 이미 있으면 비밀번호 확인만으로 통과하지 않는다. `method: "totp"`로 현재 TOTP를 확인하거나, 비밀번호 방식과 현재 TOTP를 함께 제출할 수 있다. 신뢰 기기 쿠키는 재증명을 생략하는 근거가 아니다.

| 목적 | 보호되는 동작 | 대상 |
|---|---|---|
| `totp-enroll` | 최초 TOTP 등록 또는 기존 TOTP 교체 | 현재 사용자 |
| `totp-disable` | TOTP 해제 | 현재 사용자 |
| `passkey-register` | 패스키 추가 | 현재 사용자 |
| `passkey-revoke` | 패스키 해제 | 패스키 ID |
| `dav-password` | DAV 앱 비밀번호 발급 | 현재 사용자 |
| `admin-totp-reset` | 관리자의 사용자 TOTP 초기화 | 대상 사용자 ID |
| `native-storage` | 관리자 네이티브 스토리지 작업 승인 | 정규화한 작업의 SHA-256 hex |

보호 동작은 `X-Shnas-Step-Up` 헤더 또는 POST JSON의 `step_up_token`을 받는다. DELETE와 패스키 등록 시작은 헤더를 사용한다. 목적이나 대상이 다른 증명은 거절한다. 기존 `/api/v2/passkeys/reauth`는 `passkey-register` 목적을 지정하는 호환 별칭이며 새 증명 DTO를 반환한다.

## 비동기 작업에 대한 승인

`native-storage`의 target은 namespace·작업·파라미터·정책 세대·대상 identity를 정규화한 64자리 소문자 SHA-256 hex다. 관리자 현재 역할을 검사하고 enqueue 트랜잭션에서 `consume_queued`로 증명을 소비한다. 반환 receipt에는 원래 Binding·발급 시각·만료·grant 식별자와 전용 HMAC seal이 있다. worker의 `check_queued`는 변조·목적·target·원래 만료와 현재 사용자·세션·epoch·인증수단 버전·관리자 역할을 확인한다. 큐 payload의 만료를 늘리거나 scope를 바꿔 승인 범위를 확대할 수 없다. storage worker는 여기에 namespace 접근·root 정책 세대·대상 identity·job fence를 더 검사한다.

## 패스키 재인증

`POST /api/v2/passkeys/reauth/start`에 `v`, `purpose`, `target`을 제출한다. 기존 등록 패스키로 WebAuthn assertion을 생성하고 `/finish`에 `challenge_id`와 `credential`을 제출한다. 일반 로그인과 등록 challenge는 이 경로에서 사용할 수 없다. 서버는 원래 세션·epoch·인증수단 버전과 현재 활성 credential을 다시 확인하고 사용자 검증 UV를 요구한다.

웹은 브라우저 WebAuthn API를, Android WebView는 별도 Credential Manager bridge를 사용한다. Android 등록 시작은 웹에서 받은 목적 제한 증명을 헤더로 전달한다. 증명과 패스키 assertion은 영구 웹 저장소나 기기 설정에 저장하지 않는다.

구형 네이티브 `LoginActivity`에서 로그인한 경우에도 별도의 증명 없는 등록 함수를 호출하지 않는다. 등록 안내는 셸의 인증된 보안 설정으로 연결되고 같은 재인증 화면을 사용한다. 기존 셸 Activity를 재사용할 때도 세션 쿠키를 갱신하고 앱 잠금 확인 뒤 설정으로 이동한다. Android 등록·해제의 재인증 모달도 `closeOnSuccess`를 사용해 자신이 소유한 창만 닫는다.

## TOTP 등록과 교체

enroll은 증명을 소비하고 `enrollment_id`를 반환한다. 새 비밀은 해당 등록을 시작한 세션에만 보이며 pending GET, confirm, cancel 모두 같은 세션·epoch·인증수단 버전과 만료를 확인한다. confirm과 cancel은 `enrollment_id`를 제출해야 한다. 기존 session-unbound pending은 schema 74 이행 시 폐기한다.

등록 유효기간은 600초다. 재시작한 등록은 다른 ID를 받으므로 이전 등록 확인이 새 비밀을 활성화할 수 없다. 기존 암호화 pending blob과 생성 시각의 CAS를 유지하며, 새 TOTP·복구 코드·인증수단 버전·세션 epoch·감사 기록을 한 트랜잭션에서 교체한다. 기존 TOTP는 새 TOTP 확인이 성공할 때까지 활성 상태로 유지한다.

인증수단 변경 뒤 다른 세션과 DAV 비밀번호·동기화 토큰을 철회한다. 현재 세션은 새 epoch로 유지해 복구 코드를 표시한다. 기기 목록과 현재 세션을 삭제하는 대신 `devices.trusted_epoch`를 무효화해 다음 로그인에서 예전 기기 쿠키로 MFA를 생략할 수 없게 한다. 실제 로그인 성공 후에만 신뢰 epoch를 다시 설정한다.

복구 코드는 일반 인증수단 교체의 대체 증명으로 받지 않는다. 기존 로그인 복구 코드의 일회성 소비는 유지한다. 인증수단을 모두 잃은 계정은 관리자 계정 복구 흐름을 사용한다.

## SSO와 디렉터리 계정의 경계

기존 TOTP나 패스키를 가진 SSO·LDAP 계정은 그 수단으로 재증명할 수 있다. 로컬 비밀번호가 있는 연결 계정은 최초 등록 시 그 비밀번호를 사용할 수 있다. 일반 OIDC callback의 세션 생성 시각을 높은 강도의 재인증으로 취급하지 않는다.

전용 IdP 재인증을 추가하려면 다음 공급자 계약을 먼저 확정해야 한다.

- 기존 연결의 issuer·subject와 시작 세션·목적을 전용 state에 결합.
- `max_age=0` 또는 동등 정책을 요청하고 반환한 `auth_time`을 검증.
- 허용할 `acr`과 `amr` 값을 공급자별로 정하고, 필요한 인증 강도와 실제 의미를 검증.
- 다른 사용자로의 자동 전환, 로그인만 된 기존 IdP 쿠키, 인증 강도를 확인할 수 없는 응답으로 MFA 교체를 허용하지 않음.
- PKCE·nonce·state 쿠키·서명·audience·issuer·계정 비활성화 검증과 중단·재사용 시험 유지.

이 계약이 없는 SSO 전용 계정에 약한 우회 경로를 제공하지 않는다. UI는 등록된 인증수단 사용 또는 관리자 복구를 안내한다. 공급자별 전용 재인증은 이번 변경의 완료 항목에 포함하지 않는다.

## 요청과 상태 저장량 제한

모든 패스키 처리기는 기존 인증 실행 semaphore를 사용한다. 기본 동시 실행은 4개이며 `NAS_LOGIN_CONCURRENCY` 범위 1–16을 재사용한다. 시작뿐 아니라 완료에도 요청 예산을 적용한다.

| 경계 | 기본 상한 |
|---|---:|
| 공개 패스키 작업 종류별 전역 요청 | 60초당 600회 |
| 공개 작업 종류별 실제 클라이언트 IP 요청 | 60초당 120회 |
| 공개 작업 종류별 정규화 계정 요청 | 60초당 20회 |
| 인증된 등록·재인증 작업 종류별 사용자 요청 | 60초당 12회 |
| 인증된 작업 종류별 전역 요청 | 60초당 300회 |
| 로그인 pending | 프로세스당 1,024개 |
| 등록 pending | 프로세스당 128개 |
| 재인증 pending | 프로세스당 256개 |
| 종류별 사용자 pending | 4개 |
| 활성 패스키 | 사용자당 32개 |
| 패스키 실패 기록 키 | 프로세스당 10,000개, 키당 5개 시각 |
| step-up 증명 | DB당 10,000개, 사용자당 12개 |

요청 예산은 기존 `security_budgets`의 영속 테이블을 사용하며 같은 DB를 쓰는 프로세스가 공유한다. pending은 프로세스 메모리에 있으므로 다중 웹 프로세스에서는 동일 challenge의 start·finish 라우팅이 필요하고, 전체 pending 상한은 프로세스 수만큼 합산된다. 재시작은 진행 중 challenge를 무효화하지만 요청 예산을 초기화하지 않는다. 공유 NAT의 실제 부하에 따라 상한을 평가하되, 상한을 없애지 않는다.

알려진 사용자 여부만으로 즉시 다른 오류를 내지 않도록 계정과 자격이 없는 경우에도 성공 형태의 dummy challenge를 반환한다. descriptor 개수를 맞추고 dummy descriptor는 계정별로 안정적으로 생성한다. dummy는 서버에서 인증에 성공할 수 없다. 계정명을 먼저 입력하는 WebAuthn의 credential descriptor 정보를 완전히 은닉하는 discoverable credential 로그인은 별도 기능이며, 이 변경을 완전한 부채널 방지로 표현하지 않는다.

## 검증

```bash
cargo test --manifest-path rust/Cargo.toml security_stepup::tests -- --test-threads=1
cargo test --manifest-path rust/Cargo.toml passkeys::tests -- --test-threads=1
python3 scripts/r210_security_http.py --binary /path/to/test/shnas --web web --output artifacts/r210-security-http.json
node --check web/app.js
node scripts/r210_stepup_ui_test.js
```

HTTP fixture는 일반 세션의 변경 거절, 목적·세션·재사용 제한, pending 세션 격리, 이전 등록과의 경쟁, 현재 세션 보존과 다른 접근 자격 철회, 기존 MFA 수준 요구, 원자적 TOTP 교체, 신뢰 기기 재검증, 관리자 대상 결합과 패스키 pending 상한을 확인한다. 같은 실제 서버의 AUTH01 회귀 6그룹은 압축·편집·미디어 API의 예약 경로·인코딩·별칭 거절과 일반 dot 파일·하위 `.uploads` 폴더의 양성 대조를 확인한다.

실행 결과는 step-up Rust 7/7, `r210-integration`/schema83 서버의 실제 HTTP fixture **16/16**(기존 인증 10개와 AUTH01 6그룹), step-up UI VM 회귀 21/21이다. 2026-10-17 HTTP 시험의 서버 SHA-256은 `7aee75fe19cca763266be15cf03ad1834403cb1685f630f77216a295a3fb115b`이다. fixture는 임시 폴더의 실행 파일 사본과 새 DB·테스트 계정을 사용하며, [r210-security-http-20261017.json](evidence/r210-security-http-20261017.json)에도 해시와 모든 항목을 기록한다. 미디어 양성 대조는 유효한 작은 PNG의 실제 index·원본 Range 읽기·큐 입장까지 확인한 것이며 renderer 출력 검증으로 합산하지 않는다.

UI 회귀는 실제 production 함수를 작은 DOM adapter로 실행하며 methods 조회 중 취소·세션 변경, 오래된 응답과 새 modal의 소유권, 증명 목적, 입력 지우기를 검증한다. `requestStepUp(purpose,target,{signal,closeOnSuccess:true})`는 성공 시에도 소유권과 세대가 유지된 자신의 dialog만 닫는다. 기본값은 기존 계정 UI를 위해 닫지 않는 동작을 유지한다. native-storage 재인증에는 인증수단 변경이나 다른 세션 폐기를 예고하는 문구를 표시하지 않는다. Android 내장 JavaScript는 추출 후 문법 검사를 통과했다.

2026-10-17에는 최신 `ApiClient`, `ShellActivity`, `LoginActivity`를 포함한 Android Java 소스를 Oracle의 격리 사본에서 실제 컴파일했다. 기존 JDK 17 ARM, SDK 36, Gradle 9.5.0 캐시를 재사용해 `:app:compileDebugJavaWithJavac`와 `:app:testDebugUnitTest`가 성공했고, 기존 JVM 단위 시험 **15/15**가 실패·오류·생략 없이 통과했다. AAPT2는 네트워크가 차단된 기존 x86 helper로 실행했으며 APK 서명·설치·배포는 하지 않았다. 전체 Java 소스 SHA-256과 실행 결과는 [r210-android-20261017.json](evidence/r210-android-20261017.json)에 있다. 새 [Android CI](../.github/workflows/android.yml)는 Ubuntu 24.04/JDK 17 및 SDK 36/Build Tools 36.0.0을 명시해 같은 두 작업을 실행한다. CI 설정의 정적 검사는 완료했으며, 이 문서의 실제 컴파일 결과는 Oracle 실행에 해당한다.

실제 브라우저·Android의 Credential Manager UI 및 기기 잠금·생체 인증 확인은 소스 검사나 서버 fixture만으로 완료 처리하지 않는다. 공급자별 OIDC 재인증, 다중 프로세스 라우팅, NAT 부하 수치는 해당 환경에서 별도 검증한다.
