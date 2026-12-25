# 설정

shNAS의 서버 설정은 환경 변수로 정합니다. 이 쪽은 모든 `NAS_*` 값을 주제별로 모아 기본값과 뜻, 바꾸는 방법을 적습니다. 웹 화면에서 바꾸는 값은 데이터베이스에 저장되며 여기에 없습니다.

관련 코드:

| 파일 | 하는 일 |
| --- | --- |
| `.env.example` | `.env`의 본보기. 설치할 때 비밀 키를 채워 `.env`로 복사 |
| `compose.yaml` | 어떤 값이 어느 컨테이너로 가는지 정함 |
| `rust/src/config.rs` | 핵심 값을 읽고 검사 |
| `scripts/setup.py` | 접속 방식에 맞는 값을 채움 |

그 밖의 값은 그 기능을 맡은 모듈이 직접 읽습니다.

## 값이 전달되는 길

```mermaid
flowchart LR
  E[.env] --> C[compose.yaml의<br/>environment]
  O[재정의 파일] --> C
  C --> W[web]
  C --> M[maintenance-controller]
  C --> K[그 밖의 작업자]
```

컨테이너는 `compose*.yaml`의 `environment`에 이름이 적힌 값만 받습니다. `.env`에 적는 것만으로는 전달되지 않는 값이 있습니다. 그래서 아래 표에는 "바꾸는 곳"을 함께 적었습니다.

| 표시 | 뜻 |
| --- | --- |
| `.env` | `.env`를 고치고 `docker compose up -d` |
| 재정의 | 아래처럼 재정의 파일에 적어야 함 |
| 고정 | 기본 구성이 정해 둔 값. 바꿀 일이 거의 없음 |

재정의 파일은 설치 폴더에 만듭니다. 값을 읽는 서비스 아래에 적습니다.

```yaml
# compose.local.yaml
services:
  web:
    environment:
      NAS_SNAPSHOT_MAX: "50"
  maintenance-controller:
    environment:
      NAS_SNAPSHOT_MAX: "50"
```

`.env`의 `COMPOSE_FILE` 끝에 `:compose.local.yaml`을 붙이고 `docker compose up -d`를 실행합니다. `docker compose config`로 결과를 확인할 수 있습니다.

> **주의:** `.env`에는 비밀번호와 키가 있습니다. Git에 올리지 말고 소유자만 읽게(0600) 두세요.

표에서 `[1~16]`처럼 적은 것은 허용 범위입니다. 대부분은 범위를 벗어나면 가까운 끝 값으로 맞춥니다. 스냅샷과 백업의 한도는 오류를 냅니다.

## 기본

