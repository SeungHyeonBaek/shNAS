# WebDAV와 일정

shNAS의 파일, 일정, 연락처를 다른 앱에서 표준 프로토콜로 여는 방법과 그 구현을 설명합니다. 파일은 WebDAV, 일정은 CalDAV, 연락처는 CardDAV를 씁니다. Google 캘린더와도 맞출 수 있습니다.

집 안에서 폴더를 여는 SMB는 [네트워크 드라이브](Network-Drive.md)에, 동기화 프로그램이 쓰는 `/api/v2/sync/*`는 [동기화](Sync.md)에 있습니다.

## 관련 코드

| 파일 | 하는 일 |
| --- | --- |
| `rust/src/webdav.rs` | WebDAV 서버와 로그인, 잠금 |
| `rust/src/webdav_propfind_cache.rs` | 폴더 목록 응답 캐시 |
| `rust/src/pimdav.rs` | CalDAV, CardDAV, 웹 캘린더와 주소록 API |
| `rust/src/google_calendar.rs` | Google 캘린더 연결과 동기화 |
| `web/internet-drive-r264.js` | 설정의 "인터넷 드라이브" |
| `web/pim-r266.js` | 웹의 캘린더와 주소록 화면 |

## 주소와 연결

예시의 `nas.example.com`을 자기 주소로 바꿉니다. 설정의 "인터넷 드라이브"에서 실제 주소를 볼 수 있습니다.

| 쓰임 | 주소 |
| --- | --- |
| 내 파일 | `https://nas.example.com/dav/home/` |
| 공유 폴더 | `https://nas.example.com/dav/shared/` |
| 팀 폴더 | `https://nas.example.com/dav/team/<폴더 id>/` |
| 캘린더, 주소록 | `https://nas.example.com` |

캘린더와 주소록 앱에는 서버 주소만 넣으면 됩니다. 앱이 `/.well-known/caldav`와 `/.well-known/carddav`로 나머지를 찾습니다.

HTTPS로만 열립니다. HTTP로 온 요청은 403으로 거절합니다. 비밀번호가 요청마다 함께 가기 때문입니다. 앞단의 역방향 프록시가 `X-Forwarded-Proto: https`를 붙여야 하고, 그 프록시의 주소가 `NAS_DAV_TRUSTED_PROXIES`에 있어야 합니다. 설정값은 [설정](Configuration.md)에 있습니다.

## 로그인

WebDAV, CalDAV, CardDAV는 HTTP Basic 인증을 씁니다. 이 방식은 2단계 인증 코드를 물어볼 수 없습니다. 그래서 아래 계정은 로그인 비밀번호로 접속할 수 없고 연결용 비밀번호만 받습니다(`auth::password_alone_allowed`).

- 인증 앱(TOTP)을 켠 계정
- "관리자 2단계 인증 필수"가 켜져 있을 때의 관리자

다른 계정은 로그인 비밀번호로도 됩니다. 앱에는 따로 만든 연결용 비밀번호를 넣는 편이 안전합니다. 게스트, 막힌 계정, 비밀번호를 바꿔야 하는 계정은 접속할 수 없습니다.

연결용 비밀번호는 다음과 같이 다룹니다.

- 설정의 "인터넷 드라이브"에서 만듭니다. 웹에서 본인 확인을 다시 해야 합니다.
- 만들 때 한 번만 보입니다. 새로 만들면 이전 것은 쓸 수 없습니다.
- 파일, 캘린더, 주소록에 같은 비밀번호를 씁니다.
- 로그인 비밀번호를 바꾸거나 2단계 인증, 패스키를 추가하거나 없애면 함께 없어집니다.
- 그만 쓰려면 같은 화면에서 직접 없앱니다.

| API | 하는 일 |
| --- | --- |
| `GET /api/v2/me/dav-password` | 상태와 폴더별 주소 |
| `POST /api/v2/me/dav-password` | 만들기, `revoke`로 없애기 |

