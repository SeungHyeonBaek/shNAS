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

`deploy/systemd/`에 있습니다.

| 유닛 | 역할 |
| --- | --- |
| `shnas-observability.timer` | 지표 수집(`scripts/observability_collector.py`) |
| `shnas-storage-health.timer` | 디스크 상태 수집 |
| `shnas-storage-pool.timer` | RAID 풀 에이전트 |
| `shnas-rclone-config-sync.path` | rclone 설정 동기화 |
| `shnas-app-center.service` | 앱 센터 |

## 런북

- [PHASE8_HOST_UPDATE_RUNBOOK.md](../PHASE8_HOST_UPDATE_RUNBOOK.md): 호스트 업데이트
- [PHASE8_RELEASE_RUNBOOK.md](../PHASE8_RELEASE_RUNBOOK.md): 릴리스
- [PHASE8_SECRET_ROTATION_RUNBOOK.md](../PHASE8_SECRET_ROTATION_RUNBOOK.md): 비밀값 교체
- [release-server.md](../release-server.md): 중앙 업데이트 서버
- [SHNAS_PLAN_2026-11.md](../SHNAS_PLAN_2026-11.md): 현재 개선 계획

UPS 연동은 `scripts/shnas_ups_handler.py`가 처리합니다.

## 성능 측정

측정 스크립트는 `scripts/s2_http_bench.py`이고 결과는 `docs/benchmarks/`에 둡니다. 첫 기준값은 [m8 기준 측정](../benchmarks/2026-10-m8-baseline.md)입니다. TrueNAS와 나란히 잰 결과는 [m8 비교 실측](../benchmarks/m8-truenas-2026-10-31.md)에 있습니다. 대용량 업로드·다운로드, 4KiB 파일 업로드 동시성, 큰 폴더 목록, 메모리와 시작 시간을 잽니다.