| 변수 | 기본값 | 바꾸는 곳 | 설명 |
| --- | --- | --- | --- |
| `NAS_DATA_ROOT` | `/srv/shnas-data`. `install.sh`는 설치 폴더의 `data` | `.env` | 서버에서 파일을 두는 폴더 |
| `NAS_WEB_PORT` | 8080 | `.env` | 이 컴퓨터(`127.0.0.1`)에서 여는 포트 |
| `NAS_SECRET` | 필수 | `.env` | 서버 키. 비어 있거나 `dev-secret-change-me`이면 시작을 거부 |
| `NAS_USER`, `NAS_PASSWORD` | `admin`, 없음 | `.env` | 계정이 없을 때 첫 관리자를 만듦. 설치 스크립트는 `owner`와 무작위 비밀번호를 씀 |
| `NAS_BOOTSTRAP_TOKEN` | 없음 | `.env` | 첫 관리자 생성용 토큰 |
| `COMPOSE_PROJECT_NAME` | `shnas` | `.env` | 컨테이너 묶음의 이름. `docker-helper`가 이 이름으로 자기 NAS를 구별 |
| `COMPOSE_FILE` | 설치할 때 정함 | `.env` | 함께 쓸 compose 파일 |
| `COMPOSE_PROFILES` | 설치할 때 정함 | `.env` | 설치한 [shNAS 기능](App-Center.md#shnas-기능). 직접 고치지 말고 `scripts/components.py`를 씀 |
| `NAS_COMPONENTS` | `compose.components.yaml`이 `COMPOSE_PROFILES`의 값을 넣음 | 고정 | 서버가 설치된 기능을 아는 값. 없으면 모두 설치된 것으로 봄 |
| `NAS_ROOT` | `./data`. 이미지는 `/data` | 고정 | 컨테이너 안의 파일 폴더 |
| `NAS_DB` | `<NAS_ROOT>/.shnas.db` | 고정 | SQLite 파일 |
| `NAS_STATIC` | 이미지는 `/app/web` | 고정 | 웹 화면 파일 |
| `NAS_HOST`, `NAS_PORT` | 이미지는 `0.0.0.0`, `8080` | 고정 | 컨테이너 안에서 여는 주소 |
| `NAS_SOURCE_BUILD` | `compose.build.yaml`이 `1` | 고정 | 이 컴퓨터에서 빌드한 NAS라는 표시. 웹 [업데이트](Updates.md)에 필요 |

## 접속 주소와 HTTPS

| 변수 | 기본값 | 설명 |
| --- | --- | --- |
| `NAS_PUBLIC_ORIGIN` | 없음 | 사람들이 접속하는 https 주소. 패스키와 Google 캘린더 연결이 이 주소에 묶임. 비어 있으면 둘 다 꺼짐 |
| `NAS_PASSKEY_ORIGIN`, `NAS_PASSKEY_RP_ID` | `NAS_PUBLIC_ORIGIN`과 그 호스트 | 패스키만 다른 주소에 묶을 때 |
| `NAS_PASSKEY_ANDROID_ORIGINS` | 공식 Android 앱의 서명 | 직접 만든 앱에서 패스키를 쓸 때 |
| `NAS_SITE_HOST` | 없음 | `compose.https.yaml`이 인증서를 받을 호스트 이름 |
| `NAS_SITE_KIND` | `address` | `home`이면 도메인 없이 집 안 주소로 엶. 이때 `NAS_SITE_HOST`는 `192.168.0.10` 같은 IPv4 주소 |
| `NAS_SITE_TLS` | 없음 | `tls internal`이면 공개 인증서 대신 자체 서명 인증서 사용 |
| `NAS_SITE_HSTS` | 0 | 브라우저가 https만 쓰도록 기억할 초. 공개 주소로 설치하면 31536000 |
| `NAS_HTTP_PORT`, `NAS_HTTPS_PORT` | 80, 443 | HTTPS 컨테이너가 여는 포트 |
| `NAS_APP_DOMAIN` | 없음 | 앱 센터의 앱이 `https://<앱>.NAS_APP_DOMAIN`으로 열림. `--url`로 설치하면 `apps.<NAS 주소>` |
| `NAS_APP_ISSUER` | 없음 | `internal`이면 앱 주소에도 자체 서명 인증서 사용 |
| `NAS_NETWORK_PREFIX` | 설치할 때 정함 | 컨테이너 내부 네트워크의 앞 세 자리. 신뢰할 프록시 주소가 여기서 정해짐 |
| `NAS_TRUSTED_PROXIES` | 설치할 때 정함 | 방문자 주소를 알려 줄 수 있는 프록시의 주소 |

모두 `.env`에서 바꿉니다. `./install.sh`가 알맞게 채웁니다. HTTPS는 `compose.https.yaml`의 Caddy가 맡습니다. 공통 설정은 `deploy/caddy/Caddyfile`에, 방식별 설정은 `deploy/caddy/address/site.caddy`와 `deploy/caddy/home/site.caddy`에 있습니다. 방식의 차이는 [설치](Install.md#접속-방식)에 있습니다.

### 집 안 주소

`--home`으로 설치하면 다음과 같이 동작합니다.

- 사설 주소(`192.168.x.x`, `10.x.x.x`, `172.16~31.x.x`)와 VPN 주소에서 온 접속만 받습니다. 다른 곳에서 오면 응답하지 않고 끊습니다. 공유기에서 포트를 열어도 인터넷에서는 열리지 않습니다.
- `https://shnas.local`로도 열립니다. `NAS_SMB_NAME`을 바꾸면 이 이름도 바뀝니다. 이름 찾기(mDNS)를 막는 공유기나 VPN에서는 숫자 주소를 쓰세요.
- 인증서는 NAS가 직접 만듭니다. `http://<주소>/shnas-home.crt`를 기기에 설치하면 경고가 사라집니다. 이 파일에는 비밀 키가 없습니다.
- 공유기에서 NAS의 주소를 고정하세요. 주소가 바뀌면 `.env`의 `NAS_SITE_HOST`를 고치고 `docker compose up -d`를 실행합니다.
- 패스키와 Google 캘린더 연결은 도메인이 있어야 하므로 꺼집니다. 앱 센터의 앱도 도메인이 있어야 다른 기기에서 열립니다.

### 이미 설치한 NAS에 주소 붙이기

`.env`를 이렇게 바꾸고 `docker compose up -d`를 실행합니다. `<앞자리>`는 `.env`의 `NAS_NETWORK_PREFIX` 값입니다.

```sh
COMPOSE_FILE=compose.yaml:compose.build.yaml:compose.https.yaml   # 기존 값 끝에 :compose.https.yaml 추가
NAS_PUBLIC_ORIGIN=https://nas.example.com
NAS_OFFICE_PUBLIC_URL=https://nas.example.com/office-server
NAS_SITE_HOST=nas.example.com
NAS_SITE_HSTS=31536000
NAS_TRUSTED_PROXIES=127.0.0.1,::1,<앞자리>.1,<앞자리>.129,<앞자리>.2
```

집 안 주소로 설치한 NAS를 도메인으로 바꿀 때는 `NAS_SITE_KIND`도 `address`로 바꿉니다. 호스트 서비스를 설치했으면 `sudo python3 scripts/install_host_services.py`를 다시 실행합니다.

패스키는 등록한 주소에서만 쓸 수 있습니다. 주소를 바꾸면 패스키를 다시 등록해야 합니다.

### 내 리버스 프록시

로그인 횟수 제한과 접속 기록은 방문자의 주소를 씁니다. 주소는 `NAS_TRUSTED_PROXIES`에 적힌 프록시가 보낸 요청에서만 헤더로 읽습니다.

1. `X-Forwarded-For`를 뒤에서부터 읽어, 목록에 없는 첫 주소를 방문자로 봅니다. nginx의 `$remote_addr`와 `$proxy_add_x_forwarded_for` 둘 다 쓸 수 있습니다.
2. `X-Forwarded-For`가 없거나 목록에 있는 주소뿐이면 `CF-Connecting-IP`를 씁니다.

프록시가 여러 단계면 모두 목록에 적습니다. Cloudflare 프록시(주황색 구름)를 쓰면 Cloudflare의 주소 범위도 적습니다. 빠진 단계가 있으면 그 프록시의 주소를 방문자로 봅니다.

> **주의:** 프록시는 `X-Forwarded-For`를 반드시 채워야 합니다. 채우지 않으면 방문자가 보낸 `CF-Connecting-IP`를 믿게 되어 로그인 횟수 제한을 피할 수 있습니다. 직접 관리하지 않는 주소는 목록에 넣지 마세요.

## 세션과 계정

| 변수 | 기본값 | 바꾸는 곳 | 설명 |
| --- | --- | --- | --- |
| `NAS_SESSION_TTL` | 43200초(12시간) | `.env` | 세션 유효 시간 |
| `NAS_DEVICE_TRUST_TTL` | 7776000초(90일, 최소 1일) | `.env` | 신뢰 기기 기억 기간 |
| `NAS_PASSWORD_MIN_LENGTH` | 15 | `.env` | 새 비밀번호의 최소 길이. 코드의 기본값은 8 |
| `NAS_TOTP_KEYRING` | 필수 | `.env` | 버전별 2단계 인증 암호화 키. JSON `{"1":"<base64 32바이트>"}` |
| `NAS_TOTP_ACTIVE_KEY_VERSION` | 1 | `.env` | 새 비밀을 암호화할 키 버전 |
| `NAS_PASSWORD_MAX_AGE` | 0초(끔) | 재정의 | 비밀번호를 바꿔야 하는 기간 |
| `NAS_PASSWORD_CLASSES` | 2 [1~4] | 재정의 | 비밀번호에 섞을 문자 종류의 수 |
| `NAS_PASSWORD_MAX_LENGTH` | 256 | 재정의 | 비밀번호의 최대 길이 |
| `NAS_ACCOUNT_MAX_IDLE` | 0초 | 재정의 | 정책 화면에 표시만 함. 계정을 막지는 않음 |
| `NAS_LOGIN_CONCURRENCY` | 4 [1~16] | 재정의 | 동시에 계산할 비밀번호 확인 수 |
| `NAS_SIGNUP_RATE_LIMIT`, `NAS_SIGNUP_RATE_WINDOW`, `NAS_SIGNUP_MAX_PENDING` | 10, 3600초, 50 | 재정의 | 계정 신청 횟수, 기간, 대기 한도 |
| `NAS_RESET_RATE_LIMIT`, `NAS_RESET_RATE_WINDOW`, `NAS_RESET_MAX_PENDING` | 5, 3600초, 200 | 재정의 | 비밀번호 초기화 요청의 같은 한도 |

키를 바꾸는 방법과 로그인 규칙은 [로그인과 권한](Auth-Security.md)에 있습니다.

## 용량과 보존

| 변수 | 기본값 | 바꾸는 곳 | 설명 |
| --- | --- | --- | --- |
| `NAS_MAX_UPLOAD` | 10GiB | `.env` | 파일 하나의 최대 크기 |
| `NAS_DEFAULT_QUOTA_ADMIN` | 50GiB | 재정의 | 관리자 기본 할당량 |
| `NAS_DEFAULT_QUOTA_USER` | 20GiB | 재정의 | 사용자 기본 할당량 |
| `NAS_TOTAL_QUOTA_BYTES` | 100GiB | 재정의 | 전체 할당 한도. 0이면 디스크 크기 |
| `NAS_MIN_FREE_BYTES` | 512MiB | 재정의 | 디스크에 이만큼은 남김. 모자라면 `storage-space-low` |
| `NAS_QUOTA_LEDGER_TTL` | 30 | 재정의 | 할당량 장부를 다시 검사하지 않고 쓰는 최대 초. 0이면 매번 전체 검사 |
| `NAS_USAGE_OBSERVATION_SECONDS` | 60 [10~3600] | 재정의 | 사용량을 다시 재는 간격 |
| `NAS_TRASH_TTL_DAYS` | 30 | 재정의 | 휴지통 보존 일수 |
| `NAS_VERSION_KEEP`, `NAS_VERSION_TTL_DAYS` | 10, 90 | 재정의 | 파일 버전 개수와 보존 일수 |
| `NAS_UPLOAD_PUBLISH_ATTEMPTS` | 64 | 재정의 | 업로드를 마칠 때 이름 충돌 재시도 횟수 |
| `NAS_UPLOAD_PUBLIC_BASE` | 없음 | 고정 | 업로드 전용 공개 주소. 기본 구성은 빈 값으로 고정 |
| `NAS_DEFAULT_QUOTA_BYTES` | 100GiB | `.env` | 서버 코드가 읽지 않음. 바꿔도 달라지는 것이 없음 |

휴지통과 버전의 보존은 **관리 > 보관 정책**에서 바꿉니다. 화면에서 저장한 값이 환경 변수보다 먼저입니다. 할당량은 [파일](Files-Uploads.md)을 보세요.

## 공유

| 변수 | 기본값 | 설명 |
| --- | --- | --- |
| `NAS_SHARED_TTL_DEFAULT`, `NAS_SHARED_TTL_MAX` | 1800초, 86400초 | 게스트가 공유 폴더에 올린 파일의 기본 보관 시간과, 누구나 고를 수 있는 최대 시간. 회원의 파일은 고르지 않으면 계속 보관. 공유 링크의 기한과는 다름 |
| `NAS_SHARE_UNLOCK_TTL` | 1800초(최소 60) | 비밀번호 공유를 연 뒤 유지 시간 |
| `NAS_SHARE_RATE_LIMIT` | 5 | 공유 비밀번호 실패 허용 횟수 |
| `NAS_SHARE_RATE_MAX_KEYS` | 10000 | 실패를 기억할 최대 개수 |
| `NAS_FEDERATION_DOMAIN` | `NAS_PUBLIC_ORIGIN`의 도메인 | 다른 서버와 공유할 때 알릴 도메인 |
| `NAS_FEDERATION_ALLOW_PRIVATE_PEERS`, `NAS_FEDERATION_ALLOW_PLAINTEXT_PEERS` | 끔 | `1`이면 사설 주소나 http 서버와도 공유. 믿을 수 있는 내부망에서만 |

모두 재정의 파일로 바꿉니다. 동작은 [공유와 게스트](Sharing.md)에 있습니다.

## 외부 계정

### OIDC

`NAS_OIDC_ISSUER`, `NAS_OIDC_CLIENT_ID`, `NAS_OIDC_CLIENT_SECRET`, `NAS_OIDC_REDIRECT_URI`는 전부 넣거나 전부 비워야 합니다. issuer와 redirect는 https만 됩니다. redirect 경로는 `/api/v2/oidc/callback`이어야 합니다.

| 선택값 | 기본값 | 설명 |
| --- | --- | --- |
| `NAS_OIDC_LABEL` | `Single sign-on` | 로그인 버튼의 글자. 64자까지 |
| `NAS_OIDC_AUTO_PROVISION` | `false` | 처음 온 사람의 계정을 자동으로 만듦 |
| `NAS_OIDC_REQUIRED_GROUP` | 없음 | 이 그룹에 있는 사람만 허용 |

### LDAP

`NAS_LDAP_URL`은 `ldaps://`이거나 `NAS_LDAP_STARTTLS=true`여야 합니다. 평문 연결은 거부합니다.

- 켜는 데 필요한 값은 `NAS_LDAP_DIRECTORY_ID`, `NAS_LDAP_URL`, `NAS_LDAP_BASE_DN`, `NAS_LDAP_USER_FILTER` 네 개입니다. 전부 넣거나 전부 비웁니다.
- `NAS_LDAP_USER_FILTER`에는 `{username}`이 한 번만 들어가야 합니다.
- `NAS_LDAP_BIND_DN`과 `NAS_LDAP_BIND_PASSWORD`는 함께 넣거나 함께 비웁니다.
- 속성 이름은 `NAS_LDAP_ID_ATTRIBUTE`(`entryUUID`), `NAS_LDAP_USERNAME_ATTRIBUTE`(`uid`), `NAS_LDAP_DISPLAY_NAME_ATTRIBUTE`(`displayName`), `NAS_LDAP_EMAIL_ATTRIBUTE`(`mail`), `NAS_LDAP_GROUP_ATTRIBUTE`(`memberOf`)입니다. Active Directory는 보통 `objectGUID`와 `sAMAccountName`을 씁니다.
- 선택값은 `NAS_LDAP_LABEL`, `NAS_LDAP_REQUIRED_GROUP`, `NAS_LDAP_AUTO_PROVISION`입니다.

### Google 캘린더

`NAS_GOOGLE_CALENDAR_CLIENT_ID`, `NAS_GOOGLE_CALENDAR_CLIENT_SECRET`, `NAS_GOOGLE_CALENDAR_REDIRECT_URI`를 넣으면 켜집니다. `NAS_GOOGLE_CALENDAR_SYNC_SECONDS`는 맞추는 간격입니다(300 [60~3600]). 자세한 내용은 [WebDAV와 일정](Protocols.md)에 있습니다.

외부 계정의 값은 모두 `.env`에서 바꿉니다.

## 네트워크 드라이브와 WebDAV

네트워크 드라이브(SMB)의 값은 모두 선택이며 `.env`에서 바꿉니다. 켜고 끄는 것은 관리 화면의 "기능"에서 합니다. [네트워크 드라이브](Network-Drive.md)를 보세요.

| 변수 | 기본값 | 설명 |
| --- | --- | --- |
| `NAS_SMB_INTERFACES` | 없음 | 기능이 꺼져 있어도 들을 주소. 예: `100.64.0.10/32` |
| `NAS_SMB_NAME` | `SHNAS` | 탐색기와 Finder에 보이는 이름 |
| `NAS_SMB_RECYCLE_DAYS` | 30 | 네트워크 드라이브, [NFS](NFS.md), [SFTP](SFTP.md)에서 지운 파일을 `#recycle`에 두는 날 수 |
| `NAS_SMB_USER`, `NAS_SMB_PASSWORD` | 없음 | 공유 폴더만 여는 계정 하나 |
| `NAS_SFTP_PORT` | 2222 | [SFTP](SFTP.md)가 여는 포트 |

WebDAV는 `webdav` 컨테이너가 읽습니다.

| 변수 | 기본값 | 바꾸는 곳 | 설명 |
| --- | --- | --- | --- |
| `NAS_WEBDAV_PORT` | 56535 | `.env` | 이 컴퓨터에서 여는 포트 |
| `NAS_DAV_TRUSTED_PROXIES` | 필수 | `.env` | 신뢰할 프록시의 주소 범위 |
| `NAS_DAV_PROXY_URL` | `http://webdav:8081` | `.env` | `web`이 WebDAV로 넘길 주소 |
| `NAS_DAV_MAX_BODY` | 10GiB | `.env` | 요청 하나의 최대 크기. 코드의 기본값은 1GiB |
| `NAS_DAV_FREE_RESERVE_BYTES` | 10GiB | `.env` | WebDAV로 쓸 때 남겨 둘 디스크 공간 |
| `NAS_DAV_LOCK_TTL` | 600초 [60~3600] | 재정의 | 잠금 유지 시간 |
| `NAS_DAV_AUTH_TTL` | 120초 [5~600] | 재정의 | 로그인 확인 결과를 기억하는 시간 |
| `NAS_DAV_PROPFIND_CACHE` | 켬 | 재정의 | 폴더 목록을 기억 |
| `NAS_DAV_PROPFIND_CACHE_BYTES`, `_ENTRIES`, `_WATCHES` | 64MiB, 32, 32768 | 재정의 | 목록 기억의 크기 한도 |

## 백업과 스냅샷

| 변수 | 기본값 | 바꾸는 곳 | 설명 |
| --- | --- | --- | --- |
| `NAS_BACKUP_KEK` | 필수 | `.env` | 백업 내용을 암호화하는 키(base64, 32~64바이트) |
| `NAS_BACKUP_KEYRING` | 필수 | `.env` | 백업 목록을 암호화하는 키 묶음. JSON을 base64로 감싼 값 |
| `NAS_BACKUP_KEY_VERSION` | 1 | `.env` | 새 백업 목록에 쓸 키 버전 |
| `NAS_BACKUP_DISKS` | `/mnt` | `.env` | 백업 디스크를 찾을 서버의 폴더. `compose.disks.yaml`이 필요 |
| `NAS_BACKUP_MIN_INTERVAL` | 3600초 | 재정의 | 백업 예약의 최소 간격 |
| `NAS_BACKUP_MAX_SCHEDULES` | 20 [1~10000] | 재정의 | 백업 예약의 최대 개수 |
| `NAS_RCLONE_PROCESS_TIMEOUT_SECONDS` | 600 [30~3600] | 재정의 | rclone 한 번의 제한 시간 |
| `NAS_RCLONE_MIN_INTERVAL_MS` | 500 | 고정 | rclone을 다시 부르기까지의 간격. 코드의 기본값은 2000 |
| `NAS_BACKUP_HTTP_CONNECT_TIMEOUT_SECONDS`, `NAS_BACKUP_HTTP_TIMEOUT_SECONDS` | 10 [1~30], 120 [10~240] | 재정의 | HTTPS 백업 대상의 제한 시간 |
| `NAS_BACKUP_HTTP_BEARER_ENV`, `NAS_BACKUP_HTTP_BEARER_ORIGIN` | 없음 | 재정의 | HTTPS 백업 대상의 로그인 토큰이 든 변수 이름과 그 주소 |
| `NAS_RESTORE_RETRY_SECONDS` | 60 [10~3600] | 재정의 | 멈춘 복원을 다시 시작하는 시간 |
| `NAS_BACKUP_BATCH_DIR` | `/data/.backup-batches` | 고정 | 보내기 전에 쓰는 임시 폴더 |
| `NAS_SNAPSHOT_MAX` | 20 [1~10000] | 재정의 | 폴더 하나에 둘 수 있는 스냅샷 수 |
| `NAS_SNAPSHOT_MAX_FILES` | 200000 [1~1000만] | 재정의 | 스냅샷 하나의 최대 파일 수 |
| `NAS_SNAPSHOT_MIN_INTERVAL` | 3600초 [3600~2592000] | 재정의 | 자동 스냅샷의 최소 간격 |
| `NAS_SNAPSHOT_SCHEDULE_MAX` | 10 | 재정의 | 한 사용자의 자동 스냅샷 예약 수 |

스냅샷 값은 `web`과 `maintenance-controller` 두 곳에 같게 넣습니다. `NAS_BACKUP_KEK_ENV`와 `NAS_BACKUP_KEYRING_ENV`는 키를 다른 이름의 변수에서 읽게 할 때 씁니다.

> **주의:** `NAS_BACKUP_KEK`를 바꾸면 전에 만든 백업을 새 키로 열 수 없습니다. [백업](Backup.md#키-바꾸기)을 먼저 읽으세요.

## 백신

`NAS_ANTIVIRUS_URL`은 `.env`에서 바꾸며, 백신을 설치하면 `http://clamav:3310`입니다. `NAS_CLAMAV_MEMORY`(2g)와 `NAS_CLAMAV_CPUS`(1.5)는 백신 컨테이너의 한도입니다. 아래는 재정의 파일로 바꿉니다.

| 변수 | 기본값 | 설명 |
| --- | --- | --- |
| `NAS_AV_MAX_BYTES` | 2GiB [1MiB~64GiB] | 검사할 파일의 최대 크기 |
| `NAS_AV_TIMEOUT_SECONDS` | 120 [5~3600] | 검사 하나의 제한 시간 |
| `NAS_AV_MAX_CONCURRENT` | 4 [1~32] | 동시에 하는 검사 수 |
| `NAS_AV_QUEUE_BATCH` | 512 [16~20000] | 한 번에 줄 세울 파일 수 |
| `NAS_AV_STORAGE_MAX_BYTES`, `NAS_AV_STORAGE_MAX_ARTIFACTS` | 8GiB, 20000 | 검사한 사본을 보관하는 한도 |
| `NAS_AV_QUARANTINE` | 켬 | `0`이면 감염 파일을 격리하지 않음 |

## 문서와 사진

| 변수 | 기본값 | 바꾸는 곳 | 설명 |
| --- | --- | --- | --- |
| `NAS_OFFICE_PUBLIC_URL` | 필수 | `.env` | 브라우저가 Office 편집기를 여는 주소 |
| `NAS_OFFICE_INTERNAL_URL` | `http://office` | `.env` | 서버가 편집기를 부르는 주소 |
| `NAS_OFFICE_CALLBACK_BASE` | `http://shnas-web:8080` | `.env` | 편집기가 저장할 때 부르는 주소 |
| `NAS_OFFICE_JWT_SECRET`, `NAS_DOCRENDER_SECRET` | 필수 | `.env` | 편집기, 문서 변환기와 나누는 비밀 값 |
| `NAS_OFFICE_PORT` | 56533 | `.env` | 이 컴퓨터에서 여는 편집기 포트 |
| `NAS_OFFICE_MAX_BYTES` | 1GiB | `.env` | 편집기로 열 파일의 최대 크기 |
| `NAS_OFFICE_MAX_UNCOMPRESSED`, `NAS_OFFICE_MAX_CHANGES`, `NAS_OFFICE_NGINX_MAX_SIZE` | 2GB, 1GB, 1g | `.env` | 편집기 안의 한도 |
| `NAS_OFFICE_SAVE_MAX`, `NAS_HWP_SAVE_MAX`, `NAS_TEXT_EDIT_MAX` | 512MiB, 512MiB, 4MiB | 재정의 | 저장할 문서의 최대 크기 |
| `NAS_OFFICE_GRANT_TTL`, `NAS_EDITOR_GRANT_TTL`, `NAS_GUEST_EDIT_GRANT_TTL` | 3600초, 7일, 300초 | 재정의 | 문서를 읽는 허가, 한글·텍스트 편집기의 저장 허가, 게스트 편집 허가의 유효 시간. Office의 저장 허가는 적어도 7일 |
| `NAS_OFFICE_CONVERSION_TIMEOUT` | 300초 | 재정의 | 형식 변환의 제한 시간 |
| `NAS_DOCRENDER_TIMEOUT` | 120초 | `.env` | 문서 미리보기의 제한 시간 |
| `NAS_DOCRENDER_MAX_BODY`, `NAS_DOCRENDER_PREVIEW_EDGE` | 256MiB, 1600 | `.env` | 미리보기 입력 크기와 그림의 긴 변 |
| `NAS_DOCRENDER_TEXT_MAX_PAGES`, `NAS_DOCRENDER_ARCHIVE_MAX_ENTRIES` | 100, 20000 | `.env` | 글자를 읽을 쪽 수, 압축 파일의 항목 수 |
| `NAS_DOCRENDER_OCR_PAGE_MAX_PIXELS`, `NAS_DOCRENDER_OCR_TOTAL_MAX_PIXELS` | 16777216, 268435456 | `.env` | 그림에서 글자를 읽을 때의 픽셀 한도 |
| `NAS_PDF_ENGINE_CONCURRENCY`, `NAS_PDF_ENGINE_TIMEOUT` | 2, 300초 | 재정의 | PDF 도구의 동시 작업 수와 제한 시간 |
| `NAS_TIMEZONE` | 설치할 때 이 기기의 시간대. 없으면 `UTC` | `.env` | 시간대 없이 적힌 촬영 시각을 읽는 시간대. 예: `Asia/Seoul` |
| `NAS_MEDIA_TIMEOUT` | 120초 [1~600] | 재정의 | 미리보기 하나의 제한 시간 |
| `NAS_MEDIA_INPUT_MAX_BYTES`, `NAS_MEDIA_MAX_BYTES` | 8GiB, 2GiB | 재정의 | 원본과 결과의 최대 크기 |
| `NAS_PUBLIC_CACHE_BYTES`, `_ENTRIES`, `_TTL_SECONDS` | 8GiB, 20000, 7일 | 재정의 | 공개 미리보기 보관 한도 |

[미리보기와 문서](Media-Documents.md)와 [사진과 앨범](Photos.md)에 동작이 있습니다.

## 검색과 작업자

| 변수 | 기본값 | 바꾸는 곳 | 설명 |
| --- | --- | --- | --- |
| `NAS_CATALOG_RECONCILE_INTERVAL` | 900초 [60~86400] | `.env` | 파일 목록을 다시 맞추는 간격 |
| `NAS_CATALOG_SCOPE_TTL` | 3600초 [300~86400] | `.env` | 폴더 목록을 믿는 시간. 기본 구성은 30을 넘기지만 300으로 맞춰짐 |
| `NAS_FULLTEXT_SOURCE_MAX_BYTES` | 64MiB [1~256MiB] | `.env` | 내용을 검색할 파일의 최대 크기 |
| `NAS_FULLTEXT_RESULT_MAX_BYTES` | 4MiB [64KiB~16MiB] | `.env` | 파일 하나에서 뽑을 글자의 최대 크기 |
| `NAS_FULLTEXT_QUEUE_BATCH` | 2048 [32~20000] | `.env` | 한 번에 줄 세울 파일 수 |
| `NAS_CATALOG_TEXT_LIMIT` | 65536 [4096~262144] | 재정의 | 목록 색인이 직접 읽을 글자 수 |
| `NAS_ARCHIVE_DEDUP_ENABLED` | 0 | `.env` | `1`이면 압축 파일 중복 정리를 켬 |
| `NAS_WORKER_POLL` | 30초 [1~300] | 재정의 | 예약을 확인하는 간격 |
| `NAS_WORKER_FALLBACK_POLL_MS` | 500 [50~1000] | 재정의 | 알림을 놓쳤을 때 일감을 다시 보는 간격 |
| `NAS_WORKER_HEALTH_MAX_AGE_SECONDS` | 3600. 알림 작업자는 300 [30~14400] | 재정의 | 진행이 없으면 멈춘 것으로 보는 시간 |
| `NAS_WORK_CPU_SLOTS`, `NAS_WORK_IO_SLOTS`, `NAS_WORK_MEMORY_BYTES` | 2, 4, 8GiB | 재정의 | 모든 작업자가 함께 쓰는 자원 |
| `NAS_WORK_CATALOG_QUANTUM` 등 | 1 [~8] | 재정의 | 한 번에 처리할 일의 수. `CATALOG` 자리에 `QUOTA`, `FULLTEXT`, `ANTIVIRUS`, `MEDIA`도 됨 |

자원을 나누는 방법은 [백그라운드 작업](Background-Jobs.md)에 있습니다.

### Office와 PDF의 메모리

문서 작업이 커지면 두 컨테이너의 메모리 한도를 잠시 올립니다. 모두 `.env`에서 바꿉니다.

| 변수 | 기본값 | 설명 |
| --- | --- | --- |
| `NAS_RESOURCE_OFFICE_BASE_BYTES`, `_MEDIUM_BYTES`, `_MAX_BYTES` | 2GiB, 2GiB, 12GiB | 편집기의 평소, 중간, 최대 한도 |
| `NAS_RESOURCE_PDF_BASE_BYTES`, `_MEDIUM_BYTES`, `_MAX_BYTES` | 1280MiB, 2GiB, 16GiB | PDF 도구의 한도 |
| `NAS_RESOURCE_HOST_RESERVE_BYTES` | 0 | 서버에 남길 메모리. 0이면 전체의 1/4과 1536MiB 가운데 큰 값 |
| `NAS_RESOURCE_IDLE_SECONDS` | 300 [5~3600] | 쉬면 한도를 다시 내리는 시간 |
| `NAS_RESOURCE_PRESSURE_PERCENT`, `NAS_RESOURCE_PRESSURE_STEP_BYTES` | 82, 512MiB | 한도에 가까우면 더 올리는 기준과 크기 |
| `NAS_RESOURCE_APPLY_WAIT_MS`, `NAS_RESOURCE_CONCURRENT_EXTRA_BYTES` | 4500, 256MiB | 적용을 기다리는 시간, 동시 작업마다 더할 크기 |

## 알림

| 변수 | 기본값 | 바꾸는 곳 | 설명 |
| --- | --- | --- | --- |
| `NAS_VAPID_PRIVATE_KEY`, `NAS_VAPID_SUBJECT` | `NAS_SECRET`에서 계산한 키, `NAS_PUBLIC_ORIGIN` | `.env` | 브라우저 알림에 직접 만든 키나 다른 연락처를 쓸 때만 |
| `NAS_PUSH_CA_FILE` | 없음 | `.env` | 알림 서버를 확인할 추가 인증서 |
| `NAS_NOTIFICATION_WEBHOOK_URL` | 없음 | `.env` | 웹훅 주소. 알림 설정에서 이 변수의 이름을 고름 |
| `NAS_SMTP_USERNAME`, `NAS_SMTP_PASSWORD` | 없음 | `.env` | 알림을 보낼 메일 계정. 나머지는 알림 설정에서 적음 |
| `NAS_SMTP_CA_FILE`, `NAS_SMTP_EHLO_NAME` | 없음 | 재정의(`worker`) | 메일 서버의 추가 인증서와 자기 이름 |

[알림](Notifications.md)에 설정 순서가 있습니다.

## 상태 경고의 기준

`NAS_SMART_ALLOWLIST`만 `.env`에서 바꾸고 나머지는 `web`의 재정의로 바꿉니다.

| 변수 | 기본값 | 설명 |
| --- | --- | --- |
| `NAS_STORAGE_NOTICE_PERCENT`, `_WARN_PERCENT`, `_CRITICAL_PERCENT` | 80, 90, 95 | 디스크 사용률의 세 단계 |
| `NAS_SMART_WARN_REALLOCATED`, `NAS_SMART_WARN_PENDING` | 1, 1 | 디스크의 불량 섹터 수 |
| `NAS_SMART_WARN_TEMPERATURE`, `NAS_SMART_WARN_PERCENTAGE_USED` | 55, 90 | 온도(°C)와 SSD 수명 사용률 |
| `NAS_SMART_STALE`, `NAS_STORAGE_COLLECTOR_STALE` | 1800초 | 디스크 정보를 오래된 것으로 보는 시간 |
| `NAS_POOL_AGENT_STALE` | 300초 | RAID 에이전트가 멈춘 것으로 보는 시간 |
| `NAS_OBSERVABILITY_STALE` | 900초 | 경고 수집기가 멈춘 것으로 보는 시간 |
| `NAS_DB_SLOW_MS` | 25 | 느린 데이터베이스 요청으로 세는 시간 |
| `NAS_HEALTH_DB_CHECK_TTL_MS` | 1000 [100~10000] | 데이터베이스 검사가 실패한 뒤 다시 확인하는 간격 |

## nginx 파일 전달(X-Accel)

| 변수 | 기본값 | 설명 |
| --- | --- | --- |
| `NAS_HTTP_OFFLOAD_FILES` | 0(끔) | 일반 파일 다운로드를 `X-Accel-Redirect`로 nginx에 넘김 |
| `NAS_HTTP_OFFLOAD_ARTIFACTS` | 0(끔) | 미리보기 등 파생 파일을 nginx에 넘김 |
| `NAS_HTTP_OFFLOAD_WEBDAV` | 0(끔) | WebDAV GET을 nginx에 넘김 |
| `NAS_HTTP_OFFLOAD_UID`, `NAS_HTTP_OFFLOAD_GIDS` | 33, 33 | nginx 작업자의 uid와 gid. 읽을 수 없는 파일은 앱이 직접 보냄. 비우면 확인하지 않음 |

모두 `.env`에서 바꿉니다. 세 값은 `1`, `true`, `yes`, `on`일 때만 켜집니다. `NAS_HTTP_OFFLOAD_SHARE`는 전달은 되지만 읽는 코드가 없습니다.

> **주의:** `deploy/nginx/shnas-gateway.conf`의 `/__shnas_data__/`, `/__shnas_dav_data__/` 위치가 있는 nginx 뒤에서만 켜세요. nginx 없이 켜면 다운로드가 빈 본문으로 끝납니다.

## 서버에서 직접 쓰는 정책 파일

저장소의 네이티브 작업과 폴더 옮기기는 환경 변수가 아니라 root만 고칠 수 있는 파일로 허락합니다.

| 변수 | 기본값 |
| --- | --- |
| `NAS_NATIVE_STORAGE_POLICY` | `/etc/shnas/native-storage.json` |
| `NAS_NAMESPACE_MOVE_POLICY` | `/etc/shnas/namespace-moves.json` |

내용은 [저장소](Storage.md#네이티브-스냅샷과-이름공간-이동)에 있습니다.

## 그 밖의 값

거의 바꿀 일이 없는 값입니다. 모두 재정의 파일로 바꿉니다.

| 변수 | 기본값 | 설명 |
| --- | --- | --- |
| `NAS_SCHED_LATENCY`, `NAS_SCHED_INTERACTIVE` | CPU 수. 최소 4 | 화면 요청과 미리보기의 동시 작업 수 |
| `NAS_SCHED_BACKGROUND_IO`, `NAS_SCHED_BACKGROUND_CPU`, `NAS_SCHED_MAINTENANCE` | CPU 수의 절반, CPU 수 - 1, 1 | 뒤에서 하는 일의 동시 작업 수 |
| `NAS_RENDER_THREADS`, `NAS_RENDER_MEMORY_MB` | 2 [1~8], 2048 [128~8192] | 문서 변환 프로세스 하나의 한도 |
| `NAS_RENDER_FILE_MAX_BYTES`, `NAS_RENDER_PROCESSES` | 1GiB, 256 | 변환 결과의 크기와 프로세스 수 |
| `NAS_PDF_ENGINE_MAX_SOURCE`, `NAS_PDF_ENGINE_MAX_OUTPUT`, `NAS_PDF_ENGINE_QUEUE_WAIT` | 512MiB, 1GiB, 5초 | PDF 도구의 입력, 결과, 줄 서는 시간 |
| `NAS_LIST_LEGACY_MAX_ENTRIES` | 2000 [100~20000] | 쪽을 나누지 않는 목록 API가 돌려줄 항목 수 |
| `NAS_DUPLICATE_MIN_BYTES`, `NAS_DUPLICATE_MAX_FILES` | 4096, 50000 | 중복 파일 찾기의 범위 |
| `NAS_CATALOG_DIRECTORY_TTL`, `NAS_CATALOG_DIR_BATCH` | 3초 [1~60], 128 [1~1024] | 폴더 하나의 목록을 믿는 시간과 묶음 크기 |
| `NAS_CATALOG_RECOVERY_TEXT_BYTES` | 64MiB [~256MiB] | 다시 켤 때 이어 쓸 글자의 크기 |
| `NAS_CONTROL_CACHE_TTL` | 2초 [1~30] | 관리 화면의 상태를 다시 재는 간격 |
| `NAS_DAV_PROPFIND_ARM_DELAY_MS` | 100 [~5000] | 폴더 변경 감시를 켜기 전에 기다리는 시간 |

다음은 컨테이너 구성이 정해 두는 값입니다. 바꾸면 컨테이너끼리 어긋납니다.

`NAS_DAV_HOST`, `NAS_DAV_PORT`, `NAS_DIRECT_DOWNLOAD`, `NAS_DOCKER_HELPER`, `NAS_DOCRENDER_URL`, `NAS_PDF_ENGINE_URL`, `NAS_BACKUP_DISKS_ROOT`, `NAS_MAINTENANCE_AUTHORITY`, `NAS_MEDIA_TOOL`, `NAS_MEDIA_HEIF_TOOL`, `NAS_MEDIA_ARTIFACT_ROOT`, `NAS_RCLONE_BIN`, `NAS_RCLONE_CONFIG`, `NAS_RESOURCE_LIMIT_DIR`, `NAS_RESOURCE_OFFICE_CONTAINER`, `NAS_RESOURCE_PDF_CONTAINER`, `NAS_SMB_CONTROL`, `NAS_NFS_CONTROL`, `NAS_NFS_DATA`, `NAS_NFS_PORT`, `NAS_SFTP_CONTROL`, `NAS_SFTP_STATUS`, `NAS_SFTP_KEYS`, `NAS_SFTP_RUN`, `NAS_SFTP_DATA`, `NAS_DLNA_CONTROL`, `NAS_DLNA_DATA`, `NAS_DLNA_PORT`, `NAS_DLNA_PAUSED`, `NAS_WORKER_ID`

## 알려진 한계

- `.env.example`의 `NAS_MIN_FREE_BYTES`, `NAS_LOGIN_CONCURRENCY`, `NAS_RCLONE_PROCESS_TIMEOUT_SECONDS`는 기본 구성이 컨테이너로 넘기지 않습니다. 바꾸려면 재정의 파일이 필요합니다.
- 알 수 없는 이름이나 전달되지 않는 값은 경고 없이 무시됩니다.
