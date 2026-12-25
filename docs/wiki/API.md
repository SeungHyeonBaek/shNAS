# API

웹 화면, Android 앱, 동기화 프로그램이 함께 쓰는 HTTP API의 규칙과 경로를 정리한 문서입니다. 기능의 동작은 각 기능 문서에 있습니다.

> **주의:** 이 API는 shNAS의 화면과 앱을 위한 것입니다. 버전 사이의 호환을 약속하는 문서는 저장소에 없습니다.

## 관련 코드

| 파일 | 내용 |
| --- | --- |
| `rust/src/server.rs` | 라우터, 핸들러, 오류와 상태 코드의 표 |
| `rust/src/control.rs` | 라우터에 없는 `/api/v2/*`를 처리합니다. 계정, 설정, 관리자 |
| `rust/src/namespace_move_http.rs` | 공간 옮기기 경로 |
| `rust/src/auth.rs` | 인증, CSRF, 응답 형식 |
| `rust/src/security_stepup.rs` | 재확인 |

## 규칙

### 요청 하나의 검사 순서

```mermaid
flowchart TD
  A[요청] --> B{읽기 전용인데 쓰기인가}
  B -->|예| X1[503]
  B -->|아니오| C{세션이 맞는가}
  C -->|아니오| X2[401]
  C -->|예| D{CSRF 토큰이 맞는가}
  D -->|아니오| X3[403]
  D -->|예| E{역할, 게스트, 2단계 규칙}
  E -->|아니오| X4[403]
  E -->|예| F[경로와 권한 확인, 처리]
```

### 인증

| 방법 | 쓰는 곳 |
| --- | --- |
| 세션 쿠키 | 대부분의 `/api/v2/*`. HTTPS에서는 `__Host-nas_session`, 아니면 `nas_session` |
| `x-csrf-token` 헤더 | 세션으로 바꾸는 요청. 값은 로그인 응답의 `csrf`나 `nas_csrf` 쿠키에 있습니다 |
| `Authorization: Bearer` | `/api/v2/sync/*`. 동기화 토큰 |
| HTTP Basic | `/dav/`, `/caldav/`, `/carddav/`. 전용 비밀번호. [WebDAV와 일정](Protocols.md) |
| 주소 안의 토큰 | `/s/`, `/r/`, `/d/` |

쿠키에는 `HttpOnly`와 `SameSite=Strict`가 붙습니다. 스크립트가 읽어야 하는 `nas_csrf`에는 `HttpOnly`가 없습니다.

게스트는 `rust/src/auth.rs`의 `guest_may_call`에 적힌 경로만 부를 수 있습니다. 새 경로는 적지 않으면 거절됩니다. 관리자 경로는 관리자 역할이 필요하고, 관리자 2단계 인증을 요구하는 설정이면 2단계 인증이나 패스키도 있어야 합니다.

### 형식

- 요청 본문은 JSON입니다. 파일 내용은 그대로 보냅니다.
- 많은 요청이 형식 번호 `"v":1`을 요구하고 모르는 항목을 거절합니다.
- 범위는 `scope`로 고릅니다. `home`, `shared`, `team:<폴더 id>` 가운데 하나입니다.
- 경로는 범위의 맨 위에서 시작하고 앞에 `/`를 붙이지 않습니다.
- 시각은 유닉스 초입니다.
- JSON 응답에는 `request_id`가 붙습니다.
- 응답은 기본으로 `cache-control: private, no-store`입니다.

### 오류

```json
{
  "error": { "code": "destination-exists", "message": "destination-exists" },
  "request_id": "5f0c2a9be1d34477"
}
```

`code`는 소문자, 숫자, 하이픈만 씁니다. 서버의 경로나 SQL 오류가 섞이지 않게 하는 규칙이고, 맞지 않는 값은 `internal-error`로 바꿉니다. 일부 오류에는 `details`가 더 있습니다. 사람이 읽을 글은 화면이 코드에 맞춰 고릅니다.

