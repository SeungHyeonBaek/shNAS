# shNAS 현재 핸드오프 — r200

## 라이브 상태

- 운영 이미지: `shnas-rust:all-features-20260905-r200-product-pass`
  (`sha256:2579ab18950931cbe682dd28b90b14e5ec5337357645a68f36ac4c455334040b`)
- 스키마: **71**, `PRAGMA quick_check=ok`, 외래 키 위반 0건
- 웹 상태: `running / healthy`, 내부·공개 `/api/health` 정상
- 7개 shNAS 서비스는 모두 같은 r200 이미지로 실행 중이며 재시작 0회입니다.
  직전 r199 계열 컨테이너와 이미지는 중지 상태의 롤백 자산으로 보존합니다.
- 배포 전 DB/런타임 백업:
  `/home/ubuntu/shnas-deploy-backups/r200-product-pass-20260905-005502` (0600/0700)
- Google Drive 인증 복구 완료. 유효한 전체 NAS 일정 8개 최근 실행 모두 성공
- 삭제된 사용자 소유의 고아 홈 백업 일정은 `source-owner-purged`로 비활성화
- 호스트 에이전트: /usr/local/libexec/shnas/storage_pool_agent.py (타이머 30초)

## r177에서 한 것: 모바일 내비게이션·목록 스크롤 안정화

- 관리자에게 캘린더·관리 메뉴가 함께 보일 때도 하단 내비게이션을 `flex` 단일 행으로
  고정하고 6개 버튼을 동일한 폭으로 배치했습니다. 좁은 화면에서는 레이블을 안전하게
  말줄임 처리해 두 번째 행이 생기지 않습니다.
- 파일 가상화가 `window` 스크롤을 감시하므로 `.workspace`에 별도 `overflow`를 만들지
  않고 문서 스크롤을 명시했습니다. Android WebView의 세로 터치도 `pan-y`로 보장합니다.
- viewer/drawer를 닫은 뒤 WebView가 복원될 때 `body`에 남은 `viewer-open`/`drawer-open`
  잠금 클래스를 실제 표면 상태와 대조해 자동 정리합니다.
- immutable r176 캐시를 우회하도록 `web/shnas-mobile-r177.{css,js}`를 별도 자산으로
  추가했습니다. `web/index.html`이 이를 로드하고, 새 APK r46은 설치 시 WebView
  캐시도 비우므로 기존 설치와 신규 설치 모두 새 UI를 받습니다.
- 회귀 테스트: `node scripts/r177_mobile_nav_scroll_test.js` (**11/11**)

## r176에서 한 것: 웹 푸시 알림 (RFC 8291 + RFC 8292)

r175b까지 알림 채널은 webhook과 이메일 둘이었고, web_push는 DB 스키마에만 존재하고
서버 발신자가 없어 `Unconfigured("notification-channel-unsupported")`로 보고됐습니다.
이제 실제로 보냅니다. 브라우저 탭이 모두 닫혀 있어도 디스크 고장이 도달합니다.

### 왜 크레이트를 추가하지 않았나

SMTP와 같은 판단입니다. Cargo.lock에 p256 0.13.2와 hkdf 0.12.4가 이미 전이
의존성으로 고정돼 있었습니다. 그 버전을 명시 의존성으로 올려 RFC 8291 암호화와
RFC 8292 VAPID 서명을 직접 구현했습니다 (`rust/src/webpush.rs`, 695줄).

### 검증 방식 — 자체 일관성으로는 부족했습니다

처음 작성한 테스트는 왕복 검증이었고, **키 순서가 뒤집혀도 통과**합니다. 그래서
RFC 8291 원문(rfc-editor.org에서 받은 실제 문서)의 부록 A 중간값과 5절 최종
본문을 바이트 단위로 고정했습니다:

| 단계 | 고정한 값 |
|---|---|
| 공유 ECDH 비밀 | `kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs` (양방향 모두 검증) |
| PRK_key | `Snr3JMxaHVDXHWJn5wdC52WjpCtd2EIEGBykDcZW32k` |
| IKM | `S4lYMb_L0FxCeq0WhDx813KgSYqU26kOyzWUdsXYyrg` |
| CEK | `oIhVW04MRdy2XN9CiKLxTg` |
| NONCE | `4h_95klXJ5E_qnoN` |
| 최종 본문 144옥텟 | RFC 5절 값과 완전 일치 |

**정직한 기록**: 처음 커밋한 `RFC_EXPECTED` 상수는 제가 기억으로 적은 것이어서
틀렸고 테스트가 실패했습니다. 원문을 받아 대조하고 Python으로 HKDF 체인을 독립
재현해(`/tmp/r176/verify_chain.py`) 구현이 옳고 상수가 틀렸음을 확인한 뒤
교체했습니다. 구현을 테스트에 맞추지 않고 테스트를 규격에 맞췄습니다.

### 변이 테스트 7건 — 전부 검출

| 변이 | 결과 |
|---|---|
| key_info의 두 공개키 순서 뒤집기 | 검출 (3개 테스트 실패) |
| 첫 HKDF의 salt와 IKM 교환 | 검출 (2개) |
| aes128gcm 패딩 구분자 0x02 제거 | 검출 (2개) |
| 410 Gone을 Retry로 분류 | 검출 (1개) |
| salt와 ephemeral 키 고정(재사용) | 검출 (1개) |
| VAPID 서명을 raw r||s 대신 DER | 검출 (1개) |
| VAPID audience를 origin 대신 전체 URL | 검출 (1개) |

