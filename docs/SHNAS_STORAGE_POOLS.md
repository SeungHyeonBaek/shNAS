# shNAS 저장소 풀(다중 디스크) 계획 — r171+

Updated: 2026-08-31 KST
Status: 설계 확정, 구현 착수

## 왜 이게 가장 큰 격차인가

시놀로지의 실질 차별점은 SHR(Synology Hybrid RAID)입니다. 크기가 다른 디스크를
섞어도 최대 용량과 이중화를 자동 계산해주고, 디스크 교체 시 GUI에서 클릭 몇 번으로
리빌드가 진행됩니다. shNAS는 현재 `/dev/sda1` 단일 디스크이고,
RAID는 **상태 읽기만** 가능합니다(`control.rs:raid_arrays()`가 `/proc/mdstat` 파싱).
만들거나 고치는 경로가 없습니다.

## 하드 제약 (실측)

| 항목 | 실측값 | 설계 영향 |
|---|---|---|
| `shnas-web` Privileged | `false` | 컨테이너에서 mdadm 직접 실행 불가 |
| `shnas-web` 마운트 | `data:/data`, rclone ro | 블록 디바이스 접근 없음 |
| `shnas-maintenance-controller` | `docker.sock` 보유 | **여기가 특권 작업 정착지** |
| 호스트 도구 | mdadm/losetup/lvm/btrfs/wipefs/blkid 있음, smartctl 없음 | smartctl 부재는 이미 `smart_capability`로 정직하게 보고 중 |
| 물리 디스크 | `sda` 200G 1개뿐 | loop 디바이스로 개발 (사용자의 F 드라이브 제안은 이 머신이 WSL이 아니라 불가) |

## 아키텍처: 2계층 분리

권한 경계를 넘지 않는 게 핵심입니다. 기존 `storage_health_collector.py`가
호스트 timer로 돌며 관찰값을 JSON으로 떨어뜨리고 서버가 읽는 패턴을 이미 쓰고 있습니다.
그 패턴을 **읽기 전용에서 의도(intent) 기반 실행으로** 확장합니다.

```
[웹 UI] --HTTP--> [shnas-web]  ── intent 기록 ──> SQLite: storage_pool_intents
                                                          │
                                        (호스트 systemd timer, 30s)
                                                          ▼
                                          [scripts/storage_pool_agent.py]
                                            - pending intent 읽기
                                            - 허용된 연산만 실행 (allowlist)
                                            - mdadm/mkfs/wipefs
                                            - 결과를 intent 행에 기록
```

서버는 절대 mdadm을 호출하지 않습니다. 서버가 하는 일은 **검증 + 기록**입니다.
에이전트는 자기가 아는 연산만 수행하고 자유형 명령은 절대 받지 않습니다.

### 왜 intent 테이블인가 (직접 exec 대신)

1. 컨테이너가 비특권이라 어차피 못 함
2. 감사 흔적이 공짜로 남음 (누가/언제/무엇을/결과)
3. 파괴적 연산에 2단계 확인을 자연스럽게 넣을 수 있음
4. 에이전트가 죽어 있으면 intent가 pending으로 남아 UI가 "에이전트 미동작"을 정직하게 표시

## 스키마 65

```sql
CREATE TABLE storage_pools(
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  level TEXT NOT NULL CHECK(level IN ('raid0','raid1','raid5','raid6','raid10','linear')),
  device TEXT NOT NULL,            -- /dev/md0
  filesystem TEXT NOT NULL DEFAULT 'ext4',
  mount_point TEXT NOT NULL DEFAULT '',
  state TEXT NOT NULL CHECK(state IN ('planned','creating','active','degraded','failed','removed')),
  created INTEGER NOT NULL,
  created_by TEXT REFERENCES users(id)
);
CREATE TABLE storage_pool_members(
  pool_id TEXT NOT NULL REFERENCES storage_pools(id) ON DELETE CASCADE,
  device TEXT NOT NULL,            -- /dev/loop20
  role TEXT NOT NULL CHECK(role IN ('active','spare','failed')),
  size_bytes INTEGER NOT NULL DEFAULT 0,
  added INTEGER NOT NULL,
  PRIMARY KEY(pool_id, device)
);
CREATE TABLE storage_pool_intents(
  id TEXT PRIMARY KEY,
  pool_id TEXT,
  operation TEXT NOT NULL,         -- create|add-spare|fail-device|remove-device|grow|scrub|delete
  payload TEXT NOT NULL DEFAULT '{}',
  state TEXT NOT NULL CHECK(state IN ('pending','running','succeeded','failed','rejected')),
  requested INTEGER NOT NULL,
  requested_by TEXT REFERENCES users(id),
  started INTEGER, finished INTEGER,
  detail TEXT NOT NULL DEFAULT ''
);
```