| 상태 | 대표 코드 |
| --- | --- |
| 400 | `invalid-path`, `invalid-list-cursor`, `operation-failed` |
| 401 | `authentication-required`, `sync-token-invalid` |
| 403 | `csrf-invalid`, `forbidden`, `guest-scope-forbidden`, `admin-mfa-required`, `password-change-required`, `feature-disabled` |
| 404 | `not-found`, `upload-session-not-found` |
| 409 | `destination-exists`, `idempotency-conflict`, `upload-offset-conflict`, `sync-revision-conflict` |
| 410 | `sync-enrollment-expired` |
| 413 | `upload-too-large` |
| 423 | `namespace-move-write-barrier` |
| 429 | `upload-capacity-exceeded`, `archive-capacity-exceeded`, `guest-file-throttled` |
| 503 | `emergency-read-only`, `storage-unavailable`, `sync-catalog-building` |
| 507 | `quota-exceeded`, `folder-quota-exceeded`, `group-quota-exceeded`, `shared-quota-exceeded`, `storage-space-low` |

`operation-failed`는 표에 없는 오류를 감춘 값입니다. 원래 오류와 상태의 짝은 `rust/src/server.rs`의 `api_error`에 있습니다.

### 재확인

로그인한 세션만으로는 할 수 없는 일이 있습니다. 2단계 인증 바꾸기, 패스키 등록과 삭제, WebDAV, SMB, SFTP 비밀번호, SFTP 키, NFS 공유, TV에 폴더 보이기, 복구 파일, 저장소 작업이 그렇습니다.

1. `GET /api/v2/security/reauth/methods`로 쓸 수 있는 방법을 봅니다.
2. `POST /api/v2/security/reauth`에 `purpose`와 비밀번호나 6자리 숫자를 보냅니다. 패스키는 `/api/v2/passkeys/reauth/start`와 `finish`를 씁니다.
3. 받은 `step_up_token`을 실제 요청의 `x-shnas-step-up` 헤더나 본문에 넣습니다.

토큰은 300초 동안 한 번만 쓸 수 있고, 말한 목적에만 맞습니다. 없으면 `step-up-required`입니다. 자세한 규칙은 [로그인과 권한](Auth-Security.md)에 있습니다.

### 같은 요청을 두 번 보낼 때

| 요청 | 방법 |
| --- | --- |
| 업로드 시작 | `idempotency_key`. 같은 키와 같은 내용이면 같은 업로드를 돌려주고, 내용이 다르면 `idempotency-conflict` |
| 압축 준비 | `idempotency_key`(8~128자). 내용이 다르면 `archive-idempotency-conflict` |
| 업로드 조각 | 받은 위치를 서버가 압니다. `GET`으로 확인하고 이어서 보냅니다 |

이름 바꾸기, 이동, 삭제에는 이런 키가 없습니다. 연결이 끊겼으면 목록을 다시 읽어 확인합니다.

### 나누어 읽기

목록은 `limit`과 `cursor`로 나누어 읽습니다. 커서의 뜻은 경로마다 다르므로 받은 값을 그대로 돌려보내야 합니다.

| 경로 | 다음 커서 | 기본, 최대 | 커서의 내용 |
| --- | --- | --- | --- |
| `/api/v2/files/list?paged=1` | `next_cursor` | 300, 500 | 서명한 값 `c2.…`. 폴더, 정렬, 폴더 세대에 묶입니다 |
| `/api/v2/media/gallery` | `next_cursor` | 100, 200 | 마지막 사진의 id |
| `/api/v2/vault?paged=1` | `next_cursor` | 96, 200 | 바뀐 시각과 id |
| `/api/v2/comments`, `/api/v2/mentions` | `next_cursor`, `has_more` | 100, 200 | 순번 |
| `/api/v2/sync/changes?v=2` | `cursor`, `has_more` | 500, 1000 | 서명한 값 `sc2.…`. 사용자, 세션 세대, 폴더에 묶입니다 |

파일 목록을 읽는 사이에 폴더가 바뀌면 `invalid-list-cursor`가 옵니다. 처음부터 다시 읽으면 됩니다. 빠진 파일이나 두 번 나온 파일이 섞이지 않게 하려는 것입니다.