r174b와 r175b에서는 변이가 통과한 사례가 있었습니다. 이번에는 없습니다.

### 스키마 70

`notification_config`는 사용자당 1행이라 브라우저별 다중 구독을 담을 수 없습니다.
`push_subscriptions` 테이블을 신설했습니다:

- `endpoint` UNIQUE — 재구독이 자기 행을 대체합니다. 없으면 알림이 중복 전송됩니다.
- `ON DELETE CASCADE` — 사용자 퇴역 시 구독도 사라집니다. 없으면 삭제된 계정이
  계속 디스크 알림을 받습니다.
- `failures` 카운터 — 푸시 서비스 장애와 만료를 구분합니다.

### 발견해서 함께 고친 결함 2건

1. **`shares.rs`의 알림 큐 게이트가 webhook 전용이었습니다.** 조건이
   `enabled!=0 && !destination_env.is_empty()`여서, 이메일이나 푸시만 설정한
   사용자는 공유 알림 이벤트가 **큐에 들어가지도 않았습니다**. r175b에서 이메일을
   추가할 때 놓친 부분입니다. 배달 가능성 판단은 워커의 `route_for` 책임이므로
   게이트는 `enabled`만 확인하도록 고쳤습니다.
2. **UI의 web_push 채널이 webhook으로 저장됐습니다.** 폼 제출부에 전용 분기가
   없어 else로 흘렀고, `notification_dto`도 web_push를 webhook으로 되돌려
   보고해 대화상자를 다시 열면 선택이 초기화됐습니다. 양쪽 다 고쳤습니다.

### VAPID 키 설정 (운영자 작업)

SMTP는 환경변수 **이름**을 DB에 저장하는 방식이지만, VAPID는 사용자별 설정이 아닌
서버 전역 키라서 환경변수 **값**을 직접 읽습니다. DB에는 어떤 형태로도 저장하지
않으므로 DB 사본만으로는 이 서버를 사칭할 수 없습니다.

```
# 키 생성 (개인키는 stdout으로만 나옵니다)
docker run --rm shnas-rust:all-features-20260831-r176-web-push shnas push-keygen

# 그 뒤 컨테이너 환경변수로 주입
NAS_VAPID_PRIVATE_KEY=<생성된 값>
NAS_VAPID_SUBJECT=mailto:운영자@도메인
```

키가 없으면 `/api/v2/notifications/push/key`가 `configured:false`를 반환하고 UI가
"서버에 알림 키가 설정되지 않았습니다"를 보여줍니다. 조용히 실패하지 않습니다.

### API

| 메서드 | 경로 | 용도 |
|---|---|---|
| GET | `/api/v2/notifications/push/key` | VAPID 공개키 |
| GET | `/api/v2/notifications/push/subscriptions` | 자기 구독 목록 (endpoint는 반환하지 않음) |
| POST | `/api/v2/notifications/push/subscribe` | 등록 (사용자당 20개 상한) |
| POST | `/api/v2/notifications/push/unsubscribe` | 해제 (호출자 소유로 범위 제한) |
| POST | `/api/v2/notifications/push/test` | 테스트 알림을 실제 워커 큐에 투입 |

테스트 발송을 인라인이 아니라 큐로 넣은 이유: `control::post`가 동기 함수인 것도
있지만, 그보다 테스트가 실제 알림과 **같은 경로**를 지나야 의미가 있기 때문입니다.

## r174 계열 수정 결함 5건 (직전 릴리스)

1. **add-spare가 DB에 role='active'로 기록** — 스페어가 사용 용량으로 오인되어
   plan_grow 계산을 오염시켰습니다. spare로 기록하고 sync_member_roles()가 매 주기
   /proc/mdstat와 대조합니다.
2. **fault_tolerance가 스페어를 포함** — 2개 미러 + 스페어 1개를 "2개 고장까지 견딤"
   으로 보고했습니다. 이제 active 멤버만 셉니다.
3. **환경변수 기반 병렬 테스트 경합** — offload_* 5건이 std::env를 서로 덮어썼습니다.
   인자로 받는 순수 함수로 분리하고 env를 읽는 테스트는 mutex로 직렬화했습니다.
4. **새 패리티 배열 생성 직후 거짓 알림** — needs_operator_now(health, rebuild)가
   커널 진행 중이면 억제합니다.
5. **sync_pool_states가 리빌드 중인 배열을 degraded로 되돌림** — 상위 근본 원인.
   에이전트에 rebuilding 가드를 넣었습니다.


## 검증 결과 (r177; r176 기능 회귀 포함)

| 게이트 | 결과 |
|---|---|
| Rust 전체 | **459/459** (r175b 434에서 +25) |
| webpush 단위 | 14/14 (RFC 벡터 바이트 일치) |
| 변이 테스트 | 7/7 검출 |
| 보안 회귀 | pass |
| 제품 회귀 게이트 | **68/68** |
| TLS Web Push 실전 전송 | pass (VAPID + aes128gcm, 격리 push 서비스) |
| 운영 DB 마이그레이션 | pass (quick_check=ok, schema=70, users=8) |
| Android 앱 | `versionCode 46 / 0.2.44-mobile-scroll`, testDebugUnitTest·lint·assembleDebug pass |
| 모바일 내비게이션·스크롤 | **11/11** (6개 하단 버튼 단일 행, window 스크롤, stale lock 복구) |

