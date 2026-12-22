# 운영과 런북

관련 모듈: `operations.rs`, `workers.rs`, `jobs.rs`, `scheduler.rs`, `maintenance.rs`, `perf.rs`, `control.rs`.

## 상태 확인

| 경로 | 내용 |
| --- | --- |
| `/health`, `/api/health` | 프로세스 생존 |
| `/api/v2/version`, `/api/v2/info` | 버전과 기능 |
| `/api/v2/capabilities` | 설치된 기능 앱과 사용 가능한 기능 |
| `/api/v2/admin/readiness` | 관리자용 준비 상태. 작업자 진행 여부, 런타임 정보 |

작업자는 진행 상황을 DB에 기록하고, 준비 상태 화면은 멈춘 작업자를 표시합니다.

### 운영 경고와 바로 가기

관리 페이지 상단 배너는 readiness의 `warnings` 코드를 문장으로 바꿔 목록으로 보여 줍니다. 항목마다 문제를 고치는 설정 위치로 이동하는 버튼이 붙습니다(`web/operations-r203.js`의 `fixes` 표).

`jobs-not-progressing`은 1시간 넘게 `queued`이거나 lease가 만료된 `running` 작업이 있을 때 뜹니다. readiness는 `stale_job_kinds`에 종류별 개수를 함께 돌려주고, 배너는 그 종류를 처리하는 컨테이너 이름을 알려 줍니다.

| 작업 종류 | 처리하는 서비스 |
| --- | --- |
| `catalog.reconcile`, `quota.observe`, `fulltext.extract`, `antivirus.scan` | `catalog-worker` |
| `media.derivative`, `media.index` | `media-worker` |
| `archive.dedup` | `archive-dedup-worker` |

`web` 컨테이너만 단독으로 실행하면 이 작업들이 쌓입니다. 서비스를 띄우거나 한 번만 처리하려면 `docker exec <web 컨테이너> shnas catalog-worker-once`를 실행합니다.

## systemd 유닛

`deploy/systemd/`에 있습니다. 타이머 세 개와 앱 센터는 `sudo python3 scripts/install_host_services.py`로 설치합니다([저장소](Storage.md)).

| 유닛 | 역할 |
| --- | --- |
| `shnas-observability.timer` | 지표 수집(`scripts/observability_collector.py`) |
| `shnas-storage-health.timer` | 디스크 상태 수집 |
| `shnas-storage-pool.timer` | RAID 풀 에이전트 |
| `shnas-rclone-config-sync.path` | rclone 설정 동기화. shnas.cloud 서버 전용이며, 다른 설치는 웹 화면의 백업 위치에서 연결합니다 |
| `shnas-app-center.service` | 앱 센터 |

## UPS 연동

UPS 연동은 `scripts/shnas_ups_handler.py`가 처리합니다.

## 성능 측정

측정 스크립트는 `scripts/http_benchmark.py URL`입니다. 한 주소를 여러 번 동시에 요청해 응답 시간과 전송 속도를 잽니다. 로그인이 필요한 주소는 `--header`로 쿠키를 넘깁니다.