비밀번호 확인은 일부러 느리게 만든 계산입니다. WebDAV 앱은 요청을 많이 보내므로, 맞은 결과를 메모리에 120초 동안 기억합니다(`NAS_DAV_AUTH_TTL`, 최대 512개). 비밀번호 자체가 아니라 HMAC을 기억합니다. 쓸 때마다 계정 상태가 그대로인지 확인하므로, 비밀번호를 없애거나 계정을 막으면 바로 적용됩니다.

틀린 시도의 횟수는 웹 로그인과 함께 셉니다. 넘으면 429로 답합니다. 자세한 것은 [로그인과 권한](Auth-Security.md)에 있습니다.

## WebDAV

WebDAV는 웹 서버와 다른 `webdav` 서비스에서 돕니다. 큰 파일을 주고받아도 웹 화면이 느려지지 않습니다. 앞단의 nginx가 `/dav/`를 이 서비스로 바로 보내거나, 웹 서버가 대신 전달합니다(`NAS_DAV_PROXY_URL`).

| 메서드 | 동작 |
| --- | --- |
| `OPTIONS` | 지원 기능. `DAV: 1,2` |
| `PROPFIND` | 파일 하나 또는 폴더 한 단계의 목록. 크기, 날짜, 종류, 잠금, 남은 공간 |
| `PROPPATCH` | 수정한 날짜 바꾸기, 프로그램이 파일에 붙이는 속성 저장 |
| `GET`, `HEAD` | 내려받기. 일부만 받기(Range) 가능 |
| `PUT` | 올리기와 덮어쓰기 |
| `MKCOL` | 폴더 만들기 |
| `DELETE` | 휴지통으로 |
| `MOVE`, `COPY` | 같은 공간 안에서만. 있는 파일을 덮어쓸 수 있음 |
| `LOCK`, `UNLOCK` | 쓰기 잠금. 혼자 또는 여럿이 함께 |