Android debug APK: `android/app/build/outputs/apk/debug/app-debug.apk`  
SHA-256: `b264ba1b0f11ab7e76579bef39068a4ab410e21450bc60b316095e50b7703845`
공유 폴더에 최신 산출물 배치: `data/shared/shNAS-android-0.2.44-mobile-scroll.apk` 및
`data/shared/shNAS-android-latest.apk` (opc:opc, 0644)

## 알려진 flake

- 제품 회귀 게이트의 storage-reports-usage는 캐시 TTL을 기다리도록 보강해 현재 68/68로 통과
- 1차 회귀 실행에서 files/move 400이 한 번 발생했으나 재실행은 **68/68**로 통과했습니다.
  동일 증상은 기존에도 있던 일시적 테스트 재현성 이슈로 별도 추적합니다.


## 남은 격차 (우선순위)

1. **물리 디스크 1개**(/dev/sda) — 풀/스페어/알림 기능은 loop 장치로 실증했지만
   진짜 이중화는 실물 디스크가 필요합니다. **사용자 개입 필수.**
2. federation / dedupe 플래그 OFF (코드는 있으나 프로덕션 미사용)
3. iOS 앱(요청에 따라 제외), 멀티노드 HA, S3/Azure primary backend
4. sync .deb 재패키징 (.ops-backups/20260828-sync-desktop-candidate/ 에 후보 있음)
5. Btrfs / 투명 압축 — 현재 ext4, r145 후보만 증거로 남아있음

## 사용자 개입 필수

- Google Drive OAuth 재인증과 전체 NAS 백업은 완료됨. 토큰이 다시 만료되면
  `sudo rclone --config /home/ubuntu/my/shNAS/data/.shnas-rclone/rclone.conf config reconnect gdrive:`
  로 재인증
- **물리 디스크 추가** — 스토리지 풀 이중화를 실제로 누리려면 필요
- **이메일 알림을 쓰려면** 배포 환경에 SMTP 사용자 이름/비밀번호 환경 변수를 넣고
  UI에서 그 변수 이름을 지정하세요. 사내 CA를 쓰면 NAS_SMTP_CA_FILE도 설정합니다.

## 재사용 가능 테스트 자산

- /tmp/r175/smtptest/server.py — STARTTLS 테스트 SMTP 서버 (받은 메시지를 jsonl로 기록)
- /tmp/r175/smtptest/{ca.pem,leaf.pem,cert.pem,key.pem} — 2단 테스트 체인
- /tmp/r174/migration.env — 마이그레이션 preflight용 시크릿 env-file (0600)


## r190 Google Calendar 통합 (2026-09-03)

- 운영 이미지: `shnas-rust:all-features-20260902-r190-google-calendar`
- 이미지 ID: `sha256:05138056f144ad652a8e172ee0e24db1b45f65cff8f8a54547152bdc9c4a5aeb`
- `shnas` 바이너리 SHA-256: `9845244948d29909e203457caa85744b9cb708aa7d2edd438206e09ef512242c`
- DB 마이그레이션: **schema 70 -> 71**, 현재 `PRAGMA quick_check = ok`
- Google Calendar 스키마/카탈로그 생성 확인: `google_calendar_accounts` 존재, `app_catalog.id='google-calendar'` 존재
- PIM 기능 플래그: 운영에서 **enabled**
- 7개 DB 공유 shNAS 프로세스(`web`, `webdav`, maintenance, archive-dedup, catalog, media, notification worker)는 모두 r190 이미지로 교체되어 실행 중
- 공개 웹: `shnas-google-calendar-r190.css?v=20260902-r190-google-calendar`, `app.js?v=20260902-r190-google-calendar`, SW `shnas-shell-v190-google-calendar` 확인
- 내부 헬스: `status=ok`, `db_quick_check=ok`, read-only recovery 비활성
- 배포 백업 번들: `/home/ubuntu/shnas-deploy-backups/r190-google-calendar-20260903-013910`
- r190 직전 7개 컨테이너는 `*-r190-rollback-20260903-013910` 이름으로 **정지 상태 보존**. 안정성 확인 전 삭제하지 말 것.

### r190 검증 게이트

| 게이트 | 결과 |
|---|---|
| Google Calendar UI | **15/15** |
| PIM UI | **21/21** |
| 모바일 내비/스크롤 | **39/39** |
| Google backend 단위 | **4/4** |
| Google-PIM 쓰기/읽기전용/앱중지 게이트 | **pass** |
| 앱스토어 단위 | **10/10** |
| PIM backend 단위 | **6/6** |
| DB 마이그레이션 단위 | **27/27** |
| 프로덕션 이미지 내용 검증 | **pass** |
| 7개 컨테이너 런타임 설정 재현 preflight | **7/7** |

### Google Calendar 실제 계정 연결 전 남은 설정

현재 운영 DB에서 Google Calendar 앱은 카탈로그에 있지만 `not-installed` 상태이며,
운영 `shnas-web`에는 아래 OAuth 환경변수가 아직 설정되지 않았습니다.

