# 백그라운드 작업

오래 걸리는 일은 요청을 받은 `web`이 아니라 작업자 컨테이너가 합니다. 할 일은 SQLite 표에 줄을 서고, 작업자는 기한이 있는 임대로 하나씩 가져갑니다.

## 관련 코드

| 파일 | 내용 |
| --- | --- |
| `rust/src/jobs.rs` | 작업 대기열 `core_jobs`, 임대, 재시도, 깨우기 |
| `rust/src/workers.rs` | 작업자마다의 반복문, 이전 대기열 `worker_jobs` |
| `rust/src/scheduler.rs` | 프로세스 안의 동시 실행 수 |
| `rust/src/resource_limits.rs` | 프로세스 사이의 자원 한도, 문서 엔진의 메모리 |
| `rust/src/operations.rs` | 진행 시각과 준비 상태 |
| `rust/src/maintenance.rs` | 쓰는 서비스를 멈추는 잠금 |
| `rust/src/archive_jobs.rs` | `web`의 메모리에만 있는 압축 준비 |
| `rust/src/unpack.rs` | `web`의 메모리에만 있는 압축 풀기 |

## 작업자

| 작업자 | 하는 일 |
| --- | --- |
| `notification-worker` | 알림을 웹훅, 메일, 브라우저로 보냅니다. 네트워크 드라이브, NFS, SFTP, TV의 접근 목록도 확인합니다 |
| `catalog-worker` | 파일 목록 색인, 동기화 변경 목록, 사용량 관찰, 본문 추출, 백신 검사, 휴지통과 버전 정리 |
| `media-worker` | 사진 색인과 재생용 동영상 |
| `archive-dedup-worker` | 대기열의 압축, 풀기, 중복 찾기와 정리 |
| `maintenance` | 스냅샷 예약, 백업, 복원, 복구 연습, 감사 기록 봉인, 랜섬웨어 감시, 문서 엔진 메모리 |

모든 작업자는 시작할 때 스키마를 맞추고, 비상 읽기 전용이면 쉽니다. 할 일이 없으면 신호나 시간 초과를 기다립니다. 확인 간격은 `NAS_WORKER_POLL`이고 기본 30초, 범위 1~300초입니다.

`shnas catalog-worker-once`처럼 끝에 `-once`를 붙인 명령은 한 번만 처리하고 끝납니다. 시험할 때 씁니다. `notification`, `archive-dedup`, `media`, `catalog`에 있습니다.

### catalog-worker의 한 바퀴

`rust/src/workers.rs`의 반복문은 한 종류가 자리를 독차지하지 않게 조금씩 돌아가며 처리합니다.

1. 색인 작업과 동기화 변경 목록(한 번에 256개, 최대 500ms)
2. 사용량 관찰
3. 본문 추출
4. 백신 검사
5. `NAS_CATALOG_RECONCILE_INTERVAL`이 지났으면 전체 비교. 기본 900초, 범위 60~86400초

