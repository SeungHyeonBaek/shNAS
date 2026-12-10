# API 참조

라우트는 `rust/src/server.rs`와 각 모듈에서 등록합니다. `/api/v2/*`는 JSON을 쓰고, 변경 요청은 세션 쿠키와 CSRF 확인이 필요합니다.

## 인증

`/api/v2/login`, `/api/v2/logout`, `/api/v2/me`, `/api/v2/signup`, `/api/v2/guest`, `/api/v2/passkeys/{register,auth,reauth}/{start,finish}`, `/api/v2/oidc/{config,start,callback,status,link/start}`, `/api/v2/ldap/{config,login,link,status}`

## 파일

| 경로 | 기능 |
| --- | --- |
| `/api/v2/files/list` | 목록 |
| `/api/v2/files/{action}` | 변경 작업 |
| `/api/v2/files/upload`, `/api/v2/uploads/resumable[/{id}\|/complete]`, `/api/v2/uploads/conflicts[/resolve]` | 업로드 |
| `/api/v2/files/download`, `download-ticket`, `preview`, `thumbnail`, `document` | 내려받기와 미리보기 |
| `/api/v2/files/archive`, `archive-jobs[/{id}]`, `archive-list`, `archive-member`, `extract` | 압축 |
| `/api/v2/files/office-*`, `hwp-*`, `text-*`, `pdf-tool`, `guest-edit` | 편집 |
| `/api/v2/trash[/{id}\|/restore]`, `/api/v2/versions[/capture\|/restore]` | 휴지통과 버전 |

## 보안 폴더

`/api/v2/vault`, `/api/v2/vault/{id}[/rename]`, `/api/v2/vault/items`, `items/metadata-batch`, `items/{id}`, `items/{id}/{complete,metadata,move,thumbnail,thumbnail/claim,upload-status}`

## 공유와 연합

`/api/v2/shares[/{id}]`, `/api/v2/federation/{incoming,invites,shares}`, 공개 경로 `/s/{id}`, `/s/{id}/unlock`, `/d/{token}`, `/r/{id}`, OCM 경로 `/.well-known/ocm`, `/ocm-provider`, `/ocm/shares`, `/ocm/invite-accepted`, `/ocm/dav/{provider_id}/*`

## 미디어·검색·협업

`/api/v2/media/{gallery,index,derivatives,assets/{id}}`, `/api/v2/search`, `/api/v2/search/{status,policy}`, `/api/v2/comments[/{id}]`, `/api/v2/mentions[/read]`

## 캘린더·주소록

`/api/v2/pim/{collections,contacts,events,objects}`, `/api/v2/integrations/google-calendar/{connect,callback,status,sync,disconnect}`, DAV 경로 `/caldav/`, `/carddav/`, `/pim/principals/`

## 동기화

`/api/v2/sync/{changes,delete,rename,download/{file_id},upload/complete}`, `/api/v2/sync/tokens[/{id}]`, `/api/v2/sync/capabilities`, `/api/v2/sync/token/self`, `/api/v2/sync/enroll/{start,poll,status,approve,deny,ack}`

## 복구와 저장소

`/api/v2/snapshots[/{id}]`, `snapshots/{restore,restore-path,verify,schedule,lock}`, `/api/v2/storage`, `/api/v2/admin/storage/native[/prepare,/jobs[/{id}],/snapshots]`, `/api/v2/admin/storage/moves[/prepare,/jobs[/{id}]]`

## 관리자

`/api/v2/admin/backups[/{id}\|/run\|/toggle\|/restore\|/drill]`, `/api/v2/admin/backup-targets[/probe]`, `/api/v2/admin/federation/peers[/{domain}]`, `/api/v2/admin/{ldap,oidc}[/links/{user_id}]`, `/api/v2/admin/readiness`, `/api/v2/admin/recovery-evidence`

## 앱·연동

`/api/v2/apps`, `/api/v2/admin/apps/{plan,install,state,uninstall}`. 백신(ClamAV), 문서 편집(OnlyOffice), 미리보기 렌더러, Google Calendar 같은 서버 내장 연동의 상태와 설정입니다.

## 기타

`/api/v2/info`, `/api/v2/version`, `/api/v2/capabilities`, `/api/v2/upload-token`, `/health`, `/dav/`, `/.well-known/assetlinks.json`