## 체크리스트

### A. 서버 (rust)
- [ ] A1. `db.rs` migrate_64_to_65 + SCHEMA_VERSION=65
- [ ] A2. `storage_pools.rs` 신규: intent 검증 로직 (순수 함수 우선, 테스트 가능)
  - [ ] level별 최소 디바이스 수 (raid1>=2, raid5>=3, raid6>=4, raid10>=4)
  - [ ] 시스템 디스크 보호: 루트 fs가 올라탄 디바이스는 절대 멤버로 못 받음
  - [ ] 이미 다른 풀의 멤버인 디바이스 거부
  - [ ] 사용 가능 용량 계산 (SHR식 혼합 크기 대응)
- [ ] A3. `/api/v2/admin/storage/pools` GET/POST, `/pools/{id}` DELETE
- [ ] A4. `/api/v2/admin/storage/devices` GET — 후보 디바이스 목록(에이전트 관찰값)
- [ ] A5. `/api/v2/admin/storage/intents` GET — 진행 상황
- [ ] A6. security_advisor에 `pool-degraded` critical finding
- [ ] A7. 유닛 테스트 + 변이 검증

### B. 호스트 에이전트 (python)
- [ ] B1. `scripts/storage_pool_agent.py` — allowlist 실행기
- [ ] B2. 디바이스 인벤토리 수집 (lsblk -J, 루트 디바이스 제외)
- [ ] B3. systemd timer/service 유닛
- [ ] B4. loop 기반 통합 테스트 (생성/degraded/리빌드)

### C. UI/UX (상용 수준이 목표)
- [ ] C1. 관리자 > 저장소 탭에 풀 카드 (용량 막대, 멤버 디스크 그리드, 상태 배지)
- [ ] C2. 풀 생성 위저드: 디스크 선택 → RAID 레벨 추천 → 용량 미리보기 → 확인
  - 레벨별 "사용 가능 / 이중화로 소비" 용량을 **선택 즉시** 보여줄 것
- [ ] C3. degraded 시 UI에서 바로 "교체 디스크 지정" 유도
- [ ] C4. i18n ko/en
- [ ] C5. 파괴적 연산은 풀 이름 타이핑 확인

### D. 검증
- [ ] D1. loop 8개로 raid5 생성 → 파일 쓰기 → 1개 fail → degraded 감지 → 교체 → 리빌드 완료
- [ ] D2. 시스템 디스크를 멤버로 넣으려는 시도가 거부되는지
- [ ] D3. 제품 회귀 + 보안 회귀
- [ ] D4. 스키마 65 마이그레이션 왕복

## UX 원칙 (사용자 요청: 상용 수준인지 계속 점검)

1. **용량이 먼저 보여야 함.** RAID 레벨을 고르라고 하기 전에 "이 조합이면 몇 TB 쓸 수 있는지"를 보여줌. 시놀로지 SHR 위저드의 핵심이 이것.
2. **파괴적 연산은 이름 타이핑.** 체크박스는 실수로 눌림.
3. **에이전트 미동작을 숨기지 않음.** intent가 pending으로 60초 넘으면 UI에 "호스트 에이전트 응답 없음" 명시.
4. **degraded는 대시보드 최상단.** 디스크 하나 죽었는데 사용자가 모르는 상황이 최악.


---

## 구현 결과 (2026-08-31)

### 완료

| 항목 | 상태 | 근거 |
|---|---|---|
| A1 스키마 65 | 완료 | storage_pools / storage_pool_members / storage_pool_intents |
| A2 검증 로직 | 완료 | `storage_pools.rs` 23개 유닛 테스트 통과 |
| A3~A5 API | 완료 | GET pools/preview, POST create/add-spare/fail-device/remove-device/scrub/delete |
| A6 advisor | 완료 | storage-pool-degraded / -failed / -agent-not-running |
| B1~B3 호스트 에이전트 | 완료 | `scripts/storage_pool_agent.py` + systemd 유닛 |
| B4 loop 통합 테스트 | 완료 | 12/12 실물 RAID5 검증 |
| C1~C5 UI | 완료 | 풀 카드, 생성 위저드, 교체 흐름, 삭제 확인, ko/en |

