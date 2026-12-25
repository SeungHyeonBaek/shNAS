# 운영과 문제 해결

shNAS를 켜 둔 뒤에 상태를 보고, 경고를 처리하고, 급할 때 쓰기를 멈추는 방법입니다.

관련 코드:

| 파일 | 하는 일 |
| --- | --- |
| `rust/src/operations.rs` | 준비 상태와 경고 |
| `rust/src/lifecycle.rs`, `rust/src/maintenance.rs` | 비상 읽기 전용, 안전하게 멈추기 |
| `scripts/observability_collector.py` | 서버에서 5분마다 상태를 모으고 경고 |
| `scripts/shnas_ups_handler.py` | 정전 알림 처리 |
| `web/operations-r203.js` | 경고를 문장과 바로 가기로 표시 |

## 매일 볼 것

**시스템 관리**를 열면 맨 위에 처리할 일이 나옵니다. 아무것도 없으면 할 일이 없는 것입니다. 백업이 3일 넘게 실패하면 첫 화면에도 알립니다.

브라우저를 열지 않아도 알 수 있게 [알림](Notifications.md)을 켜 두세요.

## 관리 화면의 경고

`GET /api/v2/admin/readiness`의 `warnings`에 코드가 들어 있습니다. 화면은 코드를 문장으로 바꾸고 고치는 곳으로 가는 버튼을 붙입니다.

