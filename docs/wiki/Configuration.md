# 설정

서버 설정은 `rust/src/config.rs`가 환경 변수에서 읽습니다. 예시는 `.env.example`에 있습니다. 비밀값은 `.env`나 비밀 저장소에만 두고 Git에 올리지 않습니다.

## 기본

| 변수 | 기본값 | 설명 |
| --- | --- | --- |
| `NAS_ROOT` | 필수 | 파일 저장 루트 |
| `NAS_DB` | 필수 | SQLite 경로 |
| `NAS_STATIC` | `/app/web` | 웹 UI 경로 |
| `NAS_HOST` / `NAS_PORT` | `0.0.0.0` / `8080` | 바인딩 주소 |
| `NAS_SECRET` | 필수 | 서버 키. 비어 있거나 `dev-secret-change-me`이면 시작을 거부 |
| `NAS_TRUSTED_PROXIES` | `127.0.0.1,::1` | 전달 헤더를 신뢰할 프록시 |
| `NAS_BOOTSTRAP_TOKEN` | 없음 | 첫 관리자 생성용 토큰 |
| `NAS_UPLOAD_PUBLIC_BASE` | 없음 | 업로드 전용 공개 주소. https, 경로·쿼리 없음만 허용 |

## 세션과 계정

| 변수 | 기본값 | 설명 |
| --- | --- | --- |
| `NAS_SESSION_TTL` | 43200초(12시간) | 세션 유효 시간 |
| `NAS_DEVICE_TRUST_TTL` | 90일(최소 1일) | 신뢰 기기 기억 기간 |
| `NAS_PASSWORD_MAX_AGE` | 0(끔) | 비밀번호 만료 |
| `NAS_TOTP_KEYRING` | 필수(2FA 사용 시) | 버전별 TOTP 암호화 키. JSON `{"1":"<base64 32바이트>"}` |
| `NAS_TOTP_ACTIVE_KEY_VERSION` | 1 | 새 비밀 암호화에 쓸 키 버전 |

## 용량과 보존

| 변수 | 기본값 | 설명 |
| --- | --- | --- |
| `NAS_MAX_UPLOAD` | 10GiB | 파일 하나의 최대 크기 |
| `NAS_DEFAULT_QUOTA_ADMIN` | 50GiB | 관리자 기본 할당량 |
| `NAS_DEFAULT_QUOTA_USER` | 20GiB | 사용자 기본 할당량 |
| `NAS_TOTAL_QUOTA_BYTES` | 100GiB | 전체 할당 한도 |
| `NAS_QUOTA_LEDGER_TTL` | 30 | 할당량 장부를 다시 검사하지 않고 쓰는 최대 초. 0이면 매번 전체 검사 |
| `NAS_TRASH_TTL_DAYS` | 30 | 휴지통 보존 일수 |
| `NAS_VERSION_KEEP` / `NAS_VERSION_TTL_DAYS` | 10 / 90 | 파일 버전 개수와 보존 일수 |
| `NAS_UPLOAD_PUBLISH_ATTEMPTS` | 64 | 업로드 완료 시 이름 충돌 재시도 횟수 |

## 공유

| 변수 | 기본값 | 설명 |
| --- | --- | --- |
| `NAS_SHARED_TTL_DEFAULT` / `NAS_SHARED_TTL_MAX` | 1800초 / 86400초 | 공유 링크 기본·최대 수명 |
| `NAS_SHARE_UNLOCK_TTL` | 1800초(최소 60) | 비밀번호 공유를 연 뒤 유지 시간 |
| `NAS_SHARE_RATE_LIMIT` | 5 | 공유 비밀번호 실패 허용 횟수 |
| `NAS_SHARE_RATE_MAX_KEYS` | 10000 | 실패 추적 키 최대 개수 |

## OIDC

`NAS_OIDC_ISSUER`, `NAS_OIDC_CLIENT_ID`, `NAS_OIDC_CLIENT_SECRET`, `NAS_OIDC_REDIRECT_URI`는 전부 넣거나 전부 비워야 합니다. issuer와 redirect는 https만 허용하고, redirect 경로는 `/api/v2/oidc/callback`이어야 합니다. 선택값은 `NAS_OIDC_LABEL`, `NAS_OIDC_AUTO_PROVISION`(기본 false), `NAS_OIDC_REQUIRED_GROUP`입니다.

## LDAP

`NAS_LDAP_URL`은 `ldaps://`이거나 `NAS_LDAP_STARTTLS=true`여야 합니다. 평문 연결은 거부합니다. 필수값은 `NAS_LDAP_BASE_DN`, `NAS_LDAP_BIND_DN`, `NAS_LDAP_BIND_PASSWORD`, `NAS_LDAP_USER_FILTER`(`{username}` 포함 필요)이고, 속성 매핑은 `NAS_LDAP_ID_ATTRIBUTE`, `NAS_LDAP_USERNAME_ATTRIBUTE`, `NAS_LDAP_DISPLAY_NAME_ATTRIBUTE`, `NAS_LDAP_EMAIL_ATTRIBUTE`, `NAS_LDAP_GROUP_ATTRIBUTE`입니다. 그 밖에 `NAS_LDAP_DIRECTORY_ID`, `NAS_LDAP_LABEL`, `NAS_LDAP_REQUIRED_GROUP`, `NAS_LDAP_AUTO_PROVISION`이 있습니다.

## nginx 파일 전달(X-Accel)

| 변수 | 기본값 | 설명 |
| --- | --- | --- |
| `NAS_HTTP_OFFLOAD_FILES` | 0(끔) | 일반 파일 다운로드를 `X-Accel-Redirect`로 nginx에 넘김 |
| `NAS_HTTP_OFFLOAD_ARTIFACTS` | 0(끔) | 미리보기 등 파생 파일을 nginx에 넘김 |
| `NAS_HTTP_OFFLOAD_WEBDAV` | 0(끔) | WebDAV GET을 nginx에 넘김 |
| `NAS_HTTP_OFFLOAD_UID` / `NAS_HTTP_OFFLOAD_GIDS` | 없음 | nginx 작업자 uid·gid. 읽을 수 없는 파일은 앱이 직접 보냄 |

세 `OFFLOAD` 값은 `1`일 때만 켜집니다. `deploy/nginx/shnas-gateway.conf`의 `/__shnas_data__/`, `/__shnas_dav_data__/` 위치가 있는 nginx 뒤에서만 켜세요. nginx 없이 켜면 다운로드가 빈 본문으로 끝납니다.

## 저장소

`NAS_ZFS_DATASET`은 ZFS 스냅샷 계획에 쓰고, `NAS_STORAGE_PRIVILEGED_EXEC=1`일 때만 호스트 측에서 btrfs·zfs 명령을 실행합니다. [저장소](Storage.md)를 보세요.

Compose 포트 변수(`NAS_WEB_PORT`, `NAS_OFFICE_PORT`, `NAS_WEBDAV_PORT`)는 `compose.yaml`에서만 씁니다.