### 실물 RAID5 통합 검증 (loop 5개, 각 512MB)

```
inventory-refuses-system-disk      pass
agent-refuses-system-disk          pass
raid5-created                      /dev/md0 at /srv/shnas-pools/tank
pool-row-active                    active
data-written                       4194304 bytes
initial-resync-complete            array fully redundant
survived-disk-failure              data intact
degraded-detected                  degraded
replacement-added                  /dev/loop18
rebuild-completed                  pool active, data intact
delete-refuses-foreign-mount       pass
teardown                           array stopped, members wiped
```

### 통합 테스트가 잡은 실제 결함 2건

**1. 풀 멤버가 시스템 디스크로 오판됨**

`root_backing_devices()`가 마운트된 디바이스의 부모 체인 전체를 보호했는데,
`/dev/md0`이 마운트되면 lsblk가 멤버들(`loop15/16/17`)을 부모로 보고합니다.
그 결과 `fail-device`가 `system-device:/dev/loop16`으로 거부됐습니다.
즉 **디스크 교체가 원리적으로 불가능한 상태**였습니다.

수정: 보호 체인 계산에서 shNAS가 관리하는 마운트 베이스(`/srv/shnas-pools/`) 하위는 제외.
루트·/boot 등 그 외 모든 마운트는 여전히 체인 전체가 거부됩니다.

**2. 초기 resync 중에는 이중화가 없음**

갓 만든 RAID5는 초기 resync가 끝나기 전까지 실제 이중화가 없고,
mdadm은 그 구간에 멤버 fail을 거부합니다(`array will be failed`).
UI가 이를 "정상"으로 표시하면 거짓말이 됩니다.

대응: 에이전트가 `array_progress()`로 `/proc/mdstat`의 resync/recovery 진행률을
인벤토리에 함께 publish합니다.

### 변이 검증

| 변이 | 결과 |
|---|---|
| `found.system` 가드 삭제 | `parent_disk_of_root_...` 실패 ✅ |
| failed/degraded 코드 통합 | (진행 중 기록) |

⚠️ 정직성 기록: 첫 변이 시도에서 시스템 가드를 지웠을 때 `in_use` 가드가 대신 막아
**에러 코드만 바뀌고 디바이스는 여전히 거부**됐습니다. 즉 원래 테스트로는 시스템 가드를
분리 검증하지 못했습니다. 마운트되지 않은 부모 디스크 케이스를 추가해서야
가드가 독립적으로 필요함을 증명할 수 있었습니다.

### 남은 작업

- [ ] systemd 타이머 실제 설치 (`deploy/systemd/` → `/etc/systemd/system/`)
- [ ] 프로덕션 이미지 빌드 + 스키마 65 배포
- [ ] 제품/보안 회귀 게이트
- [ ] 풀을 실제 데이터 경로로 승격하는 흐름(현재는 풀 생성/관리까지)

---

## 프로덕션 배포 검증 (r171, 2026-08-31 03:45~03:49 KST)

이미지 `shnas-rust:all-features-20260831-r171-storage-pools`, 스키마 65, 7 컨테이너.
제품 회귀 68/68, 보안 회귀 pass. 웹 자산 md5 이미지-체크아웃 일치 확인.

실제 프로덕션 API를 통해 전 과정 검증:

| 검증 | 실측 결과 |
|---|---|
| 미인증 요청 | 401 |
| 스냅샷 | 적격 5, 추천 raid6, 에이전트 8초 전 (stale=false) |
| 용량 미리보기 | raw 1.5GiB → usable 1GiB, redundancy 512MiB, wasted 0 |
| 시스템 디스크 요청 | `storage-pool-system-device` 400 |
| 풀 생성 | 요청 200 → 에이전트가 `/dev/md0` 생성, ext4, `/srv/shnas-pools/probe-pool` 마운트 |
| 8MiB 데이터 쓰기 | md5 `d0ebc383184a281b287676b85e13c391` |
| 디스크 1개 고장 | `[3/2] [U_U]`, **데이터 md5 동일** |
| degraded 감지 | 풀 상태 degraded, advisor `storage-pool-degraded` critical, 점수 46 → 21 |
| 디스크 교체 | `loop18` 추가 → 리빌드 93.6% → `[3/3] [UUU]` |
| 리빌드 후 | 상태 active, **데이터 md5 여전히 동일** |
| 삭제 오답 확인 | `storage-pool-confirmation-mismatch` 400 |
| 삭제 정답 확인 | 200 → 배열 해체, 상태 removed |