- `NAS_GOOGLE_CLIENT_ID`
- `NAS_GOOGLE_CLIENT_SECRET`
- `NAS_GOOGLE_REDIRECT_URI`

Google Cloud OAuth Web Client의 redirect URI는 shNAS 콜백인
`https://shnas.cloud/api/v2/integrations/google-calendar/callback`을 사용합니다.
Client ID/Secret을 준비한 뒤, **Compose 재배포는 하지 말고** 현재 수동 런타임 클론 방식으로
`shnas-web` 환경만 보존 재생성하여 값을 주입한 다음 앱스토어에서 Google Calendar 앱을 설치하고
사용자별 `Google 계정 연결`을 수행합니다. Google sync loop는 자격증명이 없으면 동작하지 않습니다.


## r191 캘린더 UI 재설계 (2026-09-03)

- 운영 이미지: `shnas-rust:all-features-20260903-r191-calendar-ui`
- 이미지 ID: `sha256:1ba7c6ab6443b1ce8092aab899c961a14d599dcef05e3fd8e675e5d6e22b5f91`
- 웹 전용 오버레이. 백엔드 `shnas` SHA-256은 r190과 동일:
  `9845244948d29909e203457caa85744b9cb708aa7d2edd438206e09ef512242c`
- DB/schema 변경 없음. r190 schema 71을 그대로 사용.
- 디자인 참고 방향: Google Calendar의 `Today + 이전/다음 + 현재 월` 중심 탐색,
  Notion Calendar의 연결된 캘린더 소스 컨텍스트, Apple Calendar 모바일의
  컴팩트 월 보기 + 선택 날짜 상세 목록. 제품 UI를 복제하지 않고 shNAS의 검정 테두리,
  라임 강조, 작은 정보 밀도와 기존 토큰에 맞게 재구성.

### r191 캘린더 구조

- 상단: `새 일정` / 새로고침을 primary action으로 분리.
- command bar: `오늘`, 이전/다음, 현재 월, 달력 소스 선택 및 소스 색/Google·shNAS/읽기전용 상태.
- 데스크톱: 7x6 월 그리드 + 우측 sticky `선택한 날짜` 패널.
- 날짜 클릭은 일정 생성이 아니라 날짜 선택. 별도 `+` 또는 `새 일정`에서 선택 날짜로 생성.
- 날짜 셀은 데스크톱에서 최대 3개 일정 chip + `외 N개`.
- 모바일: 7열 월 형태를 유지하되 셀 안 긴 제목은 숨기고 일정 점/개수로 축약,
  선택 날짜의 실제 일정은 달력 아래 상세 패널에 표시.
- 오늘 날짜와 선택 날짜를 별도 상태로 표현.
- Arrow key/Home/End 날짜 키보드 이동과 roving tabindex 지원.
- 320px에서도 `오늘`, 이전/다음, 새 일정, 새로고침, 달력 select의 주요 조작부를 48px로 유지.
- dark / Persona4 / reduced-motion 회귀 검증 포함.

### r191 검증

| 게이트 | 결과 |
|---|---|
| r191 캘린더 전용 브라우저 테스트 | **23/23** |
| PIM UI | **21/21** |
| Google Calendar UI | **15/15** |
| 모바일 내비/스크롤 | **39/39** |
| ONLYOFFICE 제목 UI | **12/12** |
| r191 이미지 백엔드 SHA 동일 | **pass** |
| shnas-web 런타임 사전복제 | **pass** |
| 공개 r191 CSS/app/SW | **pass** |
| 내부/공개 health | **ok** |

### r191 배포 / 롤백

- 배포 번들: `/home/ubuntu/shnas-deploy-backups/r191-calendar-ui-20260903-124806`
- 직전 r190 웹 롤백 컨테이너:
  `shnas-web-r190-calendar-ui-rollback-20260903-124806`
- r190 롤백 컨테이너는 안정성 확인 전 삭제하지 말 것.
- 공개 immutable 자산:
  `shnas-calendar-r191.css?v=20260903-r191-calendar-ui`
  (첫 공개 확인 시 Cloudflare `MISS`, HTTP 200, 1년 immutable)
- 서비스워커: `shnas-shell-v191-calendar-ui`

## r196~r198 게스트 업로드·파일 작업·전체 감사 (2026-09-04)

### 현재 운영 상태

- 웹 이미지: `shnas-rust:all-features-20260904-r198-full-audit-2`
- 이미지 ID: `sha256:c384f2ddf343b39e377d863503ec4c013abaf53fb3973603a00e8771c47c583f`
- 웹 컨테이너 ID: `133407521c4fb3c5911bb1da903acfee023ff734b7ce81d907bdb045a55f9061`
- 상태: `running / healthy`, loopback `127.0.0.1:56534 -> 8080`
- DB: schema 71, `PRAGMA quick_check=ok`, 외래 키 위반 0건
- 런타임 보호: read-only rootfs, 모든 capability 제거, `no-new-privileges`,
  `unless-stopped`, healthcheck 및 로그 회전 적용
- 전체 소스 백업: `/home/ubuntu/shnas-deploy-backups/r198-system-hardening-20260904-full-audit`
- 웹 롤백: `shnas-web-r198-rollback-20260904`, `shnas-web-r197-rollback-20260904`

### 사용자 문제 수정