| 코드 | 뜻 | 할 일 |
| --- | --- | --- |
| `backup-failed` | 켜 둔 백업의 마지막 실행이 실패 | [백업](Backup.md)의 오류 표에서 원인 확인 |
| `backup-recovery-point-stale` | 마지막 백업이 예약보다 오래됨 | `maintenance-controller`가 켜져 있는지 확인 |
| `backup-restore-not-tested` | 실제로 되살려 본 적이 없는 백업이 있음 | [복원 훈련](Recovery.md#복원-훈련) 실행 |
| `recovery-evidence-incomplete` | 백업 기록이 많아 일부만 확인함 | 백업 목록을 직접 확인 |
| `operator-notifications-unconfigured` | 백업은 하는데 알림을 켠 관리자가 없음 | 알림 켜기 |
| `notification-delivery-failed` | 지난 하루 동안 보내지 못한 알림이 있음 | 알림 설정 확인 |
| `jobs-not-progressing` | 1시간 넘게 기다리거나 중간에 멈춘 작업이 있음 | 아래 표에서 담당 컨테이너 확인 |
| `disk-space-low` | 디스크를 80% 이상 씀 | [공간 비우기](#공간이-부족할-때) |
| `disk-status-unavailable` | 디스크 크기를 읽지 못함 | 데이터 폴더가 붙어 있는지 확인 |

### 멈춘 작업

경고는 어떤 종류의 작업이 몇 개 멈췄는지 함께 알려 줍니다.

| 작업 종류 | 처리하는 컨테이너 |
| --- | --- |
| `catalog.reconcile`, `quota.observe`, `fulltext.extract`, `antivirus.scan` | `catalog-worker` |
| `media.derivative`, `media.index` | `media-worker` |
| `archive.dedup` | `archive-dedup-worker` |

컨테이너가 꺼져 있으면 `docker compose up -d`로 켭니다. 작업이 도는 방식은 [백그라운드 작업](Background-Jobs.md)에 있습니다.

## 터미널에서 확인하기

모두 설치 폴더에서 실행합니다.

```sh
docker compose ps                                 # 컨테이너와 상태
docker compose logs --since 1h web                # 최근 한 시간의 기록
docker compose exec web shnas readiness           # 경고를 JSON으로
docker compose exec web shnas integrity check     # 데이터베이스의 연결이 끊긴 기록 찾기
docker compose exec web shnas emergency-readonly status
docker compose exec web shnas account-reset 이름    # 잃어버린 비밀번호와 인증 수단 초기화
```

| 주소 | 내용 | 로그인 |
| --- | --- | --- |
| `/api/health` | 서버가 켜져 있는지, 비상 읽기 전용인지 | 필요 없음 |
| `/api/v2/capabilities` | 켜진 기능 | 필요 |
| `/api/v2/admin/readiness` | 경고, 백업 요약, 버전 | 관리자 |

## 서버에서 도는 감시

`shnas-observability.timer`가 5분마다 상태를 모읍니다. 데이터베이스는 읽기 전용으로만 엽니다. 결과는 데이터 폴더의 `.observability/`에 7일치를 남깁니다.

| 보는 것 | 경고하는 때 |
| --- | --- |
| 데이터베이스 | 열 수 없거나 `quick_check`가 실패 |
| 파일시스템 | 80% 이상 찼거나, 읽기 전용이 되었거나, 오류가 늘어남 |
| 디스크 | SMART 실패, 입출력 오류가 늘어남 |
| 스냅샷과 백업 | 예약을 놓쳤거나 실패 |
| 컨테이너 | 꺼짐, 비정상, 다시 시작한 횟수가 늘어남 |
| 인증서 | 확인 실패, 만료까지 30일 이하 |
| 로그인 | 10분 동안 실패가 5번 이상 |

경고는 시스템 기록에도 `SHNAS_ALERT`로 남습니다. 같은 경고는 6시간에 한 번만 다시 적습니다.

```sh
journalctl -u shnas-observability.service | grep SHNAS_ALERT
```

### systemd 유닛

`deploy/systemd/`에 있고 `sudo python3 scripts/install_host_services.py`로 설치합니다. 설치되는 위치는 [저장소](Storage.md#호스트-서비스-설치)에 있습니다.

| 유닛 | 역할 |
| --- | --- |
| `shnas-observability.timer` | 위의 감시 |
| `shnas-storage-health.timer` | 디스크 상태 수집 |
| `shnas-storage-pool.timer` | RAID 풀 에이전트 |
| `shnas-storage-pool-boot.service` | Docker가 켜지기 전에 풀을 붙임 |
| `shnas-app-center.service` | [앱 센터](App-Center.md) |

## 비상 읽기 전용

파일을 읽을 수는 있지만 아무도 바꿀 수 없게 합니다. 다음 경우에 저절로 켜집니다.

- 시작할 때 데이터베이스 검사가 실패했을 때
- 데이터 폴더의 파일시스템이 읽기 전용이 되었을 때

직접 켜고 끌 수도 있습니다. 네트워크 드라이브, NFS, SFTP까지 함께 멈추려면 `maintenance-controller`에서 실행합니다.

```sh
docker compose exec maintenance-controller shnas emergency-readonly on "디스크 교체"
docker compose exec maintenance-controller shnas emergency-readonly off
```

끌 때 데이터베이스와 파일시스템을 다시 검사합니다. 문제가 남아 있으면 꺼지지 않습니다. 그동안 바꾸는 요청은 503 `emergency-read-only`를 받습니다.

> **주의:** 원인을 모르는 채로 `.recovery/emergency-read-only.json`을 직접 지우지 마세요. 망가진 데이터베이스에 계속 쓰게 됩니다. 먼저 [복구](Recovery.md)를 보세요.

## 공간이 부족할 때

여유 공간이 정해진 값 아래로 내려가면 새 업로드를 받지 않습니다. 이미 있는 파일은 그대로 읽습니다. 다음 순서로 비우세요.

1. **휴지통과 이전 버전.** 시스템 관리의 보관 정책에서 정리를 실행합니다. 보관 기간이 지난 것만 지웁니다. 저절로 실행되지는 않습니다.
2. **스냅샷.** 지운 파일도 [스냅샷](Snapshots.md)에 남아 있으면 공간을 씁니다.
3. **미리보기.** 데이터 폴더의 `.thumbs`와 `.previews`는 지워도 필요할 때 다시 만듭니다.
4. **Docker.** `docker system df`로 옛 이미지가 쓰는 공간을 봅니다.

## 정전에 대비하기

UPS를 NUT 같은 프로그램으로 연결하고, 상태가 바뀔 때 `scripts/shnas_ups_handler.py`를 부르게 합니다.

| 상태 | 하는 일 |
| --- | --- |
| `OL` | 없음 |
| `OB` | 배터리로 동작 중이라고 출력만 함 |
| `OB LB` | 쓰기를 멈추고 데이터베이스를 정리. 원하면 서버를 끔 |

```sh
python3 scripts/shnas_ups_handler.py --state "OB LB"                       # 무엇을 할지 보기만 함
python3 scripts/shnas_ups_handler.py --state "OB LB" --execute --poweroff  # 실제로 멈추고 끔
```

`--execute`가 없으면 아무것도 바꾸지 않습니다. 쓰기를 멈추는 데 실패하면 서버를 끄지 않습니다.

## 속도 재기

`scripts/http_benchmark.py`는 한 주소를 여러 번 동시에 요청해 응답 시간과 전송 속도를 잽니다. 로그인이 필요한 주소는 `--header`로 쿠키를 넘깁니다.

```sh
python3 scripts/http_benchmark.py https://nas.example.com/api/health --requests 200 --concurrency 8
```

## 자주 생기는 문제

| 증상 | 먼저 볼 것 |
| --- | --- |
| 화면이 열리지 않음 | `docker compose ps`에서 `web`이 `healthy`인지 확인 |
| 저장이 모두 503 | 비상 읽기 전용 상태 |
| 업로드가 507 | 할당량이나 디스크 공간 |
| 공유 링크가 "검사 중" | 앱 센터에서 백신을 설치했는지, `clamav`가 켜져 있고 목록을 받았는지 |
| 새 파일이 검색에 안 나옴 | `catalog-worker` |
| 썸네일이 안 나옴 | `docrender`와 `media-worker` |
| 네트워크 드라이브가 끊김 | 비상 읽기 전용이면 일부러 멈춤. 아니면 `samba`의 기록 |
| NFS가 끊김 | 비상 읽기 전용이면 일부러 멈춤. 아니면 [NFS](NFS.md#문제가-생기면) |
| SFTP가 끊김 | 비상 읽기 전용이면 일부러 멈춤. 아니면 [SFTP](SFTP.md#문제가-생기면) |
| 업데이트한 뒤 화면이 이상함 | 새로고침. 계속되면 [업데이트](Updates.md)의 되돌리기 |

설치하다 생긴 문제는 [설치](Install.md#자주-생기는-문제)에 있습니다.

## 알려진 한계

- 휴지통과 이전 버전은 저절로 정리되지 않습니다.
- 5분마다 도는 감시의 경고는 시스템 기록에 남고, 메일이나 브라우저로 보내지는 않습니다. 백업 실패와 RAID 풀의 고장은 [알림](Notifications.md)으로도 갑니다.
- UPS 프로그램과의 연결은 직접 설정해야 합니다.