### 프로덕션 검증이 잡은 결함 3건째: 상태 반영 지연

**증상**: `fail-device` 직후 배열은 `[3/2] [U_U]`인데 풀 상태가 `active`,
advisor도 조용했습니다.

**원인**: `main()`에서 `sync_pool_states()`가 `process()` **앞에서만** 호출됐습니다.
intent가 배열을 바꾼 결과는 다음 타이머 주기(최대 30초)까지 반영되지 않았습니다.
디스크가 죽었는데 30초간 UI가 "정상"이라고 말하는 상태였습니다.

**수정**: intent 처리 후에 한 번 더 동기화. 실측으로 같은 실행 주기 안에
degraded 전환 + advisor critical 보고 확인.

이 결함은 유닛 테스트로는 잡히지 않았습니다. 격리 테스트는 각 단계를 개별 에이전트
실행으로 나눠 호출했기 때문에 순서 문제가 드러나지 않았고, 프로덕션에서 UI가 실제로
무엇을 보여주는지 확인했을 때만 보였습니다.

### 변이 검증 결과

| 변이 | 결과 |
|---|---|
| `found.system` 가드 삭제 | `parent_disk_of_root_...` 실패 ✅ |
| stuck-intent finding 삭제 | `security_advisor_reports_degraded_pools...` 실패 ✅ |
| failed/degraded 코드 통합 | 컴파일 실패 — 검증 불가로 기록 (타입 추론 오류, 테스트 유효성과 무관) |

### 운영 현황

- systemd 타이머 `shnas-storage-pool.timer` 활성 (30초 주기)
- 에이전트 `/usr/local/libexec/shnas/storage_pool_agent.py`
- 개발/테스트용 loop 디바이스 5개 (`/dev/loop15`~`19`, 각 512MB 스파스, 실사용 4KB)
- 물리 디스크는 여전히 `/dev/sda` 1개 — 풀 기능은 동작하지만 실제 이중화에는 디스크 추가 필요

### 아직 남은 것

- 풀을 shNAS **데이터 경로로 승격**하는 흐름. 현재는 풀 생성·관리·복구까지이고,
  `/srv/shnas-pools/<name>` 을 홈/팀 폴더 저장소로 쓰게 만드는 단계는 미구현
- RAID 확장(grow), 핫스페어 자동 투입

---

## r172 — 풀을 실제 데이터 경로로 승격 (attach)

r171까지는 풀을 만들고 고칠 수 있었지만, 만든 풀에 파일이 놓이지는 않았습니다.
r172는 그 마지막 연결을 붙입니다.

### 왜 재시작이 필요한가 (실측)

컨테이너 마운트 전파를 먼저 측정했습니다.

```
docker inspect shnas-web --format '...propagation={{.Propagation}}'
→ /home/ubuntu/my/shNAS/data -> /data propagation=rprivate
```

`rprivate`이므로 호스트에서 `data/` 하위에 새로 마운트해도 이미 실행 중인
컨테이너의 마운트 네임스페이스에는 전달되지 않습니다. 실증했습니다.

| 대상 | 마커 파일 |
|---|---|
| 실행 중인 `shnas-web` | 안 보임 (빈 디렉터리) |
| 새로 만든 컨테이너 | 정상 읽힘 |

그래서 attach는 두 단계 상태를 가집니다. 마운트는 성공했지만 실행 중인 서비스가
못 보는 구간을 `awaiting-restart`로 정직하게 표시하고, UI가 해결 명령까지 같이
보여줍니다. 여기서 `visible`이라고 거짓 보고하면 팀 폴더를 만들었는데 파일이
사라지는 것처럼 보이는 상황이 됩니다.

판정 방법은 마운트 테이블 비교가 아니라 **실제 읽기 확인**입니다. 호스트가 마커를
쓰고 `docker exec shnas-web cat`으로 토큰이 일치하는지 봅니다. 마운트 테이블은
전파 경계를 알려주지 않으므로 이 방법만 신뢰할 수 있습니다.

### 경로 제약

attach 경로는 `teams/` 접두사만 허용합니다. 이유는 두 가지입니다.

- `team_folders.storage`가 `teams/<storage>`로 해석되므로, 풀을 `teams/` 하위에
  두면 기존 경로 로직(`auth::scope_root`)을 건드리지 않고 승격됩니다.
