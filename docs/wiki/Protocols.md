# 프로토콜

## WebDAV

`/dav/`에서 WebDAV를 제공합니다(`webdav.rs`). 잠금(LOCK)은 opaquelocktoken을 쓰고 POSIX 파일 잠금과 연동합니다. PROPFIND 결과는 `webdav_propfind_cache.rs`가 캐시하고, 같은 요청이 동시에 오면 한 번만 계산합니다. 파일이 바뀌면 메타데이터 비교로 캐시를 무효화합니다.

## CalDAV·CardDAV

`/caldav/`, `/carddav/`, `/pim/principals/`에서 캘린더와 주소록을 제공합니다(`pimdav.rs`). `/.well-known/caldav`, `/.well-known/carddav`로 자동 발견이 됩니다. 웹 UI의 캘린더·연락처 페이지는 `/api/v2/pim/*`를 씁니다.

## Google 캘린더

`/api/v2/integrations/google-calendar/*`로 Google 계정을 연결해 일정을 동기화합니다(`google_calendar.rs`).

## SMB

`samba` 컨테이너가 SMB 공유를 제공합니다.

## 동기화 API

`/api/v2/sync/*`는 동기화 클라이언트 전용입니다. [클라이언트](Clients.md)를 보세요.