`paged=1`이 없으면 한 번에 모두 주지만, 2000개(`NAS_LIST_LEGACY_MAX_ENTRIES`)가 넘는 폴더에서는 `pagination-required`로 거절합니다.

검색(`/api/v2/search`)은 최대 100개, 활동 기록(`/api/v2/audit`)은 최대 500개를 한 번에 주고 커서가 없습니다.

## 경로

`[ ]` 안은 뒤에 붙는 경로입니다. 표시가 없으면 로그인이 필요합니다.

### 로그인과 계정

| 경로 | 방법 | 기능 |
| --- | --- | --- |
| `/api/v2/login` | POST | 로그인(로그인 전). `/api/login`도 같습니다 |
| `/api/v2/guest` | POST | 게스트로 들어가기(로그인 전) |
| `/api/v2/signup` | POST | 가입 요청(로그인 전) |
| `/api/v2/password-reset/requests`, `/api/v2/password-reset/redeem` | POST | 비밀번호 초기화(로그인 전) |
| `/api/v2/logout`, `/api/v2/me`, `/api/v2/capabilities` | POST, GET, GET | 나가기, 내 정보, 켜진 기능 |
| `/api/v2/me/profile`, `password`, `privacy`, `device/bind`, `sessions/revoke` | POST | 내 설정 |
| `/api/v2/me/activity` | GET | 내 활동 |
| `/api/v2/me/dav-password`, `/api/v2/me/network-drive`, `/api/v2/me/sftp` | GET, POST | WebDAV, SMB, [SFTP](SFTP.md) 비밀번호와 키 |
| `/api/v2/sessions[/{id}]`, `/api/v2/devices[/{id}]` | GET, DELETE | 세션과 기기 |
| `/api/v2/security/policy` | GET | 로그인 화면에 필요한 규칙(로그인 전) |
| `/api/v2/security/status`, `security/reauth`, `security/reauth/methods` | GET, POST, GET | 보안 상태, 재확인 |
| `/api/v2/security/totp/{enroll,confirm,cancel,disable,pending}` | POST(`pending`은 GET) | 2단계 인증 |
| `/api/v2/security/recovery/regenerate` | POST | 복구 코드 다시 만들기 |
| `/api/v2/passkeys[/{id}]` | GET, DELETE | 패스키 |
| `/api/v2/passkeys/config` | GET | 패스키가 묶인 주소. 로그인 없이 부름 |
| `/api/v2/passkeys/{register,auth,reauth}/{start,finish}` | POST | 패스키 등록, 로그인, 재확인 |
| `/api/v2/oidc/{config,start,callback,status}` | GET | 외부 계정 로그인 |
| `/api/v2/oidc/link/start` | POST | 외부 계정 연결 |
| `/api/v2/ldap/{config,status}`, `/api/v2/ldap/{login,link}` | GET, POST | 디렉터리 서버 |

### 파일

| 경로 | 방법 | 기능 |
| --- | --- | --- |
| `/api/v2/files/list` | GET | 목록. `sort`는 `name`, `modified`, `size`, `kind` |
| `/api/v2/files/{mkdir,rename,move,copy,delete}` | POST | 변경 |
| `/api/v2/files/metadata` | PATCH | 태그와 즐겨찾기 |
| `/api/v2/files/duplicates` | GET | 중복 파일 |
| `/api/v2/files/download`, `preview` | GET | 내용 |
| `/api/v2/files/download-ticket` | POST | 잠깐 쓰는 내려받기 주소 `/d/{token}` 만들기 |
| `/api/v2/files/thumbnail`, `document` | GET | 썸네일, 문서 미리보기 |
| `/api/v2/files/video-info` | GET | 동영상의 길이, 화면과 소리의 코덱 |
| `/api/v2/files/subtitles` | GET | 동영상과 이름이 같은 자막 파일의 이름 |
| `/api/v2/files/archive` | POST | 압축 |
| `/api/v2/files/extract[/{id}]` | POST, GET, DELETE | 압축 풀기, 진행 상태, 취소 |
| `/api/v2/files/archive-list`, `archive-member` | GET | 압축 파일 안 보기 |
| `/api/v2/files/archive-jobs[/{id}]` | POST, GET, DELETE | 묶어서 내려받기 준비 |
| `/api/v2/files/pdf-tool` | POST | PDF 도구 |
| `/api/v2/files/{office,hwp,text}-session` | POST | 편집 시작 |
| `/api/v2/files/{office,hwp,text}-content` | GET | 편집기가 읽는 내용 |
| `/api/v2/files/{hwp,text}-save`, `{office,hwp,text}-save-as` | POST | 저장 |
| `/api/v2/files/office-source`, `office-callback`, `office-convert-save` | GET, POST, POST | OnlyOffice 연결 |
| `/api/v2/files/office-place` | GET | 편집 중인 문서가 저장되는 파일 |
| `/api/v2/files/guest-edit` | POST | 비밀번호가 있는 게스트 파일의 편집 허가 |
| `/api/v2/trash[/{id}]`, `/api/v2/trash/restore` | GET, DELETE, POST | 휴지통 |
| `/api/v2/versions[/capture,/restore]` | GET, POST | 이전 버전 |
| `/api/v2/storage` | GET | 사용량 |