- 게스트가 일반/재개 업로드 토큰을 사용할 수 있게 하고, 폴더 업로드 시 최상위
  폴더마다 비밀번호를 한 번만 입력해 내부 모든 파일에 같은 4자리 비밀번호를 적용합니다.
  `webkitRelativePath`를 그대로 사용하므로 하위 폴더 구조도 보존됩니다.
- 게스트 폴더 삭제는 내부 파일 전체를 먼저 검증한 뒤 원자적으로 처리합니다. 비밀번호가
  없거나 틀리면 아무 파일도 지우지 않으며 raw 오류 코드는 한국어/영어 문구로 표시합니다.
- 일반 폴더 행의 더보기 메뉴에 `다운로드`를 추가해 서버에서 ZIP으로 묶어 한 번에 받습니다.
- 작은 파일은 최대 6개 슬롯을 사용하고 대용량/병렬 전송은 2슬롯을 사용하도록 조정해
  다수의 작은 파일 업로드 처리량을 높이면서 대용량 전송 과부하는 막았습니다.
- 모바일 업로드 FAB를 48x48px로 고정하고 데스크톱에서는 숨겼습니다. 행 메뉴와 주요
  모바일 조작부는 44px 이상, safe-area 여백, 키보드 방향키/Escape 및 포커스 복원을 적용했습니다.
- 서비스워커는 r198 셸과 `/`, `/office`, `/text`, `/hwp` 오프라인 진입을 캐시하며 API 응답은
  캐시하지 않습니다. ZIP 읽기/추출/생성에는 `O_NOFOLLOW`와 inode/device/size 재검증을 적용했습니다.

### 검증 결과

| 게이트 | 결과 |
|---|---|
| 게스트 폴더 업로드 UI | 10/10 |
| 게스트 파일 작업 UI | 34/34 |
| 모바일 내비/레이아웃 | 52/52 |
| Office/PIM/Google/Calendar UI | 89/89 |
| UI·정적 검사 합계 | 185/185, JS 문법 및 `git diff --check` 통과 |
| 게스트/업로드 복구/아카이브 Rust 관련 테스트 | 고유 19/19 |
| 실서비스 게스트 중첩 업로드·ZIP·비밀번호 삭제 | 8/8, 테스트 폴더 0개 잔존 |
| 실제 서비스워커 스트리밍 | 1MiB·8MiB 각각 38/38 |
| 첫 방문 서비스워커 제어 게이트 | 6/6 |
| 공개 경로 및 health | `/`, `/office`, `/text`, `/hwp`, `/api/health` HTTP 200 |

### 감사 중 추가 정리

- `Cargo.lock`의 shNAS 직접 의존성 목록을 `Cargo.toml`과 동기화해 `--locked` 빌드의
  재현성을 복구했습니다.
- 서비스워커 브라우저 하네스가 확장자 없는 오프라인 경로를 실제 서버처럼 제공하도록
  맞췄고, r154 하네스는 동적 포트/고유 프로필/신호 정리를 사용해 Chromium 고아 프로세스를
  남기지 않습니다.

### 코드 외 남은 운영 항목

- Google Drive 재인증 후 시스템 1·볼트 1·홈 5·공유 1, 총 8개 유효 일정의 최근
  실행이 모두 `succeeded`임을 확인했습니다.
- 실제 블록 디스크는 `/dev/sda` 200GB 한 개입니다. 로컬 스냅샷은 빠른 복구에는 유용하지만
  디스크 자체 고장에는 대비하지 못하므로 두 번째 물리 디스크 또는 복구된 오프사이트 백업이 필요합니다.

## r199 백업 소유자 정합성 및 Oracle 용량 정리 (2026-09-04)

- 삭제된 사용자에 연결된 홈 백업은 다시 활성화하거나 즉시 실행할 수 없도록 서버에서
  `backup-source-owner-unavailable`로 거부합니다. UI의 전체 NAS 실행 대상에서도 제외하고
  `source-owner-purged` 상태를 명확히 표시합니다.
- `app.js`, HTML 자산 토큰과 서비스워커 셸 키를 r199로 함께 갱신해 기존 브라우저가
  r198 UI를 계속 사용하는 캐시 정체를 막았습니다.
- 기존 고아 일정 `3d624879-4bd7-4d7d-8949-3e9e82aa9413`은 트랜잭션으로 비활성화하고
  `backup.schedule.reconciled` 감사 기록을 남겼습니다.
- r199 정적 회귀 7/7, Rust 회귀 1/1, 기존 UI·백엔드·실서비스 게스트 E2E 게이트를 통과했습니다.
- 정리 대상은 열린 파일 참조와 컨테이너 연결 여부를 확인한 뒤 삭제했습니다: shNAS 임시
  테스트 산출물, 분리된 Cargo 볼륨 4개, 실패 테스트 컨테이너 4개, Rust `target`, QEMU
  코어 덤프, 미완성 Gradle 다운로드, 비활성 Snap 4개, apt 캐시, 오래된 systemd 저널,
  배포 후 불필요한 r199 builder 이미지.
- 루트 디스크 사용량은 178GB/193GB(92%, 여유 16GB)에서
  156GB/193GB(81%, 여유 38GB)로 감소했습니다. 사용자 데이터, ProjectVOID 자료,
  활성 이미지, r196~r199 롤백은 보존했습니다.