- `homes/`와 `shared/`는 서버가 관리하는 트리입니다. 그 위에 배열을 마운트하면
  기존 파일이 이동되는 게 아니라 **가려집니다**. 데이터 손실처럼 보이는 사고입니다.

### 안전 가드

| 상황 | 결과 |
|---|---|
| 두 풀이 같은 경로를 노림 | `storage-pool-attach-occupied` |
| `teams/` 밖 경로 | `storage-pool-attach-path-rejected` |
| 팀 폴더가 남은 풀 detach | `storage-pool-attach-in-use` |
| `visible` 아닌 풀에 폴더 생성 | `storage-pool-attach-not-visible` |
| 행이 visible이라 말하지만 디렉터리 없음 | 같은 코드로 거부 (행을 믿지 않고 실제 확인) |

마지막 항목이 중요합니다. `create_folder`는 DB 상태만 보지 않고
`config.root.join(attach_path).is_dir()`로 지금 도달 가능한지 확인합니다.

### 스키마 66

```sql
ALTER TABLE storage_pools ADD COLUMN attach_path TEXT NOT NULL DEFAULT '';
ALTER TABLE storage_pools ADD COLUMN attach_state TEXT NOT NULL DEFAULT 'detached'
  CHECK(attach_state IN ('detached','attaching','visible','awaiting-restart','failed'));
ALTER TABLE storage_pools ADD COLUMN attach_checked INTEGER NOT NULL DEFAULT 0;
ALTER TABLE team_folders ADD COLUMN pool_id TEXT REFERENCES storage_pools(id) ON DELETE SET NULL;
CREATE INDEX team_folders_pool_idx ON team_folders(pool_id);
```

### 사용자 관점

팀 폴더 생성 다이얼로그는 풀이 붙어 있을 때만 저장 위치 선택을 보여줍니다.
풀이 없으면 기존의 이름 한 칸 그대로입니다. 세팅이 늘어나서 평소 흐름이
복잡해지는 걸 막기 위한 선택입니다.

### 구현 중 잡은 결함

`json!` 매크로 안에 브레이스 블록을 써서 팀 폴더 수를 세려 했는데, 그 위치의
`{...}`는 Rust 블록이 아니라 JSON 오브젝트로 파싱됩니다. 컴파일이 막혀서 발견했고,
카운트를 매크로 밖에서 미리 계산하도록 고쳤습니다.

### r172a — attach가 CHECK 제약에 막혀 있던 결함

실물 검증에서 잡았습니다. 유닛 테스트는 전부 통과했는데 프로덕션에서 attach가
400을 냈습니다.

```
attach default -> 400
CHECK constraint failed: operation IN ('create','add-spare','fail-device',
                                      'remove-device','scrub','delete')
```

스키마 66이 `storage_pools`에 attach 컬럼은 추가했지만,
`storage_pool_intents.operation`의 CHECK 목록은 attach 이전 6개 그대로였습니다.
즉 **의도한 가드가 아니라 제약이 요청을 거부**하고 있었습니다.

유닛 테스트 31개가 이걸 놓친 이유는 명확합니다. 그 테스트들은 `can_attach`,
`attach_path` 같은 순수 함수만 검증하고 DB를 건드리지 않았습니다. 경로 가드는
제대로 동작했고(아래 참고) 그래서 통과했습니다.

```
GUARD outside-teams -> 400 storage-pool-attach-path-rejected
GUARD traversal     -> 400 storage-pool-attach-path-rejected
```

SQLite는 CHECK 변경을 지원하지 않으므로 스키마 67에서 테이블을 재작성했습니다.
기존 행은 그대로 옮기고 인덱스 2개를 복원합니다.

#### 변이 검증

추가한 테스트가 실제로 이 결함을 잡는지 확인했습니다.

| 변이 | 결과 |
|---|---|
| 67 CHECK에서 `'attach','detach'` 삭제 | `attach_and_detach_intents_are_accepted_by_the_schema` 실패 ✅ |
| 원본 복원 | 통과 ✅ |

실패 메시지가 원인을 그대로 말해줍니다.

```
schema rejected attach: CHECK constraint failed:
  operation IN ('create','add-spare','fail-device','remove-device','scrub','delete')
```

교훈은 순수 함수 테스트만으로는 스키마 제약과 코드 경로의 불일치를 못 잡는다는
것입니다. API가 실제로 쓰는 값을 DB에 넣어보는 테스트가 필요했습니다.

### r172b — 실물 검증에서 잡은 결함 3건

