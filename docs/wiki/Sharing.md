# 공유와 게스트

관련 모듈: `shares.rs`, `editors.rs`, `federation.rs`, `security.rs`.

## 공유 링크

| 경로 | 용도 |
| --- | --- |
| `/s/{id}` | 파일·폴더 공유 페이지. 비밀번호가 있으면 `/s/{id}/unlock` |
| `/d/{token}` | 직접 다운로드 |
| `/r/{id}` | 업로드 요청. 받는 사람이 파일을 올릴 수 있음 |

공유는 `/api/v2/shares`에서 만들고 철회합니다. 수명은 기본 30분, 최대 24시간입니다(`NAS_SHARED_TTL_*`). 비밀번호를 틀리면 IP별로 실패를 세고 `NAS_SHARE_RATE_LIMIT`(기본 5회)를 넘으면 잠시 막습니다. 비밀번호를 맞히면 `NAS_SHARE_UNLOCK_TTL` 동안 유효한 쿠키를 줍니다. 공유 다운로드는 Range를 지원하고, 진행 중 전송은 하트비트로 추적해 끊긴 전송을 정리합니다.

## 게스트

게스트 계정은 공유받은 폴더 안에서만 파일을 보고, 올리고, 편집합니다. 게스트 확인 코드는 4자리이며 HMAC 검증값으로 저장합니다. 게스트 편집은 `/api/v2/files/guest-edit`가 허용 여부와 편집기 종류를 정합니다.

## 연합 공유(OCM)

다른 OCM 서버와 서버 간 공유를 합니다. 신뢰 모델은 허용 목록 방식이라 관리자가 `/api/v2/admin/federation/peers`에 상대 도메인을 등록해야만 보내고 받을 수 있습니다. 받은 공유는 `/api/v2/federation/incoming`에서 수락하고, 상대는 `/ocm/dav/{provider_id}`로 파일에 접근합니다. 자세한 내용은 [SHNAS_FEDERATION.md](../SHNAS_FEDERATION.md)에 있습니다.