표준(RFC 4918)을 지키는지는 공개 시험 도구 [litmus](http://www.webdav.org/neon/litmus/)로 확인합니다. 기본, 복사와 이동, 속성, 잠금, HTTP의 시험 104개를 모두 통과합니다. CI는 이 시험과 함께 rclone, 그리고 Windows와 Finder가 보내는 요청을 매번 다시 확인합니다(`scripts/webdav_e2e.py`).

권한은 웹과 같습니다. 공유 폴더에서는 자기가 올린 파일만 바꿀 수 있고 관리자는 모두 바꿀 수 있습니다.

### 파일을 올리는 과정

```mermaid
flowchart TD
  A[PUT] --> B{권한, 잠금, 용량 확인}
  B -- 안 됨 --> X[403, 423, 507]
  B -- 됨 --> C[.uploads에 임시 파일로 받기]
  C --> D[디스크에 확실히 쓰기 fsync]
  D --> E{권한과 조건을 다시 확인}
  E -- 바뀜 --> Y[412 또는 409]
  E -- 그대로 --> F[원본과 한 번에 바꿔치기]
  F --> G[201 또는 204와 ETag]
```

- 다 받기 전에는 원래 파일을 건드리지 않습니다. 중간에 끊겨도 원본이 남습니다.
- 바꿔치기는 `RENAME_EXCHANGE`로 합니다. 밀려난 파일이 처음 확인한 그 파일인지 보고, 다른 사람이 그사이 바꿨으면 되돌립니다.
- `If-Match`와 `If-None-Match: *`를 지킵니다. 조건에 맞지 않으면 412입니다.
- 길이를 미리 알리지 않는 업로드(`Transfer-Encoding: chunked`)도 받습니다. Finder가 이렇게 보냅니다. 1GiB마다 남은 공간을 다시 확인합니다.
- 1GiB가 넘는 파일은 한 번에 하나씩 받습니다.
- `X-OC-Mtime`이 있으면 파일의 날짜를 그대로 둡니다.
- 파일의 일부만 보내는 `Content-Range`는 400으로 거절합니다. 받아들이면 파일 전체가 그 조각으로 바뀝니다.

### 덮어쓴 파일

덮어쓰기 전의 내용은 버리지 않습니다.

| 덮어쓴 것 | 남는 곳 |
| --- | --- |
| 파일을 `PUT`, `MOVE`, `COPY`로 | 이전 버전. 같은 사람이 같은 파일을 저장하면 10분에 하나 |
| 폴더, 또는 폴더 자리에 파일 | 휴지통 |

- 많은 프로그램이 새 파일을 쓴 다음 원래 이름 위로 옮겨서 저장합니다. 이때도 원래 파일의 태그, 별표, 댓글, 링크가 그대로 있습니다.
- 복사하지 않고 밀려난 파일을 그대로 이전 버전으로 씁니다. 그래서 큰 파일도 바로 끝납니다.
- 용량이 모자라면 저장을 먼저 하고 이전 버전은 남기지 않습니다. 빈 파일도 남기지 않습니다.

### 속성

- 수정한 날짜는 `getlastmodified`나 Windows의 `Win32LastModifiedTime`으로 바꿉니다. Windows가 함께 보내는 만든 날짜와 파일 속성은 받기만 하고 저장하지 않습니다.
- 다른 속성은 파일의 확장 속성 `user.shnas.dav`에 둡니다. 파일을 옮기거나 복사하거나 백업해도 따라갑니다. 파일 하나에 3,000바이트까지입니다.
- 여러 속성을 한 번에 바꾸면 모두 되거나 모두 안 됩니다.
- 남은 공간(`quota-available-bytes`)은 사용자 용량과 디스크 중 작은 쪽입니다. 아직 세지 않았으면 답에 넣지 않습니다.

### 폴더 목록 캐시

앱은 같은 폴더의 목록을 자주 묻습니다. 그래서 `PROPFIND` 응답을 메모리에 둡니다.

- 하위 폴더가 없고 보통 파일만 있는 폴더의 한 단계 목록만 둡니다.
- 캐시를 만들 때 폴더와 파일에 `inotify` 감시를 겁니다. 이름, 내용, 속성이 바뀌면 바로 버립니다. 웹이나 SMB로 바꿔도 마찬가지입니다.
- 파일이 512개 이상이면 감시를 뒤에서 걸고, 다 걸릴 때까지는 파일 정보를 비교해 확인합니다.
- 같은 요청이 동시에 오면 한 번만 계산해 나눠 줍니다.
- 잠긴 파일이 있는 폴더와 남은 공간을 묻는 요청은 캐시를 쓰지 않습니다.

| 설정 | 기본 | 범위 |
| --- | --- | --- |
| `NAS_DAV_PROPFIND_CACHE` | 켬 | |
| `NAS_DAV_PROPFIND_CACHE_BYTES` | 64MiB | 1~512MiB |
| `NAS_DAV_PROPFIND_CACHE_ENTRIES` | 폴더 32개 | 1~64 |
| `NAS_DAV_PROPFIND_CACHE_WATCHES` | 감시 32,768개 | 1,024~131,072 |

### 잠금

문서 편집기는 파일을 여는 동안 잠급니다. 잠금은 `dav_locks` 표에 두고, 토큰은 `opaquelocktoken` 형식입니다. 잠긴 파일을 토큰 없이 쓰면 423으로 답합니다. 토큰을 알아도 잠근 사람이 아니면 쓸 수 없습니다.

- 폴더를 잠그면 그 안의 모든 파일이 함께 잠깁니다. `Depth: 0`이면 폴더에 파일을 더하고 빼는 것만 막습니다.
- 바꿀 수 있는 파일만 잠글 수 있습니다. 공유 폴더와 팀 폴더 전체는 잠글 수 없고, 한 사람의 잠금은 1,000개까지입니다.
- 여럿이 함께 쓰는 잠금(`shared`)은 각자 토큰을 받습니다.
- `If` 헤더의 조건은 토큰, ETag, `Not`, 여러 주소를 모두 지원합니다. 맞지 않으면 412입니다.
- 혼자 쓰는 잠금은 운영체제의 파일 잠금도 함께 걸어 Samba 같은 서버의 다른 프로그램에서도 보입니다. 저장해서 파일이 바뀌어도 새 파일로 이어집니다.

잠금은 600초 동안 유효합니다(`NAS_DAV_LOCK_TTL`, 60~3600초). 앱이 갱신하지 않으면 풀립니다. 없는 파일을 잠그면 빈 파일을 만들고 201로 답합니다.

끝난 잠금은 있을 때만 지웁니다. 예전에는 쓰기마다 삭제문을 실행했고, SQLite의 쓰기 잠금 때문에 모든 요청이 한 줄로 섰습니다.

### 한도와 오류

| 항목 | 값 | 넘으면 |
| --- | --- | --- |
| 파일 크기 | 10GiB (`NAS_DAV_MAX_BODY`, `compose.yaml`) | 413 |
| 큰 파일을 받을 때 남길 공간 | 10GiB (`NAS_DAV_FREE_RESERVE_BYTES`) | 507 |
| 요청 XML | 64KiB (`MAX_XML`), 속성 100개 | 413, 400 |
| 폴더의 `Depth: infinity` 목록 | 받지 않음 | 403 |
| 다른 공간으로 `MOVE`, `COPY` | 받지 않음 | 502 |

값을 정하지 않으면 코드의 파일 크기 기본값은 1GiB입니다. 업데이트나 백업 때문에 읽기 전용일 때는 쓰기 요청에 503으로 답합니다.

## CalDAV와 CardDAV

일정과 연락처는 웹 서버가 직접 처리합니다. 처음 쓰면 캘린더 `personal`과 주소록 `contacts`를 만듭니다. 이 둘은 지울 수 없습니다. 각자 자기 것만 봅니다.

| 주소 | 내용 |
| --- | --- |
| `/pim/principals/<사용자 id>/` | 앱이 캘린더와 주소록의 위치를 찾는 곳 |
| `/caldav/<사용자 id>/<캘린더>/<이름>.ics` | 일정 |
| `/carddav/<사용자 id>/<주소록>/<이름>.vcf` | 연락처 |

파일 하나에 일정 하나 또는 연락처 하나가 들어갑니다. 일정은 `VEVENT`, `VTODO`, `VJOURNAL`, 연락처는 vCard 3.0과 4.0을 받습니다. 연락처에는 `UID`와 `FN`이 있어야 합니다. 같은 `UID`가 이미 있으면 409입니다.

### 바뀐 것만 받기

```mermaid
sequenceDiagram
  participant A as 앱
  participant S as shNAS
  A->>S: 처음 sync-collection
  S-->>A: 전체 목록과 sync-token (번호 12)
  Note over S: 일정 하나 추가, 하나 삭제
  A->>S: sync-collection (번호 12)
  S-->>A: 바뀐 것 둘과 새 토큰 (번호 14)
  A->>S: 바뀐 일정 받기
```

- 캘린더마다 번호(`sync_revision`)가 있고, 바뀔 때마다 하나씩 커집니다. 무엇이 바뀌었는지는 `pim_changes`에 적습니다.
- 토큰은 `urn:shnas:pim:<캘린더>:<번호>` 모양입니다. 알 수 없는 토큰이면 403이고, 앱은 처음부터 다시 받습니다.
- `getctag`도 같은 번호입니다. 앱이 이 값만 보고 바뀌었는지 알 수 있습니다.
- `ETag`는 내용의 SHA-256입니다. `If-Match`가 맞지 않으면 412로 답해, 다른 기기에서 고친 것을 덮어쓰지 않습니다.

앱에서 `PROPPATCH`로 캘린더의 이름, 설명, 색을 바꿀 수 있고 `MKCOL`로 새 캘린더와 주소록을 만들 수 있습니다.

지원하는 조회는 `calendar-query`, `calendar-multiget`, `addressbook-query`, `addressbook-multiget`, `sync-collection`입니다. 일정에 함께 들어 있는 시간대 이름(`Asia/Seoul` 등)으로 시각을 계산합니다. 기간으로 찾을 때 시간대를 알 수 없는 일정은 빠뜨리지 않고 항상 포함합니다.

| 한도 | 값 | 이름 |
| --- | --- | --- |
| 요청 XML | 1MiB | `MAX_DAV_XML` |
| 일정이나 연락처 하나 | 5MiB | `MAX_OBJECT_BYTES` |
| 한 번에 주는 결과 | 20,000개 | `MAX_REPORT_RESULTS` |
| 로그인 실패 | IP마다 분당 12번 | `AUTH_LIMIT` |

값은 `rust/src/pimdav.rs`에 있습니다. XML의 `DOCTYPE`과 `ENTITY`는 받지 않습니다.

웹의 캘린더와 주소록 화면은 같은 데이터를 `/api/v2/pim/*`로 읽고 씁니다. 웹에서 고친 것도 번호가 커지므로 앱에 전달됩니다.

| 표 | 내용 |
| --- | --- |
| `pim_collections` | 캘린더와 주소록, 현재 번호 |
| `pim_objects` | 일정과 연락처의 원문 |
| `pim_changes` | 번호마다 바뀐 항목 |

## Google 캘린더

앱 센터에서 "Google 캘린더"를 설치하고 캘린더 화면에서 계정을 연결합니다. 연결한 캘린더는 shNAS의 캘린더로 나타나고, 다른 앱에서도 CalDAV로 볼 수 있습니다. 양쪽에서 고칠 수 있고, Google에서 읽기만 되는 캘린더는 읽기 전용입니다.

관리자가 먼저 Google Cloud에서 OAuth 클라이언트를 만들어 `NAS_GOOGLE_CALENDAR_CLIENT_ID`와 `NAS_GOOGLE_CALENDAR_CLIENT_SECRET`에 넣어야 합니다. 되돌아올 주소는 `https://nas.example.com/api/v2/integrations/google-calendar/callback`입니다.

| API | 하는 일 |
| --- | --- |
| `GET …/google-calendar/status` | 연결 상태 |
| `POST …/google-calendar/connect` | 연결 시작 |
| `GET …/google-calendar/callback` | Google에서 돌아오는 곳 |
| `POST …/google-calendar/sync` | 지금 맞추기 |
| `POST …/google-calendar/disconnect` | 연결 끊기 |

앞부분은 모두 `/api/v2/integrations`입니다.

### 맞추는 순서

1. shNAS에서 고친 것을 먼저 보냅니다. 보낼 것은 `google_calendar_outbox`에 쌓여 있습니다. 실패하면 60초부터 시작해 최대 1시간까지 간격을 늘려 다시 보냅니다.
2. Google에서 바뀐 것만 받습니다. Google이 준 `syncToken`을 씁니다. 토큰이 만료되면(410) 전체를 다시 받습니다.
3. 아직 보내지 못한 변경이 있는 일정은 Google의 내용으로 덮어쓰지 않습니다.

기본은 300초마다입니다(`NAS_GOOGLE_CALENDAR_SYNC_SECONDS`, 60~3600초). 새 캘린더는 한 시간마다 찾습니다. 캘린더는 100개까지입니다.

### 권한과 토큰

- 권한은 일정 읽기와 쓰기, 캘린더 목록 읽기만 요청합니다.
- 연결은 PKCE(S256)로 하고 10분 안에 끝내야 합니다.
- 토큰은 `NAS_SECRET`에서 만든 키로 암호화해 `google_calendar_accounts`에 둡니다.
- 연결을 끊으면 Google에 토큰 취소를 요청하고, 가져온 캘린더를 shNAS에서 지웁니다. Google의 일정은 그대로입니다.

## 알려진 한계

- 서로 다른 공간 사이에서는 `MOVE`와 `COPY`를 할 수 없습니다. 앱이 내려받아 다시 올립니다.
- 공유 폴더에서는 다른 사람의 파일을 `COPY`할 수 없습니다. 내려받을 수는 있습니다.
- 캘린더와 주소록은 다른 사람과 나눌 수 없습니다.
- 반복 일정은 첫 번째 시간만 색인합니다. 기간으로 찾으면 반복 일정은 항상 결과에 넣고, 앱이 날짜를 계산합니다.
- 항목이 20,000개가 넘는 캘린더나 주소록은 전체 목록을 줄 수 없습니다.
- Google의 반복 일정은 날짜마다 따로 된 일정으로 가져옵니다.