각 단계는 자리를 최대 100ms 기다리고, 없으면 다음 단계로 갑니다. 한 단계의 오류는 기록하고 계속합니다. 파일 시스템 알림을 받는 `rust/src/catalog_watcher.rs`는 별도 스레드에서 돕니다. [자동 정리](Files-Uploads.md#자동-정리)도 이 반복문과 따로 한 시간마다 돕니다.

### maintenance의 한 바퀴

| 간격 | 일 |
| --- | --- |
| 1초 | 저장소 풀 경고, 복구 파일 요청에 답하기, 문서 엔진 메모리 조절 |
| 10초 | 감사 기록 봉인, 랜섬웨어 감시 |
| `NAS_WORKER_POLL` | 스냅샷 예약, 백업 예약과 정리, 복원, 복구 연습 |

스냅샷 예약, 메모리 조절, 복구 파일은 각자 스레드에서 돕니다. 백업이 오래 걸려도 문서 열기가 늦어지지 않습니다.

## 작업 대기열

### 상태

```mermaid
stateDiagram-v2
  [*] --> queued
  queued --> running: 임대
  running --> succeeded: 완료
  running --> queued: 실패, 재시도 남음
  running --> queued: 임대 만료
  running --> failed: 시도 소진
  queued --> cancelled: 필요 없어짐
  succeeded --> [*]
  failed --> [*]
  cancelled --> [*]
```

### 작업 종류

| 종류 | 처리하는 곳 | 임대 |
| --- | --- | --- |
| `catalog.reconcile` | `catalog-worker` | 120초, 처리하며 연장 |
| `quota.observe` | `catalog-worker` | 300초, 처리하며 연장 |
| `fulltext.extract` | `catalog-worker` | 변환 제한 시간에 60초를 더한 값, 최소 300초 |
| `media.derivative` | `media-worker` | 900초, 60초마다 연장 |
| `storage.native` | `shnas storage-native worker` | 7500초 |
| `storage.move` | `shnas namespace-move worker` | 120초 |

마지막 두 종류는 Btrfs와 ZFS를 직접 다루므로 호스트에서 root로 실행하는 별도 작업자가 처리합니다. 저장소에는 이 작업자를 켜는 systemd 유닛이 없습니다. 쓰려면 운영자가 직접 실행해야 합니다. [저장소](Storage.md)를 보세요.

### 넣기

- `enqueue`는 작업을 저장하고 작업자를 깨웁니다.
- `enqueue_in`은 부르는 쪽의 트랜잭션에 함께 저장합니다. 파일 정보와 할 일이 같이 남거나 같이 사라지고, 디스크 동기화도 한 번 줄어듭니다. 깨우기는 저장이 끝난 뒤 부르는 쪽이 합니다.
- 중복 방지 키를 주면, 같은 종류와 같은 키의 작업이 기다리거나 실행 중일 때 새로 만들지 않고 그 작업의 id를 돌려줍니다.
- 최대 시도 횟수는 1~32로 제한합니다.

### 깨우기

작업을 넣으면 `<데이터베이스>.work-wake` 파일을 건드리고, 작업자는 inotify로 알아챕니다. 이 신호는 놓쳐도 됩니다. 작업자는 `NAS_WORKER_FALLBACK_POLL_MS`(기본 500ms, 범위 50~1000ms)마다 표를 직접 확인합니다.

### 가져가기

```mermaid
sequenceDiagram
  participant A as 작업자 A
  participant Q as core_jobs
  participant B as 작업자 B
  A->>Q: claim (임대, fence 5)
  Note over A: 멈춤
  Q->>Q: 임대 만료, 다시 queued
  B->>Q: claim (임대, fence 6)
  A->>Q: 완료 보고 (fence 5)
  Q-->>A: 거절
  B->>Q: 완료 보고 (fence 6)
  Q-->>B: 저장
```

1. `claim`은 쓰기 트랜잭션 하나에서 작업을 고르고 임대합니다. 임대는 10초에서 86400초 사이입니다.
2. 임대할 때마다 `lease_fence`가 1 늘어납니다.
3. 연장, 완료, 실패 보고는 주인 이름, fence 번호, 남은 임대가 모두 맞을 때만 받습니다. 늦게 깨어난 작업자가 다른 작업자의 결과를 덮지 못합니다.
4. 내용을 해석할 수 없는 작업은 `invalid-core-job-payload`로 끝냅니다. 같은 오류로 대기열이 막히지 않습니다.

### 공평한 순서

한 사용자의 작업이 수천 개 쌓여도 다른 사용자가 기다리지 않게 합니다. 작업마다 소속(`user:<id>`, `namespace:<이름>`, `system`)이 있고, `core_job_dispatch`가 소속마다 마지막으로 처리한 순번을 기억합니다. `claim`은 가장 오래 처리하지 않은 소속을 먼저 고르고, 그 안에서 가장 오래된 작업을 고릅니다.

### 실패와 재시도

| 상황 | 처리 |
| --- | --- |
| 작업 실패 | 5초부터 두 배씩, 최대 3600초 뒤에 다시 합니다 |
| 시도 횟수 소진 | `failed`로 남고 오류를 256자까지 저장합니다 |
| 임대 만료 | 5초 뒤에 다시 기다리거나, 횟수를 다 썼으면 실패합니다 |
| 끝난 작업 | `succeeded`와 `cancelled`는 7일, `failed`는 30일 뒤 지웁니다 |

## 다른 대기열

모든 일이 `core_jobs`를 쓰지는 않습니다. 임대와 fence를 쓰는 방식은 같습니다.

| 표 | 쓰임 | 임대 | 재시도 |
| --- | --- | --- | --- |
| `notification_events` | 알림 발송 | 60초 | 최대 3번, 30초부터 두 배씩 |
| `worker_jobs` | 압축과 중복 정리, 이전 방식의 백업 | 압축은 900초이고 60초마다 연장, 백업은 3600초 | 최대 3번, 30초부터 두 배씩 |
| `backup_runs` | 백업 실행 | 3600초, 20초마다 연장 | [백업](Backup.md) |
| `antivirus_queue` | 백신 검사 | 검사 제한 시간에 60초를 더한 값 | 최대 3번 |
| `media_index_outbox` | 새 사진 색인 | [사진과 앨범](Photos.md) | |
| `google_calendar_outbox` | Google 캘린더로 보낼 변경 | [WebDAV와 일정](Protocols.md) | |

## 취소

작업마다 취소하는 방법이 다릅니다. `core_jobs`를 취소하는 공통 API는 없습니다.

| 대상 | 방법 |
| --- | --- |
| 압축 내려받기 준비 | `DELETE /api/v2/files/archive-jobs/{id}`. 만드는 쪽이 표시를 보고 멈춥니다 |
| 압축 풀기 | `DELETE /api/v2/files/extract/{id}`. 풀던 임시 폴더를 지웁니다 |
| 업로드 | `DELETE /api/v2/uploads/resumable/{id}` |
| 본문 추출 | 문자 인식 설정을 바꾸면 기다리던 옛 작업이 `cancelled`가 됩니다. 실행 중인 작업은 결과를 저장할 때 설정 번호가 달라 버려집니다 |
| 공간 옮기기 | 옮길 곳을 확정하기 전까지 취소 단계를 새로 승인할 수 있습니다 |
| 문서 변환 | 요청이 끊기면 변환 프로세스와 그 자식까지 끝냅니다(`rust/src/render_process.rs`) |

압축 준비는 `web`의 메모리에만 있습니다. 전체 4개, 한 사람 2개까지 받고, 한 번에 하나만 만들며, 15분 뒤 사라집니다(`rust/src/archive_jobs.rs`). 압축 풀기도 메모리에만 있고 전체 2개까지 합니다(`rust/src/unpack.rs`).

## 자원 한도

### 프로세스 안

`rust/src/scheduler.rs`가 일을 종류별로 나누어 동시에 도는 수를 제한합니다. 값은 1~256 사이로 바꿀 수 있습니다.

| 분류 | 기본 수 | 설정 |
| --- | --- | --- |
| 즉시 응답 | CPU 수, 최소 4 | `NAS_SCHED_LATENCY` |
| 미리보기 | CPU 수, 최소 4 | `NAS_SCHED_INTERACTIVE` |
| 뒤에서 하는 디스크 작업 | CPU 수의 절반 | `NAS_SCHED_BACKGROUND_IO` |
| 뒤에서 하는 계산 | CPU 수보다 하나 적게 | `NAS_SCHED_BACKGROUND_CPU` |
| 백업과 스냅샷 | 1 | `NAS_SCHED_MAINTENANCE` |

기다리던 요청이 취소되어도 이미 시작한 변환이 끝날 때까지 자리를 돌려주지 않습니다. 돌려주면 실제로 도는 수가 한도를 넘습니다.

작업자가 한 바퀴에 처리하는 개수는 종류마다 1개이고 최대 8개입니다. `NAS_WORK_CATALOG_QUANTUM`, `NAS_WORK_QUOTA_QUANTUM`, `NAS_WORK_FULLTEXT_QUANTUM`, `NAS_WORK_ANTIVIRUS_QUANTUM`, `NAS_WORK_MEDIA_QUANTUM`으로 바꿉니다.

### 프로세스 사이

컨테이너가 여러 개이므로 전체 한도도 필요합니다. `rust/src/resource_limits.rs`는 `<데이터베이스>.work-budget/` 폴더의 잠금 파일을 자리로 씁니다. 프로세스가 죽으면 운영체제가 잠금을 풀기 때문에 자리가 새지 않습니다.

| 자원 | 기본값 | 설정 |
| --- | --- | --- |
| 계산 | 2자리 | `NAS_WORK_CPU_SLOTS` |
| 메모리 | 8GiB를 128MiB씩 나눈 자리 | `NAS_WORK_MEMORY_BYTES` |
| 디스크 | 4자리 | `NAS_WORK_IO_SLOTS` |

| 일 | 계산 | 메모리 | 디스크 |
| --- | --- | --- | --- |
| 미리보기, 재생용 동영상, 본문 추출, 백신, 압축, 백업 | 1 | 512MiB | 1 |
| 색인, 사진 색인, 사용량, 스냅샷 | 0 | 256MiB | 1 |
| 저장소 작업과 공간 옮기기 | 1 | 1GiB | 1 |

계산 1자리, 메모리 4분의 1, 디스크 1자리는 사람이 기다리는 미리보기와 재생용 동영상 몫으로 남겨 둡니다. 자리가 없으면 25ms마다 다시 보고, 기다릴 시간이 지나면 `resource-budget-busy`로 끝납니다.

메모리 값은 예상치입니다. 프로세스가 실제로 쓰는 메모리를 막지는 않습니다. 실제 상한은 `compose.yaml`의 컨테이너 한도입니다.

값은 스키마를 버전 76으로 올릴 때 데이터베이스에 저장합니다. 그 뒤에 환경 변수를 바꿔도 이미 저장된 한도는 그대로입니다.

### 문서 엔진의 메모리

`pdf-engine`과 `office`는 평소에 작은 한도로 두고 큰 문서를 열 때만 올립니다.

1. `web`이 문서 크기로 필요한 메모리를 계산해 `.resource-limits/`에 요청 파일을 씁니다.
2. 유지보수 서비스가 약 1초마다 요청을 모아 새 한도를 정합니다.
3. `docker-helper`가 정해진 범위 안에서만 컨테이너의 한도를 바꿉니다.
4. 300초 동안 쓰지 않으면 처음 한도로 돌아갑니다.

호스트에는 메모리의 25%와 1.5GiB 중 큰 쪽을 남깁니다. 엔진이 한도의 82%를 넘게 쓰면 한도를 더 올립니다. 설정 이름은 [설정](Configuration.md)에 있습니다.

## 유지보수와 읽기 전용

| 상황 | 작업자의 행동 |
| --- | --- |
| 비상 읽기 전용 | 새 일을 가져가지 않고 풀릴 때까지 기다립니다 |
| 복원 | 유지보수 서비스가 쓰는 서비스를 모두 멈춘 뒤 진행하고 다시 켭니다 |
| 예약 백업 | 서비스를 멈추지 않습니다 |
| 업데이트로 스키마가 바뀜 | 먼저 시작한 프로세스가 올리고 나머지는 잠금에서 기다립니다 |

복원이 실패하면 `NAS_RESTORE_RETRY_SECONDS`(기본 60초, 범위 10~3600초) 뒤에 다시 합니다. 서비스를 멈추는 순서는 [전체 구조](Architecture.md)에 있습니다.

## 디스크가 부족할 때

| 검사 | 기준 | 결과 |
| --- | --- | --- |
| 저장할 용량 확인 | 쓴 뒤에도 `NAS_MIN_FREE_BYTES`(기본 512MiB)가 남아야 합니다 | `storage-space-low`, 507 |
| 1GiB가 넘는 WebDAV 업로드 | 쓴 뒤에도 `NAS_DAV_FREE_RESERVE_BYTES`(기본 10GiB)가 남아야 하고, 한 번에 하나만 받습니다 | 507 또는 503 |
| 준비 상태 | 사용률 80% 이상 | 경고 `disk-space-low` |
| 공간 옮기기 | 목적지에 자리가 있어야 합니다 | 옮길 수 없는 곳으로 표시합니다 |

첫 번째 검사는 `rust/src/mutations.rs`, 두 번째는 `rust/src/webdav_write.rs`에 있습니다. 진행 중인 업로드가 예약한 용량도 함께 뺍니다. 디스크가 부족해도 작업 대기열은 따로 멈추지 않습니다.

## 상태 보기

- 작업자는 반복문 안에서 5초에 한 번 이하로 `/tmp/shnas-progress-<역할>`에 시각을 적습니다. 별도 스레드가 아니라 실제 반복문이 적으므로 멈춘 작업자를 건강하다고 하지 않습니다.
- `shnas healthcheck <역할>`은 그 시각이 너무 오래되었거나 프로세스가 없으면 실패합니다. 기준은 알림 작업자 300초, 나머지 3600초이고 `NAS_WORKER_HEALTH_MAX_AGE_SECONDS`로 바꿉니다.
- `GET /api/v2/admin/readiness`는 임대가 끝난 채 남았거나 한 시간 넘게 기다린 작업을 세고, 있으면 `jobs-not-progressing`과 작업 종류를 알려 줍니다.

## 알려진 한계

- 반복 간격은 정해진 시각이 아니라 앞의 일이 끝난 뒤부터 셉니다. 긴 백업은 같은 반복문의 다음 확인을 늦춥니다.
- 대기열이 SQLite에 있으므로 작업자는 데이터 폴더를 함께 보는 같은 서버에서만 돌 수 있습니다.
