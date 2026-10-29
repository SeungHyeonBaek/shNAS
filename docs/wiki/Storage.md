# 저장소

관련 모듈: `storage_backend.rs`, `storage_pools.rs`, `storage_health.rs`, `resource_limits.rs`. 호스트 스크립트: `scripts/storage_pool_agent.py`, `scripts/storage_health_collector.py`.

## 파일시스템 백엔드

서버는 데이터 경로의 파일시스템을 `statfs`로 알아내고 기능을 정합니다.

| 파일시스템 | 기본 스냅샷 | reflink | 체크섬·스크럽 |
| --- | --- | --- | --- |
| btrfs | 예 | 예 | 예 |
| ZFS | 예 | 예 | 예 |
| XFS | 아니요 | 예 | 아니요 |
| ext4 | 아니요 | 아니요 | 아니요 |

btrfs·zfs 명령은 미리 정해진 인자 형태만 허용하는 계획(`PrivilegedPlan`)으로 만들고, `NAS_STORAGE_PRIVILEGED_EXEC=1`이며 root인 호스트 측 프로세스만 실행합니다. API 컨테이너는 권한 없이 동작합니다.

## RAID 풀

`storage_pools.rs`는 RAID 0, 1, 5, 6, 10 구성을 검증하고 계획만 기록합니다. 블록 장치를 직접 다루는 것은 호스트의 `storage_pool_agent.py`뿐이며 mdadm을 실행합니다. `shnas-storage-pool.timer`가 주기적으로 실행합니다. 설계는 [SHNAS_STORAGE_POOLS.md](../SHNAS_STORAGE_POOLS.md)에 있습니다.

## 디스크 상태

`shnas-storage-health.timer`가 SMART와 mdadm 상태를 모으고, `storage_health.rs`가 경고를 만듭니다. 설치는 `scripts/install-storage-health.sh`로 합니다.