### 업로드

| 경로 | 방법 | 기능 |
| --- | --- | --- |
| `/api/v2/uploads/resumable` | GET, POST | 키로 찾기, 시작 |
| `/api/v2/uploads/resumable/{id}` | GET, PUT, DELETE | 받은 위치, 조각 보내기, 취소 |
| `/api/v2/uploads/resumable/complete` | POST | 완성 |
| `/api/v2/uploads/resumable/{id}/{approve,reject,revoke,expire}` | POST | 관리자의 처리 |
| `/api/v2/uploads/conflicts[/resolve]` | POST | 이름이 겹치는지 확인하고 정하기 |
| `/api/v2/files/upload` | PUT | 한 번에 보내기 |
| `/api/v2/upload-token` | POST | 직접 업로드용 토큰 |

조각의 크기와 헤더는 [업로드](Uploads.md)에 있습니다.

### 검색, 사진, 댓글

| 경로 | 방법 | 기능 |
| --- | --- | --- |
| `/api/v2/search`, `recent`, `tags`, `dashboard` | GET | 찾기, 최근 파일, 태그, 첫 화면 |
| `/api/v2/search/status`, `/api/v2/search/policy` | GET, GET와 POST | 색인 상태, 문자 인식 설정 |
| `/api/v2/media/gallery`, `media/months`, `media/places`, `media/map` | GET | 사진 목록, 달마다의 수, 찍은 도시, 지도에 묶은 사진 |
| `/api/v2/media/index`, `media/derivatives` | POST | 색인 요청, 썸네일을 작업으로 만들기 |
| `/api/v2/media/derivatives/{id}[/artifact]`, `media/assets/{id}` | GET | 진행 상태와 결과, 원본 |
| `/api/v2/albums[/{id}]` | GET, POST, PATCH, DELETE | 앨범 |
| `/api/v2/comments[/{id}]` | GET, POST, PATCH, DELETE | 댓글 |
| `/api/v2/mentions[/read]` | GET, POST | 언급 |

### 보안 폴더

| 경로 | 방법 | 기능 |
| --- | --- | --- |
| `/api/v2/vault[/{id}]`, `/api/v2/vault/{id}/rename` | GET, POST, DELETE | 폴더와 목록 |
| `/api/v2/vault/items`, `items/{id}` | POST, GET와 PUT와 DELETE | 항목 만들기, 읽기, 조각 보내기, 지우기 |
| `/api/v2/vault/items/{id}/{upload-status,complete,metadata,move}` | GET, POST, PATCH, POST | 이어 올리기, 이름 바꾸기, 옮기기 |
| `/api/v2/vault/items/metadata-batch` | POST | 여러 이름을 한 번에 |
| `/api/v2/vault/items/{id}/thumbnail[/claim]` | GET, PUT, POST | 암호화한 썸네일 |

### 공유

