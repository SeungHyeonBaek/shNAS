# 프로토콜

## WebDAV

`/dav/`에서 WebDAV를 제공합니다(`webdav.rs`). 잠금(LOCK)은 opaquelocktoken을 쓰고 POSIX 파일 잠금과 연동합니다. PROPFIND 결과는 `webdav_propfind_cache.rs`가 캐시하고, 같은 요청이 동시에 오면 한 번만 계산합니다. 파일이 바뀌면 메타데이터 비교로 캐시를 무효화합니다.

## CalDAV·CardDAV

`/caldav/`, `/carddav/`, `/pim/principals/`에서 캘린더와 주소록을 제공합니다(`pimdav.rs`). `/.well-known/caldav`, `/.well-known/carddav`로 자동 발견이 됩니다. 웹 UI의 캘린더·연락처 페이지는 `/api/v2/pim/*`를 씁니다.

## Google 캘린더

`/api/v2/integrations/google-calendar/*`로 Google 계정을 연결해 일정을 동기화합니다(`google_calendar.rs`).

## SMB

`samba` 컨테이너가 SMB 공유를 제공합니다. 공유 폴더(`shared`)만 내보내고, 인증은 `shnasadmin` 계정으로 하되 파일은 웹과 같은 UID 1000으로 씁니다. shNAS 내부 폴더(`.trash`, `.uploads` 등)와 작업 중 임시 파일은 `veto files`로 숨깁니다.

macOS 리소스 포크는 xattr 스트림에 저장하고(`fruit:resource = stream`, `._` 파일을 만들지 않음) netatalk 잠금 흉내는 끕니다(`fruit:locking = none`). 이 설정으로 4KiB 파일 업로드가 8–11% 빨라졌습니다. 측정은 [벤치마크](../benchmarks/m8-truenas-2026-10-31.md)를 보세요.

## 동기화 API

`/api/v2/sync/*`는 동기화 클라이언트 전용입니다. [클라이언트](Clients.md)를 보세요.
