# 프로토콜

## WebDAV

`/dav/`에서 WebDAV를 제공합니다(`webdav.rs`). 잠금(LOCK)은 opaquelocktoken을 쓰고 POSIX 파일 잠금과 연동합니다. PROPFIND 결과는 `webdav_propfind_cache.rs`가 캐시하고, 같은 요청이 동시에 오면 한 번만 계산합니다. 파일이 바뀌면 메타데이터 비교로 캐시를 무효화합니다.

설정의 "인터넷 드라이브"에서 폴더별 주소를 보고 연결용 비밀번호를 만듭니다. HTTPS로만 열립니다.

| 폴더 | 주소 |
|---|---|
| 내 파일 | `/dav/home/` |
| 팀 폴더 | `/dav/team/<폴더 id>/` |
| 공유 폴더 | `/dav/shared/` |

**비밀번호**

WebDAV와 CalDAV·CardDAV는 2단계 인증 코드를 물어볼 수 없습니다. 그래서 아래 계정은 로그인 비밀번호로 접속할 수 없고, 연결용 비밀번호만 받습니다(`auth::password_alone_allowed`).

- 인증 앱(TOTP)을 켠 계정
- "관리자 2단계 인증 필수"가 켜져 있을 때의 관리자

연결용 비밀번호를 만들려면 웹에서 본인 확인을 다시 해야 합니다. 로그인 비밀번호나 2단계 인증을 바꾸면 없어집니다.

## CalDAV·CardDAV

`/caldav/`, `/carddav/`, `/pim/principals/`에서 캘린더와 주소록을 제공합니다(`pimdav.rs`). `/.well-known/caldav`, `/.well-known/carddav`로 자동 발견이 됩니다. 웹 UI의 캘린더·연락처 페이지는 `/api/v2/pim/*`를 씁니다.

## Google 캘린더

`/api/v2/integrations/google-calendar/*`로 Google 계정을 연결해 일정을 동기화합니다(`google_calendar.rs`).

## SMB

네트워크 드라이브입니다. 관리자가 "기능"에서 켜고, 각자 설정의 "네트워크 드라이브"에서 전용 비밀번호를 만들면 Windows 탐색기나 Mac Finder에서 자기 폴더를 엽니다.

| 폴더 | 쓰기 | 읽기 |
|---|---|---|
| 자기 이름 (내 파일) | 본인 | – |
| 팀 폴더 | 쓰기·관리 권한 | 읽기 권한 |
| `shared` (공유 폴더) | 관리자 | 모두 |

공유 폴더에서 일반 사용자는 자기가 올린 파일만 고칠 수 있습니다. SMB는 누가 올렸는지 모르므로 관리자만 쓸 수 있게 했습니다. 자기에게 권한이 없는 폴더는 목록에도 나오지 않습니다.

**어떻게 동작하나**

- `rust/src/smb.rs`가 계정과 폴더 권한을 `access.json` 한 파일로 만듭니다(`worker` 서비스, 바뀌면 1초 안에). 규칙은 웹과 같은 `auth::team_access`를 씁니다.
- `deploy/samba/network_drive.py`가 `samba` 컨테이너에서 그 파일을 검사하고 Samba 설정으로 바꿉니다. 정해진 모양이 아니면 아무 폴더도 열지 않습니다. 이 컨테이너에는 데이터베이스도 키도 없습니다.
- 비밀번호를 바꾸거나, 계정을 막거나, 권한을 줄이면 이미 열린 연결도 몇 초 안에 끊깁니다.
- 비밀번호는 서버가 만든 무작위 값입니다. SMB 로그인에 쓰는 해시는 그 자체가 비밀번호와 같아서 `NAS_SECRET`으로 암호화해 저장합니다.

**네트워크**

- 사설 주소(집 안 네트워크, Tailscale 같은 VPN)에서만 듣고 응답합니다. 인터넷 주소에서 온 연결은 거부합니다. 꺼져 있으면 포트를 열지 않습니다.
- SMB 2.1 이상, 서명 필수, 손님 접속 없음.
- WS-Discovery(Windows)와 Bonjour(Mac)로 탐색기의 "네트워크"에 `SHNAS`로 나타납니다. 이름은 `NAS_SMB_NAME`으로 바꿉니다.
- `NAS_SMB_INTERFACES`에 적은 주소는 기능이 꺼져 있어도 듣습니다. `NAS_SMB_USER`·`NAS_SMB_PASSWORD`는 개인 계정이 없던 때의 계정으로, 공유 폴더만 엽니다.

**알아 둘 점**

- 지운 파일은 웹 휴지통이 아니라 그 폴더의 `#recycle`로 가고, 30일 뒤 없어집니다(`NAS_SMB_RECYCLE_DAYS`). 덮어쓴 파일의 이전 버전은 남지 않으니 스냅샷을 함께 쓰세요.
- 용량 한도를 넘으면 그 폴더는 읽기 전용이 됩니다. SMB는 파일 하나만 거절할 수 없어서, 넘긴 직후 잠깐은 더 써질 수 있습니다.
- 다른 저장소로 옮기는 중이거나 `homes`·`teams` 밖으로 옮긴 폴더는 네트워크 드라이브에 나오지 않습니다.

macOS 리소스 포크는 xattr 스트림에 저장하고(`fruit:resource = stream`, `._` 파일을 만들지 않음) netatalk 잠금 흉내는 끕니다(`fruit:locking = none`).

시험: `python3 deploy/samba/network_drive_test.py`(단위), `python3 deploy/samba/live_test.py 이미지`(실제 클라이언트로 연결).

## 동기화 API

`/api/v2/sync/*`는 동기화 클라이언트 전용입니다. [클라이언트](Clients.md)를 보세요.
