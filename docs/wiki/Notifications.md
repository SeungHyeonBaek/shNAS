# 알림

디스크 문제, 백업 실패, 댓글에서 부른 일을 사용자에게 알립니다. 보내는 길은 브라우저 알림, 메일, 웹훅 세 가지입니다.

## 관련 코드

| 파일 | 하는 일 |
| --- | --- |
| `rust/src/workers.rs` | 대기열에서 꺼내 보내고, 실패하면 다시 시도 |
| `rust/src/webpush.rs` | 브라우저 알림의 암호화와 서명 |
| `rust/src/smtp.rs` | 메일 보내기 |
| `rust/src/comments.rs` | 댓글과 `@이름` |
| `rust/src/control.rs` | 설정과 구독 API |
| `web/sw.js` | 받은 알림을 화면에 표시 |

## 동작 흐름

```mermaid
flowchart LR
  E[일이 생김] --> T[같은 트랜잭션에서<br/>대기열에 기록]
  T --> Q[(notification_events)]
  Q --> W[worker 컨테이너]
  W --> P[브라우저 알림]
  W --> M[메일]
  W --> H[웹훅]
  W -->|실패| R[간격을 늘려 다시 시도]
  R --> Q
```

알림은 바로 보내지 않고 데이터베이스에 먼저 적습니다. 댓글이나 공유와 같은 트랜잭션에 넣으므로, 일이 취소되면 알림도 생기지 않습니다. 보내는 일은 `worker` 컨테이너의 `shnas notification-worker`가 맡습니다. 메일 서버가 느려도 웹 화면은 기다리지 않습니다.

### 알리는 일

| 종류 | 받는 사람 |
| --- | --- |
| `storage-pool.health` | 알림을 켠 모든 관리자 |
| `backup.failed` | 알림을 켠 모든 관리자 |
| `security.ransomware` | 알림을 켠 모든 관리자 |
| `share.created` | 공유 링크를 만든 사람 |
| `comment.mention` | 댓글에서 부른 사람 |
| `notification.test` | 시험 단추를 누른 사람 |

알림을 켜지 않은 사용자에게는 대기열에 넣지 않습니다. 나중에 켜도 지난 일은 오지 않습니다.

### 대기열

`notification_events` 표의 상태는 `queued`, `running`, `sent`, `failed`입니다.

| 규칙 | 값 |
| --- | --- |
| 시도 횟수 | 3번 |
| 다시 시도하는 간격 | 30초에서 두 배씩, 최대 1시간 |
| 작업자가 맡는 시간 | 60초 |
| 순서 | 만든 순서대로 하나씩 |

- `delivery_key`는 겹칠 수 없습니다. 같은 일을 두 번 기록해도 알림은 하나입니다.
- 작업자가 중간에 멈추면 60초 뒤에 다시 맡습니다. 맡을 때마다 번호가 올라가서, 늦게 깨어난 작업자가 결과를 덮어쓰지 못합니다.
- 보낸 직후, 결과를 적기 전에 멈추면 같은 알림이 한 번 더 갈 수 있습니다.
- 서버가 읽기 전용 상태이면 보내지 않고 기다립니다.

대기열의 공통 규칙은 [백그라운드 작업](Background-Jobs.md)에 있습니다.

## 설정

사용자마다 한 가지 길을 고릅니다. `GET`, `POST /api/v2/notifications/config`로 읽고 바꿉니다. 메일 서버의 비밀번호와 웹훅 주소는 데이터베이스에 넣지 않습니다. 데이터베이스에는 환경 변수의 이름만 적고, 작업자가 보낼 때 값을 읽습니다.

## 브라우저 알림

RFC 8291(내용 암호화)과 RFC 8292(보내는 서버의 증명)를 직접 구현합니다. 알림은 브라우저 회사의 중계 서버를 거칩니다. 내용은 브라우저만 풀 수 있게 암호화하므로 중계 서버는 읽지 못합니다. 언제, 어느 브라우저로 보냈는지는 알 수 있습니다.

### 켜기

1. 서버의 키를 만듭니다.

   ```sh
   docker compose exec web shnas push-keygen
   ```

2. 나온 `NAS_VAPID_PRIVATE_KEY`와 `NAS_VAPID_SUBJECT`를 `.env`에 넣습니다. `NAS_VAPID_SUBJECT`에는 연락할 수 있는 `mailto:` 주소를 적습니다.
3. `docker compose up -d`를 실행합니다.
4. 브라우저의 설정 화면에서 알림을 켭니다.

키가 없으면 `push-not-configured`, 주소가 없으면 `push-vapid-subject-unset`입니다. 키를 바꾸면 이전 구독으로는 보낼 수 없습니다. 브라우저에서 알림을 다시 켜면 화면이 새 키로 다시 구독합니다.

### 보내는 과정

```mermaid
sequenceDiagram
  participant W as worker
  participant R as 중계 서버
  participant B as 브라우저
  W->>W: 한 번 쓸 P-256 키 만들기
  W->>W: 브라우저 공개키와 ECDH, HKDF
  W->>W: AES-128-GCM으로 암호화
  W->>W: 서버 키로 JWT 서명
  W->>R: 암호문과 JWT
  R->>B: 암호문 전달
  B->>B: 풀어서 표시
```

