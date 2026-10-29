# 인증과 보안

관련 모듈: `auth.rs`, `security.rs`, `passkeys.rs`, `oidc.rs`, `ldap.rs`, `control.rs`. 보안 신고 절차는 [SECURITY.md](../../SECURITY.md)에 있습니다.

## 비밀번호

비밀번호는 PBKDF2-HMAC-SHA256 310,000회, 16바이트 무작위 솔트로 저장합니다(`pbkdf2_sha256$회수$솔트$해시`). 검증할 때 회수가 310,000–1,000,000 범위 밖이거나 형식이 맞지 않으면 KDF를 돌리기 전에 거부하므로, 조작된 검증값으로 CPU를 소모시킬 수 없습니다. 비교는 상수 시간으로 합니다.

로그인 시도는 IP와 계정을 함께 추적해 제한합니다(`password_login_allowed`, `password_protocol_admission`). 계정을 바꿔 가며 시도해도 같은 IP로 묶이며, 제한 상태는 DB에 남아 재시작 후에도 유지됩니다. `NAS_PASSWORD_MAX_AGE`를 켜면 오래된 비밀번호는 변경을 요구합니다.

## 2단계 인증

TOTP 비밀은 `NAS_TOTP_KEYRING`의 키로 암호화해 저장합니다. 키링에 버전을 두어 새 키로 교체해도 기존 사용자의 비밀을 읽을 수 있습니다. 교체 절차는 [PHASE8_SECRET_ROTATION_RUNBOOK.md](../PHASE8_SECRET_ROTATION_RUNBOOK.md)에 있습니다. 신뢰 기기로 표시하면 `NAS_DEVICE_TRUST_TTL` 동안 2단계 확인을 생략합니다.

## 패스키

webauthn-rs 0.5.5로 WebAuthn 등록·로그인을 처리합니다. 경로는 `/api/v2/passkeys/{register,auth}/{start,finish}`입니다.

## 외부 로그인

OIDC는 인가 코드 흐름을 쓰고 `/.well-known/openid-configuration`으로 발견합니다. 자동 가입과 필수 그룹을 설정할 수 있고, 관리자는 `/api/v2/admin/oidc/links`에서 연결을 관리합니다. 자세한 내용은 [SHNAS_OIDC.md](../SHNAS_OIDC.md)에 있습니다.

LDAP는 암호화된 연결만 허용하며, 사용자 필터에 `{username}` 자리표시자가 있어야 합니다. [SHNAS_LDAP.md](../SHNAS_LDAP.md)를 보세요.

## 역할

역할은 `admin`, `user`, `guest`입니다. 게스트는 공유받은 범위 안에서만 동작하며, 게스트 확인 코드는 4자리 값을 HMAC 검증값으로 저장합니다(`security.rs`). 관리자 전용 API는 `/api/v2/admin/*` 아래에 있습니다.

## 서버 측 방어

| 항목 | 구현 |
| --- | --- |
| 비밀값 노출 | OIDC·LDAP 비밀은 `Debug` 출력에서 `[redacted]`로 가려짐(테스트로 확인) |
| 경로 탈출 | `paths.rs`에서 정규화하고 심볼릭 링크를 따라가지 않음 |
| 렌더러 격리 | 변환기는 자체 프로세스 그룹에서 실행, 출력 크기·시간 제한(`render_process.rs`), 컨테이너가 바깥 격리층 |
| 자원 제한 | `resource_limits.rs`가 작업별 동시성과 크기 상한을 관리 |
| 회귀 검사 | `hardening_tests.rs`, `scripts/security_regression.py`, `scripts/security_scan.sh` |

감사 결과는 [PHASE8_SECURITY_AUDIT.md](../PHASE8_SECURITY_AUDIT.md)에 있습니다.