| 경로 | 방법 | 기능 |
| --- | --- | --- |
| `/api/v2/shares[/{id}]` | GET, POST, DELETE | 공유 링크 관리 |
| `/api/v2/shared/policy` | GET | 공유 공간의 만료와 게스트 설정 |
| `/s/{id}`, `/s/{id}/unlock` | GET, POST | 링크 열기, 비밀번호(로그인 전) |
| `/r/{id}` | GET, PUT | 파일 받기 페이지(로그인 전) |
| `/api/v2/groups[/members]`, `/api/v2/groups/{id}` | GET, POST, DELETE | 그룹 |
| `/api/v2/folders[/grant,/quota]`, `/api/v2/folders/{id}`, `/api/v2/directory` | GET, POST, DELETE | 공유 폴더와 초대할 사람 |
| `/api/v2/federation/{shares,incoming,invites}` | GET, POST, DELETE | 다른 서버와 공유 |
| `/api/v2/federation/incoming/{id}/list?path=`, `…/file?path=` | GET | 받은 공유의 폴더 목록과 파일 |
| `/.well-known/ocm`, `/ocm-provider`, `/ocm/shares`, `/ocm/invite-accepted`, `/ocm/dav/{provider_id}/…` | | 다른 서버가 부르는 경로 |

### 동기화

| 경로 | 방법 | 기능 |
| --- | --- | --- |
| `/api/v2/sync/capabilities`, `changes`, `download/{file_id}` | GET | 기능, 변경 목록, 내용 |
| `/api/v2/sync/rename`, `delete`, `upload/complete` | POST | 변경 |
| `/api/v2/sync/tokens[/{id}]`, `token/self` | GET, POST, DELETE | 기기 토큰 |
| `/api/v2/sync/enroll/{start,poll,ack}` | POST | 프로그램 쪽의 기기 연결 |
| `/api/v2/sync/enroll/{status,approve,deny}` | GET, POST, POST | 브라우저 쪽의 승인 |

### 캘린더와 주소록

| 경로 | 방법 | 기능 |
| --- | --- | --- |
| `/api/v2/pim/collections[/{id}]`, `pim/objects[/{id}]` | GET, POST, DELETE | 목록과 항목. 항목 만들기는 아래 두 경로로 합니다 |
| `/api/v2/pim/events`, `pim/contacts` | POST | 일정과 연락처 저장 |
| `/api/v2/integrations/google-calendar/{status,callback}`, `{connect,disconnect,sync}` | GET, POST | Google 캘린더 |
| `/.well-known/caldav`, `/.well-known/carddav`, `/caldav/`, `/carddav/`, `/pim/principals/` | DAV | 캘린더 앱용 |
| `/dav/` | DAV | 파일 WebDAV |

### 알림과 앱

| 경로 | 방법 | 기능 |
| --- | --- | --- |
| `/api/v2/notifications/config` | GET, POST | 알림 설정 |
| `/api/v2/notifications/push/{key,subscriptions}`, `push/{subscribe,unsubscribe,test}` | GET, POST | 브라우저 알림 |
| `/api/v2/apps` | GET | 켜진 기능 |
| `/api/v2/app-center/…` | GET, POST | 앱 센터. 호스트 서비스로 넘깁니다 |

### 스냅샷과 백업

| 경로 | 방법 | 기능 |
| --- | --- | --- |
| `/api/v2/snapshots[/{id}]` | GET, POST, DELETE | 스냅샷 |
| `/api/v2/snapshots/{restore,restore-path,verify,lock,schedule}`, `schedule/{id}` | POST, DELETE | 복원, 확인, 잠금, 예약 |
| `/api/v2/admin/backups[/{id}]` | GET, POST, DELETE | 백업 예약 |
| `/api/v2/admin/backups/{toggle,run,restore,drill}` | POST | 켜기, 실행, 복원, 연습 |
| `/api/v2/admin/backup-targets[/probe]` | GET, POST | 백업 위치 확인 |
| `/api/v2/admin/backup-connections[/scan,/google/start,/google/finish]`, `backup-connections/{name}` | POST, DELETE | 백업 위치 연결 |
| `/api/v2/admin/recovery-kit`, `/api/v2/admin/recovery-evidence` | POST, GET | 복구 파일, 복구 증거 |