## r200 제품 안정화·게스트 셸·볼트 이동·모바일 잠금 (2026-09-05)

### 현재 운영 상태

- 모든 Rust 서비스(`web`, `webdav`, `worker`, `media-worker`, `catalog-worker`,
  `archive-dedup-worker`, `maintenance-controller`)를
  `shnas-rust:all-features-20260905-r200-product-pass`로 교체했습니다.
- 최종 이미지 ID: `sha256:2579ab18950931cbe682dd28b90b14e5ec5337357645a68f36ac4c455334040b`.
  웹 컨테이너는 `healthy`, 재시작 0회이며 이전 r199 실행 컨테이너는 모두 중지한
  상태로 롤백용 보존 중입니다.
- 배포 직전 백업: `/home/ubuntu/shnas-deploy-backups/r200-product-pass-20260905-005502`.
  DB는 schema 71, `PRAGMA quick_check=ok`, 외래 키 위반 0건, 사용자 7명입니다.
- `/api/health` 및 공개 경로(`/`, `/office`, `/text`, `/hwp`, `/hwp-preview`)가 HTTP 200으로
  응답하고, 서비스워커·CSS·앱 자산 토큰은 최종 `r200-product-pass-5`로 일치합니다.
  dangling 이미지 정리 후 루트 디스크는 146GB/193GB 사용, 약 47GB 여유(76%)입니다.

### 제품 안정화 변경

- 게스트는 로그인 없이 `/shared`만 사용하고, 게스트 셸에는 보관함 외 메뉴·검색·갤러리·
  관리 조작을 표시하지 않습니다. 게스트 업로드는 최상위 폴더 비밀번호 하나를 내부 파일
  전체에 재사용하며, 삭제·이름 변경도 동일한 비밀번호 헤더를 사용합니다.
- 최종 감사에서 자동 게스트 함수명 불일치와 설정 화면 직접 라우팅을 차단했습니다. 일반·
  Persona4 게스트 화면의 상단 검색, 보기 전환, 빈 화면 새 폴더 동작도 제거했습니다.
- 보안 볼트의 파일 이동은 교차 폴더에서도 서버 원자 rename/트랜잭션으로 처리하고,
  실패 시 파일과 메타데이터를 함께 되돌립니다.
- 캘린더/주소록 요청은 이전 요청을 취소하고 stale 응답을 무시하며, Google Calendar
  OAuth 리다이렉트·토큰 회전 저장·다중 페이지 목록을 보강했습니다.
- 미디어/문서 뷰어와 캘린더·주소록 UI를 반응형 제품 스타일로 정리했습니다. Office/Text/
  HWP/HWP 미리보기 독립 페이지에도 같은 제품 CSS를 명시하고 서비스워커 캐시 키를 함께
  갱신했습니다. Android 앱은 생체/기기 자격 증명 잠금(30초 백그라운드 타임아웃)을 추가했습니다.

### 검증

- 최종 이미지에 대해 마이그레이션 preflight 2/2 및 staged release gate 통과. 자동 이미지
  롤백 안전, schema 변경 없음, 격리 후보 health 정상입니다.
- 게스트 중첩 폴더 업로드·동일 비밀번호 삭제 실서비스 스모크: 통과. 공개 프록시에서도
  비밀번호 없음/오답은 403, 정답 삭제는 200이며 잔여 테스트 파일·자격정보는 0개입니다.
- 쿠키 없는 실제 Chromium 검증: 로그인 없이 guest 생성, Shared 선택, 보관함만 표시,
  검색·갤러리 숨김, 설정 직접 접근 차단, JavaScript 예외 0으로 통과했습니다.
- UI/정적 회귀(업로드·PIM·캘린더·게스트 셸·뷰어·모바일) 및 JS 문법, Compose 설정,
  `git diff --check`: 모두 통과했습니다. 게스트 파일 작업 회귀는 39개 검사를 통과했습니다.
- 로컬 loopback health keep-alive 스모크(200 요청·동시 8): 200/200 성공,
  p50 1.50ms, p95 4.72ms, 약 2,476 요청/초를 기록했습니다. 파일 전송 속도는
  네트워크·클라이언트·디스크 조건에 따라 별도 측정해야 합니다.
- Android는 Oracle ARM에서 `compileDebugJavaWithJavac`를 통과했고, x86_64 빌드 환경에서
  `testDebugUnitTest`, `lintDebug`, `assembleDebug`, `assembleRelease`까지 모두 통과했습니다.
  린트는 **0 errors / 26 warnings**이며, 설치 가능한 debug APK는 ZIP 무결성과 APK Signature
  Scheme v2 서명을 검증했습니다. API 28 미만의 Passkey 호출 차단, 전용 업로드 JobScheduler와
  WorkManager ID 범위 분리, WorkManager 초기화 중복 방지도 함께 반영했습니다.
- Android 산출물은 `dist/android/`에 있습니다.
  - `shNAS-0.2.46-product-pass-debug.apk` (설치 가능, SHA-256
    `6ada7d9fb5fec1898b5d464e1859b6eae73aec699e7d2d1029fc06b658da2974`)
  - `shNAS-0.2.46-product-pass-release-unsigned.apk` (운영 키 서명 전 배포 금지, SHA-256
    `b51ee77236ae5ab371cd04ab35bf5af84683eefc48c61f05d68b6b44a54fa2bd`)
  - `SHA256SUMS`, `lint-results-debug.html`, `README.md`