attach 흐름을 프로덕션에서 끝까지 돌려보니 유닛 테스트가 통과한 코드에서 결함이
세 개 더 나왔습니다. 셋 다 컴파일과 순수 함수 테스트를 모두 통과한 상태였습니다.

#### 1. API가 컨테이너 경로를 호스트 에이전트에 보냄

```
attach|failed|data-root-missing:/data
```

API는 컨테이너 안에서 데이터 루트를 `/data`로 봅니다. 그 값을 intent payload에
담아 보냈고, 호스트에서 도는 에이전트에는 그런 경로가 없습니다.

두 곳을 고쳤습니다. API는 더 이상 `data_root`를 보내지 않고(컨테이너 지역 정보를
호스트에 전달하는 것 자체가 잘못), 에이전트는 payload 값을 자문으로만 취급해
절대 경로이고 실재하며 `/data`가 아닐 때만 채택합니다.

#### 2. 실패한 attach가 재시도를 영구히 막음

```
attach retry -> 409 storage-pool-attach-occupied
```

API는 UI에 진행 상태를 보여주려고 intent를 넣기 전에 풀을 `attaching`으로
표시합니다. 그런데 에이전트가 거부했을 때 그 상태를 되돌리지 않았습니다. 그러면
점유 검사가 자기 자신의 행을 세어서 **모든 재시도가 occupied로 거부**됩니다.

두 방향으로 고쳤습니다. 에이전트는 실패 시 `attaching`을 `failed`로 되돌리고,
점유 쿼리는 `failed`도 `detached`와 함께 제외합니다. 거부된 attach는 경로를
점유하지 않으니까요.

#### 3. r171에서 고친 결함이 attach 경로에서 재발

```
fail-device|failed|system-device:/dev/loop17
```

r171에서 이미 고친 문제입니다. 마운트된 배열의 부모 체인을 따라가면 lsblk가 멤버를
부모로 보고하므로, 자기 풀의 멤버가 시스템 디스크로 오인됩니다. 당시 예외는
`/srv/shnas-pools/` 하나만 알고 있었습니다.

attach가 생기면서 풀은 `data/teams/<name>`에도 마운트됩니다. 그 위치가 예외
목록에 없어서 **디스크 교체가 다시 불가능**해졌습니다. 예외를 단수에서 복수
prefix로 바꿔 두 위치를 모두 포함시켰습니다.

### 프로덕션 실측 결과

loop 디바이스 3개로 RAID5를 만들고 웹 API만 써서 전 과정을 돌렸습니다.

| 단계 | 측정값 |
|---|---|
| 풀 생성 | `/dev/md0` active, `[3/3] [UUU]` |
| attach | `awaiting-restart` (컨테이너가 아직 못 봄) |
| 컨테이너 재생성 | `visible` 자동 전환, `lost+found` 확인 |
| 팀 폴더 생성 | `storage=attachtank/<id>`, `stat -c %m` = 풀 마운트 |
| 4MiB 업로드 | md5 `806f2349...`, ETag가 `0x400000` 보고 |
| 디스크 1개 고장 | `loop17[3](F)`, `[3/2] [UU_]`, md5 동일 |
| 제거 + 교체 | `loop18[3]`, 리빌드 후 `[3/3] [UUU]` |
| 리빌드 후 | md5 동일, 풀 `active / visible` 자동 복귀 |
| 폴더 있는 채로 detach | 409 `storage-pool-attach-in-use` |

`awaiting-restart`가 실제로 정확한 판정이라는 것도 측정으로 확인했습니다.

| 관점 | 결과 |
|---|---|
| 호스트 `findmnt` | `/dev/md0 ... ext4` |
| 실행 중 컨테이너 `ls` | 빈 디렉터리 |
| 재생성 후 컨테이너 `ls` | `lost+found` |

### 다운로드 경로에 대한 정정

앱 서버(56534)에 직접 GET하면 본문이 0바이트로 옵니다. 처음엔 결함으로 의심했지만
응답 헤더를 보니 정상 동작이었습니다.

```
x-accel-redirect: /__shnas_data__/teams/attachtank/<id>/pooltest.bin
etag: "18d0ae7ab9c8f92c-400000-18d0ae7abbd19851"
content-length: 0
```

큰 파일을 애플리케이션 프로세스로 복사하지 않고 nginx sendfile에 위임하는 설계라,
본문은 게이트웨이가 채웁니다. ETag의 `400000`이 정확히 4MiB이고, nginx의 alias가
`/home/ubuntu/my/shNAS/data/`라 X-Accel 경로가 풀 마운트로 해석됩니다. 그 경로의
파일 md5가 업로드한 값과 같다는 것까지 확인했습니다.