### 관리자

| 경로 | 방법 | 기능 |
| --- | --- | --- |
| `/api/v2/admin/users[/{id}]`, `users/{id}/purge`, `users/{id}/{quota,state,sessions/revoke,totp/reset}` | GET, POST, DELETE | 사용자 |
| `/api/v2/admin/signups[/decide]`, `password-resets[/{id}/{approve,reject}]` | GET, POST | 요청 처리 |
| `/api/v2/admin/groups`, `folders`, `guest`, `shared-quota` | GET, POST | 그룹, 공유 폴더, 게스트, 용량. `guest`는 POST만 |
| `/api/v2/admin/{oidc,ldap}`, `{oidc,ldap}/links[/{user_id}]` | GET, POST, DELETE | 외부 계정 연결 |
| `/api/v2/admin/federation/peers[/{domain}]` | GET, POST, DELETE | 믿는 서버 |
| `/api/v2/admin/features`, `apps/{plan,install,state,uninstall}` | GET와 POST, POST | 기능 켜기 |
| `/api/v2/admin/links` | GET, POST | 공개 링크의 규칙과 목록, 끝내기. [공유](Sharing.md#관리자가-정하는-규칙) |
| `/api/v2/admin/components` | GET, POST | 골라서 설치하는 기능. [앱 센터](App-Center.md#shnas-기능) |
| `/api/v2/admin/nfs` | GET, POST | NFS로 공유한 폴더와 컴퓨터. [NFS](NFS.md) |
| `/api/v2/admin/dlna` | GET, POST | TV에 보이는 폴더. [TV로 보기](DLNA.md) |
| `/api/v2/admin/security/mfa-policy`, `security-advisor`, `antivirus[/rescan]`, `ransomware[/dismiss,/settings]` | GET, POST | 보안 |
| `/api/v2/admin/retention[/run]`, `integrity/repair` | GET, POST | 보관 기간, 자동 정리 여부, 지금 정리될 개수, 정리 실행 |
| `/api/v2/admin/{monitor,observability,system,usage,readiness}` | GET | 상태 |
| `/api/v2/admin/system-update` | GET, POST | 업데이트 |
| `/api/v2/admin/disks[/observe]`, `storage/preview`, `storage/pools[/…]` | GET, POST | 디스크와 RAID 풀 |
| `/api/v2/admin/storage/native[/prepare,/jobs,/snapshots]`, `native/jobs/{id}` | GET, POST | Btrfs와 ZFS |
| `/api/v2/admin/storage/moves[/prepare,/jobs]`, `moves/jobs/{id}` | GET, POST | 공간 옮기기 |
| `/api/v2/audit`, `audit.csv`, `audit/verify` | GET | 활동 기록과 봉인 확인 |

`storage/pools` 뒤에는 `add-spare`, `fail-device`, `remove-device`, `scrub`, `delete`, `grow`, `grow-preview`, `attach`, `detach`가 붙습니다.

### 상태와 페이지

| 경로 | 기능 |
| --- | --- |
| `/api/health` | 상태 확인. 로그인이 필요 없습니다. 읽기 전용이어도 200이고 `status`가 `read_only`입니다 |
| `/api/v2/info`, `/api/v2/version` | 서버 정보 |
| `/`, `/office`, `/text`, `/hwp`, `/hwp-preview` | 웹 화면과 편집기 |
| `/assets/…` | 웹 파일. `?v=`가 있으면 1년 동안 캐시합니다 |
| `/.well-known/assetlinks.json` | Android 앱과 주소의 연결 |

## 알려진 한계

- OpenAPI 같은 기계용 정의가 없습니다. 원본은 `rust/src/server.rs`의 라우터입니다.
- 라우터에 없는 `/api/v2/*`는 `rust/src/control.rs`가 문자열을 비교해 처리합니다. 그래서 라우터만 보면 일부 경로가 보이지 않습니다.
- 오래된 클라이언트를 위해 `/api/login`과 순번 방식의 동기화 변경 목록(`v=1`)이 남아 있습니다.