- 사용자가 받을 설치본은 `data/shared/shNAS-android-0.2.46-product-pass.apk`와
  `data/shared/shNAS-android-latest.apk`에 배치했습니다. 두 이름은 같은 inode를 공유해
  중복 용량을 쓰지 않으며 소유권 `opc:opc`, 권한 0644, SHA-256은 debug APK와 같습니다.
- 아키텍처 린트의 유일한 기존 기준선 경고는 직접 DB open 수(554)가 현재 ceiling(431)을
  초과하는 항목이며, 이번 릴리스에서 새로 증가한 항목은 아닙니다.
- 불필요한 dangling Docker 이미지/중간 레이어만 정리해 580.2MB를 추가 회수했습니다.
  사용자 데이터, 배포 백업, 활성 이미지, r199 롤백 컨테이너는 보존했습니다.

### 외부 설정 또는 후속 하드닝이 필요한 항목

- Google Calendar 코드는 준비됐지만 운영 컨테이너에 `NAS_GOOGLE_CLIENT_ID`,
  `NAS_GOOGLE_CLIENT_SECRET`, `NAS_GOOGLE_REDIRECT_URI`가 없고 연결 계정도 0개입니다.
  Google Cloud OAuth Web Client 자격 증명을 안전하게 주입해야 실제 계정 연결이 완료됩니다.
- Android 운영 배포본은 기존 production signing keystore가 필요합니다. 현재 debug APK는
  설치·시험용이고 release APK는 의도적으로 미서명 상태입니다.
- 보안 볼트 이동은 일반 실패 시 파일/DB를 함께 롤백하지만, 전원 차단까지 포함한 엄격한
  crash consistency를 위해서는 디렉터리 fsync와 복구 저널을 추가하는 후속 하드닝이 필요합니다.

## r201~r202 볼트·갤러리·플레이어·익명 공유 최종 안정화 (2026-09-05)

### 현재 운영 상태

- 일곱 Rust 서비스는 모두
  `shnas-rust:all-features-20260905-r202-guest-download-ticket`을 사용합니다.
- 이미지 ID는
  `sha256:e55e1b729b2cec75ecfce6054098a6bfab01af138268bf328875ba885a80536d`,
  `/usr/local/bin/shnas` SHA-256은
  `fc2c047704e7e22149c5b9c942d675443cd704390cf29d5a13df1a21f7ec0a0a`입니다.
- `shnas-web`은 healthy이고 전체 일곱 서비스가 running/restart 0입니다. DB는 schema 71,
  사용자 7명, `PRAGMA quick_check=ok`, 외래 키 위반 0건입니다.
- r202 배포 전 백업은
  `/home/ubuntu/shnas-deploy-backups/r202-guest-download-ticket-20260905-035829`,
  r201 전체 변경 백업은
  `/home/ubuntu/shnas-deploy-backups/r201-vault-gallery-20260905-024530`입니다.
  두 번들의 SQLite 복제본과 `SHA256SUMS`를 다시 검증했습니다.
- r201과 r200 런타임 이미지는 즉시 롤백용으로 보존했습니다. r202 build-only 이미지는
  배포 뒤 제거해 임시 1.37GB를 반환했습니다.

### 사용자 문제 수정

- 보안 볼트 썸네일은 원본 옆 `.thumb.bin`에 별도 AEAD 암호문으로 보관합니다. 목록에서는
  작은 썸네일만 복호화하므로 큰 원본 전체를 매번 읽지 않습니다. 현재 암호화 항목 586개 중
  완성 썸네일 367개(총 2,941,828바이트)가 있으며, 과거 실패 표시 218개는 볼트를 연 상태에서
  다시 생성할 수 있게 바꿨습니다. 서버는 평문 키를 보유하지 않으므로 잠긴 상태에서 과거
  항목을 일괄 복호화하지 않습니다.
- 보안 볼트 이동은 행/선택 메뉴와 drag-and-drop 양쪽을 복구했습니다. 브라우저가 custom
  drag MIME을 제거하는 경우에도 안전한 내부 payload를 사용하며, 폴더 행도 이동 대상으로
  선택할 수 있습니다.
- 볼트 목록은 전체 인덱스를 먼저 읽습니다. 2,000개 이하는 한 번에 안정된 행을 만들고,
  그 이상만 고정 높이 virtualization을 사용해 스크롤 중 항목이 늦게 생기며 위치가 튀는
  문제를 없앴습니다.
- 갤러리는 파일명을 감추고 큰 썸네일 중심의 사진 앱 형태로 변경했습니다. 미디어 플레이어는
  poster를 처음부터 전체 stage 크기로 표시하고, 모바일 10초 앞/뒤 feedback animation,
  조작 잠금, 화면 방향 잠금, wake lock, safe-area 및 reduced-motion 처리를 적용했습니다.
- 로그인 화면의 `게스트로 둘러보기`를 `공유 저장소`로 바꿨습니다. 클릭할 때만 메모리성
  익명 세션을 만들고 `/shared`만 열며, 새로고침/재방문 시 세션을 폐기해 로그인 화면으로
  돌아옵니다. 게스트 셸에는 보관함 외 메뉴, 검색, 갤러리 및 관리용 버튼이 없습니다.