---

## r173 — 용량 확장(grow)과 핫스페어

상용 NAS에서 가장 많이 쓰는 저장소 작업입니다. 디스크를 사서 꽂고 용량을 늘리는 것.
r172까지는 풀을 만들고 고칠 수 있었지만 크기를 바꿀 수는 없었습니다.

### 확장 결과를 먼저 보여줍니다

reshape는 몇 시간이 걸리고 중간에 되돌릴 수 없습니다. 그래서 커밋 전에 결과를
계산해 보여주는 `grow-preview` 엔드포인트를 따로 뒀습니다. UI는 미리보기를 받기
전까지 확장 버튼을 비활성으로 두고, 디스크 선택이 바뀌면 다시 비활성으로 돌립니다.

실측 예시 (512MB loop 디스크 3개 RAID5 → 4개):

```
before: usable 1073741824  raw 1610612736  redundancy 536870912
after : usable 1610612736  raw 2147483648  redundancy 536870912
gained: 536870912
```

### 거부하는 확장

| 상황 | 코드 | 이유 |
|---|---|---|
| raid0 / raid10 | `grow-unsupported` | 에이전트가 reshape하지 않음. raid0은 reshape 중 보호할 이중화가 없고, raid10 reshape는 mdadm 제약이 많아 약속할 수 없음 |
| degraded 상태 | `grow-degraded` | reshape는 배열이 여유 없이 보내는 가장 긴 시간. 이미 멤버가 빠진 상태에서 시작하면 추가 고장 하나로 전부 잃음 |
| 용량이 안 늘어남 | `grow-no-gain` | mdadm은 패리티 배열을 가장 작은 멤버 기준으로 잡음. 100GiB 3개에 10GiB를 넣으면 mdadm은 받아들이지만 usable이 200GiB에서 30GiB로 **줄어듦**. 몇 시간 reshape 끝에 공간이 줄어드는 걸 에러로 말하는 게 정직함 |
| raid1 확장 | `grow-no-gain` | 미러는 사본을 늘려도 usable이 안 변함. 이중화를 높이려면 add-spare를 씀 |
| 시스템 디스크 | `system-device` | 실측 확인 |
| 이미 다른 풀 소유 | `device-claimed` | 실측 확인 |

### 파일시스템 확장은 별개 단계입니다

mdadm reshape는 블록 디바이스만 커집니다. 파일시스템을 늘리지 않으면 추가 용량이
아무 호출자에게도 안 보이고, 이는 grow가 조용히 실패한 것과 구분이 안 됩니다.
에이전트가 파일시스템 종류를 읽어 맞는 도구를 씁니다.

| 파일시스템 | 도구 | 제약 |
|---|---|---|
| ext2/3/4 | `resize2fs` | 마운트 여부 무관 |
| xfs | `xfs_growfs` | 마운트된 상태만 가능 |
| btrfs | `btrfs filesystem resize max` | 마운트된 상태만 가능 |

reshape가 백그라운드로 도는 동안은 파일시스템을 늘릴 수 없으므로,
`filesystem: pending-reshape`와 진행률을 반환하고 다음 주기로 넘깁니다. 끝났다고
주장하지 않습니다.

### 핫스페어를 확장과 분리했습니다

UI에서 둘은 비슷해 보이지만 용량에 반대로 작용합니다. 확장은 용량을 늘리고,
스페어는 디스크 하나를 용량에서 빼서 대기시킵니다.

`plan_spare`는 복구할 수 없는 레벨을 거부합니다. raid0이나 linear에 스페어를 붙이면
디스크 하나를 소비하면서 생존성은 전혀 바뀌지 않습니다. `spare-not-redundant`로
거부하고 UI가 그 이유를 설명합니다.

### 같은 결함이 세 번째로 나오기 전에 구조를 바꿨습니다

grow도 프로덕션에서 CHECK 제약에 막혔습니다. attach(스키마 66)와 **완전히 같은
결함**입니다.

```
GROW -> 400 CHECK constraint failed:
  operation IN ('create','add-spare','fail-device','remove-device','scrub','delete','attach','detach')
```

두 번 같은 실수가 나왔으니 개별 수정으로는 부족합니다. 연산 목록을 단일 진실
소스로 만들었습니다.

