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
