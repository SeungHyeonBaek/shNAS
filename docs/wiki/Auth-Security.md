# 인증과 보안

관련 모듈: `auth.rs`, `security.rs`, `passkeys.rs`, `oidc.rs`, `ldap.rs`, `control.rs`. 보안 신고 절차는 [SECURITY.md](../../SECURITY.md)에 있습니다.

## 비밀번호

비밀번호는 PBKDF2-HMAC-SHA256 600,000회, 16바이트 무작위 솔트로 저장합니다(`pbkdf2_sha256$회수$솔트$해시`). 검증할 때 회수가 310,000–1,000,000 범위 밖이거나 형식이 맞지 않으면 KDF를 돌리기 전에 거부하므로, 조작된 검증값으로 CPU를 소모시킬 수 없습니다. 비교는 상수 시간으로 합니다. 예전 비용(310,000회)으로 저장된 비밀번호는 그대로 쓸 수 있고, 다음 웹 로그인에 성공하면 새 비용으로 다시 저장됩니다.

로그인 시도는 IP와 계정을 함께 추적해 제한합니다(`password_login_allowed`, `password_protocol_admission`). 계정을 바꿔 가며 시도해도 같은 IP로 묶이며, 제한 상태는 DB에 남아 재시작 후에도 유지됩니다. `NAS_PASSWORD_MAX_AGE`를 켜면 오래된 비밀번호는 변경을 요구합니다.

https로 로그인하면 세션 쿠키 이름은 `__Host-nas_session`입니다. 브라우저는 다른 호스트가 이 쿠키를 만들거나 바꾸지 못하게 하므로, 하위 도메인에서 여는 앱이 세션을 바꿔치기할 수 없습니다. https 요청에서는 예전 이름(`nas_session`)을 받지 않습니다. http로만 쓰는 NAS는 `nas_session`을 계속 씁니다.

## 2단계 인증

TOTP 비밀은 `NAS_TOTP_KEYRING`의 키로 암호화해 저장합니다. 키링에 버전을 두어 새 키로 교체해도 기존 사용자의 비밀을 읽을 수 있습니다. 신뢰 기기로 표시하면 `NAS_DEVICE_TRUST_TTL` 동안 2단계 확인을 생략합니다.

## 패스키

webauthn-rs 0.5.5로 WebAuthn 등록·로그인을 처리합니다. 경로는 `/api/v2/passkeys/{register,auth}/{start,finish}`입니다.

## 외부 로그인

OIDC는 인가 코드 흐름을 쓰고 `/.well-known/openid-configuration`으로 발견합니다. 자동 가입과 필수 그룹을 설정할 수 있고, 관리자는 `/api/v2/admin/oidc/links`에서 연결을 관리합니다.

LDAP는 암호화된 연결만 허용하며, 사용자 필터에 `{username}` 자리표시자가 있어야 합니다.

## 역할

역할은 `admin`, `user`, `guest`입니다. 게스트는 공유받은 범위 안에서만 동작하며, 게스트 확인 코드는 4자리 값을 HMAC 검증값으로 저장합니다(`security.rs`). 관리자 전용 API는 `/api/v2/admin/*` 아래에 있습니다.

## 서버 측 방어

| 항목 | 구현 |
| --- | --- |
| 비밀값 노출 | OIDC·LDAP 비밀은 `Debug` 출력에서 `[redacted]`로 가려짐(테스트로 확인) |
| 경로 탈출 | `paths.rs`에서 정규화하고 심볼릭 링크를 따라가지 않음 |
| 렌더러 격리 | 변환기는 자체 프로세스 그룹에서 실행, 출력 크기·시간 제한(`render_process.rs`), 컨테이너가 바깥 격리층 |
| 자원 제한 | `resource_limits.rs`가 작업별 동시성과 크기 상한을 관리 |
| 파서 퍼징 | 경로·Range·WebDAV 헤더·XML 본문·업로드 Content-Range를 고정 시드 무작위 입력으로 검사(`webdav_fuzz_tests.rs`, `uploads_fuzz_tests.rs`). 기본 2만 회, `SHNAS_FUZZ_ITERS=1000000`으로 늘릴 수 있음 |
| 회귀 검사 | `hardening_tests.rs`, `scripts/security_regression.py`, `scripts/security_scan.sh` |


## 재인증(step-up)

`security_stepup.rs`는 TOTP 초기화, 새 복구 코드 발급, 저장소 이동처럼 위험한 작업에 짧게 유효한 1회용 증명을 요구합니다. 로그인한 세션만으로는 부족하고, 사용자는 TOTP나 패스키(`/api/v2/passkeys/reauth/{start,finish}`)로 다시 인증해야 합니다. 증명은 작업 목적과 대상에 묶이며, 보호 대상을 바꾸는 트랜잭션 안에서 소비됩니다. 웹에서는 `requestStepUp(purpose,target)`이 이 흐름을 처리하고 요청 본문에 `step_up_token`을 붙입니다.

## 게스트·공개 링크 파일 경계

`public_files.rs`는 게스트와 공개 링크가 받는 파일 바이트의 단일 관문입니다. 바이러스 검사를 통과한 파일 설명자만 내보내며, 검사가 안 됐거나 진행 중이면 `antivirus-scan-unavailable`, `antivirus-scan-pending` 오류를 돌려줍니다. 경로를 검사한 뒤 다시 여는 방식을 쓰지 않으므로 검사와 전송 사이에 파일이 바뀌어도 검사 결과가 유지됩니다. ZIP 묶음 다운로드도 게스트는 이 경계를 거칩니다.

## 렌더러 샌드박스

`renderer_sandbox.rs`는 문서·미디어 변환기를 Landlock과 seccomp로 가둡니다. 변환기는 자기 입력 폴더와 설치된 런타임만 읽고 작업 폴더에만 씁니다. 커널이 이를 지원하지 않으면 변환을 거부합니다.