- `POOL_OPERATIONS`가 유일한 선언
- 스키마 68의 CHECK는 `operation_sql_list()`로 **생성**됨 (하드코딩 아님)
- API의 `storage_pool_operate`는 `is_pool_operation`으로 검증
- 테스트가 선언된 모든 연산을 실제 DB에 넣어봄
- 테스트가 호스트 에이전트의 allowlist와 집합 비교

#### 변이 검증

| 변이 | 결과 |
|---|---|
| `POOL_OPERATIONS`에만 연산 추가 (에이전트 미반영) | 에이전트 결합 테스트 실패 ✅ |
| 스키마 68 CHECK를 하드코딩해 `grow` 누락 | 스키마 결합 테스트 실패 ✅ |
| `plan_grow`의 no-gain 가드 삭제 | 관련 테스트 2건 실패 ✅ |

세 번째 변이는 정확히 두 개를 잡았습니다.

```
growing_a_mirror_adds_a_copy_not_capacity ... FAILED
growing_with_a_smaller_disk_is_refused_because_it_loses_capacity ... FAILED
```

첫 번째 변이에서는 스키마 테스트가 **통과**했습니다. 그 변이가 CHECK 생성까지 같이
바꾸기 때문이며, 두 테스트가 서로 다른 결합을 보고 있다는 뜻입니다. 스키마 쪽은
두 번째 변이로 따로 확인했습니다.

### r173b — 확장했는데 용량이 안 늘어난 결함

실물 검증에서 잡았습니다. 유닛 테스트 41개와 회귀 68/68이 전부 통과한 상태였습니다.

확장은 성공했고 배열은 커졌는데 파일시스템이 그대로였습니다.

| 측정 대상 | 값 |
|---|---|
| 확장 전 배열 | 1069547520 |
| 확장 후 배열 | 1604321280 |
| 파일시스템 | 985.5M (변화 없음) |

intent는 `succeeded`였습니다. 실행 로그를 보면 원인이 그대로 나옵니다.

```
add       code=0  mdadm: added /dev/loop18
reshape   code=0
resize2fs code=0  The filesystem is already 261120 (4k) blocks long.  Nothing to do!
```

`resize2fs`가 **exit 0으로 성공을 보고**했습니다. `mdadm --grow`는 reshape를 큐에
넣으면 바로 반환하므로, 그 직후 실행된 resize2fs가 본 배열은 아직 옛 크기였습니다.

성공 코드를 그대로 믿었기 때문에 재시도 경로도 없었습니다. 사용자 입장에서는
디스크를 꽂고 확장을 눌렀는데 용량이 그대로인 상태입니다.

#### 수정

`op_grow`는 이제 파일시스템을 건드리지 않고 `pending-reshape`로 보고합니다. 대신
에이전트가 매 주기 배열 크기와 파일시스템 크기를 비교해 격차가 있으면 늘립니다.
reshape가 언제 끝나든 다음 주기가 알아서 메우므로 self-correcting입니다.

메타데이터 때문에 파일시스템은 항상 원시 디바이스보다 조금 작으므로, 64MiB를 넘는
격차만 실제 부족으로 봅니다. reshape가 진행 중이면 손대지 않습니다.

#### 수정 검증 (두 번째 확장으로 실측)

| 시점 | 배열 | 파일시스템 |
|---|---|---|
| reshape 중 | 1604321280 | 1559207936 |
| reshape 완료 | 2139095040 | 1559207936 |
| 다음 에이전트 주기 | 2139095040 | **2085593088** |

확장 두 번(3→4→5 멤버)을 거친 뒤 마커 파일 md5가 `5bdd1170...`로 동일했고,
풀은 1GiB에서 1.9GiB가 됐습니다. DB 멤버 수도 5로 정확합니다.

#### 변이 검증

| 변이 | 결과 |
|---|---|
| `op_grow`에서 다시 인라인 resize | `grow_reports_the_filesystem_as_pending_not_done` 실패 ✅ |

실패 메시지가 이유를 그대로 말합니다.

```
op_grow must not extend the filesystem inline; the reshape is still running
```

이 테스트는 호스트 스크립트의 소스를 읽어 계약을 검사합니다. Rust 스위트가 파이썬
에이전트를 실행할 수 없으므로, 동작을 직접 확인할 수 없는 부분은 계약으로 고정하는
방식을 택했습니다. 파일을 못 읽는 환경에서는 통과가 아니라 "검증 못 함"을 출력합니다.