| 항목 | 값 |
| --- | --- |
| 내용 형식 | `aes128gcm`, 레코드 하나, 4,096바이트 |
| 내용 | `title`, `body`, `kind`가 있는 JSON |
| JWT | ES256, 12시간 유효 |
| 중계 서버에 보관 | 최대 24시간 |
| 제한 시간 | 10초. 리디렉션을 따라가지 않음 |
| 구독 수 | 사용자마다 20개 |

구독은 `push_subscriptions` 표에 있습니다. 여러 브라우저를 등록하면 모두에 보내고, 한 곳이라도 받으면 성공으로 봅니다. 중계 서버가 404나 410으로 답하면 사라진 구독이므로 지웁니다.

받은 알림은 `web/sw.js`가 표시합니다. 같은 종류의 새 알림은 이전 것을 대신합니다. 같은 경고가 화면을 가득 채우지 않게 하려는 것입니다. 누르면 열려 있는 shNAS 탭으로 가고, 없으면 새로 엽니다.

| 경로 | 하는 일 |
| --- | --- |
| `/api/v2/notifications/push/key` | 서버의 공개키 |
| `/api/v2/notifications/push/subscribe`, `/api/v2/notifications/push/unsubscribe` | 구독과 해지 |
| `/api/v2/notifications/push/subscriptions` | 등록한 브라우저 |
| `/api/v2/notifications/push/test` | 시험 알림 |


## 메일

`rust/src/smtp.rs`가 메일 서버에 직접 접속합니다. 제목은 `shNAS: `와 내용의 첫 줄(최대 120자)이고, 본문은 일반 텍스트입니다.

| 항목 | 값 |
| --- | --- |
| 연결 | 처음부터 TLS 또는 STARTTLS |
| 로그인 | 암호화된 뒤에만 AUTH PLAIN |
| 연결 제한 시간 | 15초 |
| 사설 인증서 | `NAS_SMTP_CA_FILE`에 CA 파일 지정 |
| 인사 이름 | `NAS_SMTP_EHLO_NAME` |

- 암호화되지 않은 연결로는 보내지 않습니다. 인증서 확인을 끄는 설정도 없습니다.
- 주소와 제목에 줄바꿈이 들어 있으면 거부합니다. 다른 받는 사람이나 명령을 끼워 넣지 못하게 합니다.
- STARTTLS 전에 서버가 미리 보낸 데이터가 있으면 연결을 끊습니다.

`compose.yaml`의 `worker`에는 메일용 환경 변수가 들어 있지 않습니다. 메일을 쓰려면 `worker`의 `environment`에 `NAS_SMTP_USERNAME`, `NAS_SMTP_PASSWORD`를 더하고, 설정에서 같은 이름을 적습니다. 값이 없으면 `smtp-username-unset`이나 `smtp-password-unset`입니다.

## 웹훅

주소는 `.env`의 `NAS_NOTIFICATION_WEBHOOK_URL`에 적습니다. `https://`로 시작해야 합니다. 작업자는 `{"text":"…"}` 형식의 JSON을 보냅니다. 제한 시간은 10초, 리디렉션은 3번까지입니다.

## 댓글과 부르기

파일마다 댓글을 달 수 있습니다. 게스트는 쓸 수 없습니다.

| 규칙 | 값 |
| --- | --- |
| 댓글 길이 | 4,000자 |
| 한 쪽 | 200개까지 |
| 이름 형식 | `@` 뒤에 영문, 숫자, `.`, `_`, `-` 64자까지 |

- 댓글은 경로와 함께 장치와 inode 번호에도 묶입니다. 같은 이름으로 새 파일을 올려도 예전 파일의 댓글이 보이지 않습니다. 이름을 바꾸거나 옮기면 따라갑니다.
- 고치고 지우는 일은 쓴 사람과 관리자만 합니다. 지우면 내용만 비우고 자리는 남깁니다.
- 부른 사람이 그 폴더를 볼 수 있을 때만 알립니다. 자기 자신을 부르면 알리지 않습니다.

받은 부름은 `GET /api/v2/mentions`에 모입니다. 지금 볼 수 있는 폴더의 것만 나옵니다. `/api/v2/mentions/read`로 읽음 표시를 합니다. 외부 알림을 켜지 않아도 이 목록은 쓸 수 있습니다. 댓글은 `/api/v2/comments`입니다.

## 알려진 한계

- 부름은 웹훅을 고른 사용자에게만 밖으로 나갑니다. 메일이나 브라우저 알림을 고른 사용자는 화면의 목록에서만 봅니다(`rust/src/comments.rs`의 `notify_mention`).
- 한 사용자가 여러 길을 동시에 쓸 수 없습니다.
- 알림의 종류를 골라 끄는 설정은 없습니다.
- 3번 모두 실패한 알림은 다시 보내지 않습니다.