- r202에서 익명 공유 세션 허용 목록에 `/api/v2/files/download-ticket`이 빠져 실제 파일
  다운로드가 `guest-scope-forbidden`으로 실패하던 마지막 결함을 수정했습니다. 티켓은 여전히
  shared scope 검사, canonical target 검사, 만료 시간과 파일 identity가 묶인 HMAC 검증을
  거치므로 홈/볼트 권한이 추가되지는 않습니다.
- Office/Text/HWP/HWP Preview 독립 화면의 자산 token 불일치를 정리했고, 가로/세로 및
  모바일 뷰어 스타일을 같은 r201 제품 자산으로 통일했습니다.

### 검증 및 실측

- Rust 전체 회귀: **475/475**. 마이그레이션 preflight 2회 및 격리 staged release gate 통과,
  schema 변경 없음, 이미지 자동 롤백 안전 판정입니다.
- 플레이어 브라우저 94/94, 익명 공유 브라우저 11/11, 폴더 비밀번호/구조 보존 10/10,
  게스트 파일 작업 44/44를 통과했습니다. 서비스워커 streaming은 1MiB/8MiB 각각 38/38,
  첫 로드 6/6, Range 47/47입니다.
- UI 회귀는 r201 전용 37/37 외에 r197 44/44, r177 52/52, r158 41/41, r159 20/20,
  r157 9/9, Office 12/12, PIM 21/21, Google 15/15, Calendar 41/41을 통과했습니다.
- 아키텍처 린트는 27개 중 26개를 통과했습니다. 유일한 기존 실패는 직접 DB open
  검토 수 554가 기준 431을 넘는 항목이며 이번 r202 변경에서 증가하지 않았습니다.
  기준을 완화하지 말고 connection/repository 경계를 단계적으로 통합해야 합니다.
- 공개 `/`, `/office`, `/text`, `/hwp`, `/hwp-preview`, `/api/health`가 모두 HTTP 200입니다.
  배포 이후 일곱 서비스 로그에서 panic/fatal/DB corruption/permission/OOM은 0건입니다.
- 실제 서울 클라이언트 → `upload.shnas.cloud` 64MiB/4파트/동시 3 업로드는 6.22초,
  10.30MiB/s였고 end-to-end는 6.82초, 9.38MiB/s였습니다. 같은 4자리 비밀번호 삭제는
  HTTP 200이며 테스트 파일·업로드 세션·파트를 모두 제거했습니다.
- 익명 공유 실제 APK 파일 5,453,997바이트 다운로드는 HTTP 200, 2.10초로 완료됐습니다.
- loopback keep-alive 200요청 x 5회, 동시성 8의 중앙값은 p50 1.37ms, p95 3.91ms,
  p99 5.87ms, 4,011 requests/s이며 1,000/1,000이 HTTP 200입니다.
- vault 64Mbps 모델에서 첫 8MiB chunk를 1MiB로 줄이면 첫 chunk 대기가 1,098ms에서
  155ms로 7.08배 짧아졌습니다. 64MiB range 분할은 단일 연결 제한 모델에서 4-way가
  4,226ms에서 1,077ms로 3.92배 빨랐고, 링크 자체가 포화된 경우에는 1% 이내로 같으며
  byte overfetch는 없었습니다.

### 용량 정리와 성능 비교의 경계

- 안전한 테스트 loop pool 5개와 그 DB 잔여, r174~r199 오래된 Rust 이미지 34개,
  중지된 r199 컨테이너 7개 및 참조 없는 builder layer만 제거했습니다. 실제 회수량은
  약 4.82GB이고 현재 `/dev/sda1`은 143GB/193GB 사용, 약 50GB 여유(75%)입니다.
  사용자 데이터, ProjectVOID, 배포 백업, 제3자 활성 이미지와 r200/r201 롤백은 보존했습니다.
- 이 Oracle 인스턴스의 외부 전송은 이번 실측에서 약 82~90Mbps입니다. Synology DS925+의
  vendor test 최대 522MB/s read/565MB/s write, QNAP TS-464의 port-trunking lab 최대
  589MB/s 같은 2.5GbE 다중 디스크 수치를 단일 1Gbps 미만 WAN VM과 직접 비교해 더 빠르다고
  주장하면 안 됩니다. shNAS의 현재 우위 검증 범위는 작은 control-plane latency, 병렬 range,
  암호화 썸네일과 웹/모바일 사용자 경로입니다.
- 호스트는 단일 `/dev/sda` ext4이므로 Btrfs/ZFS+RAID 장비와 같은 물리 디스크 장애 내성을
  갖추지 못합니다. 제품급 안정성을 주장하려면 두 번째 독립 디스크 또는 오프사이트 백업을
  실제 복원하는 정기 drill이 필요합니다.
- Google Calendar 구현·UI·회귀 테스트는 준비됐지만 운영 OAuth client ID/secret/redirect URI가
  비어 있어 실제 Google 계정 연결은 외부 자격 증명 없이 완료할 수 없습니다. redirect URI는
  `https://shnas.cloud/api/v2/integrations/google-calendar/callback`입니다.
- Android debug APK에는 생체/기기 자격 증명 잠금이 적용됐습니다. 스토어/운영용 release는
  기존 production signing keystore로 서명하기 전까지 배포하지 않습니다.
