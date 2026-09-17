# shNAS Competitive Performance Strategy

> 작성일: 2026-08-24 KST  
> 프로젝트: `/home/ubuntu/my/shNAS`  
> 기준 브랜치: `rewrite/rust-full-20260807`  
> 범위: **하드웨어 차이를 제외한 소프트웨어·아키텍처 경쟁력**  
> 목표: 경쟁 프로젝트를 모방하는 것이 아니라, 그들의 강점을 측정 기준으로 삼고 **더 짧은 hot path, 더 적은 복사/락/DB 왕복, 더 강한 correctness**를 갖는 shNAS 고유 구조로 동일 조건에서 성능 우위를 만든다.

---

## 0. 이 문서의 역할

이 문서는 KaraDAV, ownCloud Infinite Scale(oCIS), SFTPGo, Seafile, OxiCloud, File Browser, Nextcloud 등의 구현을 복제하기 위한 계획서가 아니다.

이 프로젝트들을 **비교 기준(reference competitors)** 으로 사용한다.

- 경쟁 프로젝트의 소스 구조를 그대로 따라 만들지 않는다.
- 특정 프로젝트의 benchmark 숫자를 shNAS 성능으로 추정하지 않는다.
- 동일 하드웨어, 동일 filesystem, 동일 데이터셋, 동일 concurrency, 동일 프로토콜 조건의 실측 결과만 사용한다.
- 경쟁 프로젝트보다 빠르다는 표현은 contemporaneous A/B benchmark에서 검증된 workload에만 사용한다.
- 경쟁자가 이미 빠른 이유는 분석하되, shNAS에 더 적합한 구조가 있으면 더 짧고 단순한 경로를 선택한다.

최종 목표는 단순히 "Nextcloud보다 빠른 NAS"가 아니다.

**shNAS를 self-hosted storage/file-service 계열에서 software architecture 기준 최상위 성능군으로 만들고, 비교 가능한 핵심 workload에서는 선택한 경쟁군의 최고 결과보다 우위가 확인될 때까지 최적화를 계속한다.**

---

# 1. 목표 정의: 따라잡기가 아니라 구조적 우위

## 1.1 핵심 원칙

shNAS의 성능 전략은 다음 한 문장으로 요약한다.

> **stable read는 가능한 한 zero-DB / zero-global-lock / zero-payload-copy에 가깝게 만들고, mutation은 correctness를 보존하는 최소 transaction과 bounded durability protocol로 처리한다.**

경쟁 프로젝트보다 우위를 만들기 위해 기능을 삭제하거나 보안/내구성을 약화하지 않는다.

성능 우위는 다음 세 가지가 동시에 만족될 때만 인정한다.

1. latency/throughput 실측 우위
2. CPU/RSS/DB/lock/copy 비용 우위
3. crash recovery/security/durability invariant 유지

## 1.2 비교 대상의 역할

| 프로젝트/계열 | shNAS가 비교할 이유 | 모방하지 않을 부분 |
|---|---|---|
| KaraDAV | WebDAV small-file/metadata 기준점 | PHP/KaraDAV 내부 구조 자체 |
| oCIS | 현대적 cloud storage/control plane 기준점 | 필요 이상의 microservice hop |
| SFTPGo | 전송 효율 및 resource efficiency 기준점 | 프로토콜/스토리지 모델의 직접 복제 |
| Seafile | sync 및 content-transfer 효율 기준점 | 전용 object/chunk 모델의 무조건적 도입 |
| OxiCloud | Rust 기반 고성능 self-hosted cloud 비교군 | 구현 세부사항의 복제 |
| File Browser | 작은 단일 서비스의 단순성/응답성 기준점 | 기능 축소를 통한 단순화 |
| Nextcloud | 범용 self-hosted cloud의 대표적인 하한/기능 기준 | PHP 앱 구조 및 요청 경로 |

이 목록은 고정 순위표가 아니다. 공개 프로젝트의 상태가 바뀌면 benchmark 대상도 갱신한다.

---

# 2. shNAS가 가져갈 고유 아키텍처 우위

## 2.1 Control Plane과 Data Plane의 극단적 분리

```text
Client
  │
  ├─ metadata / auth / policy ──> shNAS Core
  │                                │
  │                                ├─ Auth snapshot
  │                                ├─ ACL / quota
  │                                ├─ Metadata catalog
  │                                ├─ File identity
  │                                ├─ Mutation coordinator
  │                                └─ Durable event journal
  │
  └─ file bytes ────────────────> Nginx / Samba / kernel / filesystem
```

Rust는 정책과 정합성을 담당하고, 대용량 payload는 가능한 한 Rust application heap을 통과하지 않는다.

### 목표 hot path

#### HTTP GET

```text
request
→ auth snapshot
→ path/ACL resolve
→ metadata identity
→ X-Accel-Redirect
→ nginx sendfile
→ kernel page cache / ext4
```

#### WebDAV GET

```text
request
→ DAV auth snapshot
→ path/ACL resolve
→ X-Accel-Redirect
→ nginx/kernel data plane
```

#### Metadata read

```text
request
→ versioned in-memory state
→ filesystem/catalog read
→ response
```

stable read에서 DB가 반드시 필요하지 않다면 DB를 열지 않는 구조를 목표로 한다.

## 2.2 Zero global-lock hot path

HTTP, WebDAV, Sync의 정상 read path에서 process-wide blocking mutex를 사용하지 않는다.

허용 가능한 구조:

- immutable `Arc` snapshot
- version/generation 기반 cache
- sharded concurrent map
- atomics
- request-local state
- short lock이 필요한 경우에도 contention 시 request를 block하지 않는 observability path

전역 lock이 필요한 mutation coordinator는 read hot path와 분리한다.

## 2.3 Zero per-request initialization

다음을 정상 hot request마다 새로 생성하지 않는다.

- HTTP client
- TLS/client pool
- expensive regex/parser
- static config
- feature flag snapshot
- 사용자 identity snapshot
- 반복 prepared statement metadata

SQLite도 단순히 "빠른 DB"라는 이유로 매 request에서 connection/open/query를 반복하지 않는다.

## 2.4 Versioned authentication/authorization snapshot

보안을 약화하지 않으면서 read path의 DB 비용을 제거한다.

목표 구조:

```text
credential verification (cold path)
        ↓
verified credential key
        ↓
short-lived auth snapshot
        ↓
SessionUser + session_epoch + policy generation
        ↓
0-DB hot authentication
```

다음 이벤트는 cache invalidation 또는 generation 변경을 발생시킨다.

- password 변경
- account disable/retire
- role 변경
- session epoch 변경
- WebDAV credential revoke
- feature flag 변경
- ACL/team membership 변경

TTL만 믿는 구조보다 **generation + bounded TTL**을 우선한다.

## 2.5 Metadata fast path

PROPFIND, directory listing, search, sync status를 각각 별도 filesystem walk로 구현하지 않는다.

공통 file identity와 metadata catalog를 사용하고 다음을 최소화한다.

- `stat` 반복
- DB N+1 query
- full tree walk
- 동일 XML/JSON 데이터의 반복 materialization
- pathname canonicalization 반복

WebDAV PROPFIND의 목표는 한 번의 directory enumeration에서 필요한 metadata를 수집하고 response를 streaming하는 것이다.

## 2.6 Kernel-first byte transfer

대용량 read의 목표는 application throughput 자체가 아니라 **application이 병목에서 사라지는 것**이다.

우선순위:

1. Nginx `sendfile` / kernel path
2. Samba/native protocol data path
3. bounded streaming
4. application copy는 마지막 fallback

`io_uring`, `splice`, direct I/O 같은 기술은 이름만 보고 도입하지 않는다. 동일 workload에서 실제 CPU/latency/throughput 개선이 입증될 때만 채택한다.

## 2.7 Durability는 제거하지 않고 group/bounded commit으로 최적화

`fsync`를 무작정 삭제하지 않는다.

목표는:

- durable publication point 명확화
- 중복 sync 제거
- bounded group commit 가능성 측정
- file sync와 parent directory sync의 정확한 위치 정의
- crash matrix로 모든 최적화 검증

즉 "빠르지만 데이터가 날아갈 수 있는 서버"는 경쟁 우위로 인정하지 않는다.

---

# 3. 경쟁 성능 benchmark 표준

## 3.1 공정성 원칙

모든 경쟁 benchmark는 가능하면 다음을 동일하게 맞춘다.

- 같은 Oracle instance
- 같은 CPU allocation
- 같은 memory limit
- 같은 ext4 filesystem
- 같은 source/destination filesystem
- 같은 Docker/network mode
- 같은 synthetic dataset
- 같은 file size distribution
- 같은 concurrency
- 같은 warm/cold cache 조건
- 같은 protocol semantics
- 같은 durability 요구 수준

하드웨어가 다른 공개 benchmark는 참고자료로만 사용하고 release 판정에는 사용하지 않는다.

## 3.2 필수 workload family

### A. Control/API

- health
- capabilities
- authenticated metadata API
- directory listing
- pagination
- search

측정:

- p50 / p95 / p99
- requests/sec
- CPU/request
- RSS
- DB opens/request
- lock wait/request

### B. WebDAV metadata

- OPTIONS
- PROPFIND depth 0
- PROPFIND depth 1
- directory 10 / 100 / 1,000 / 10,000 entries
- HEAD
- ETag conditional request

### C. WebDAV small-file cycle

공통 synthetic dataset으로 다음 cycle을 반복한다.

```text
create/upload small files
→ PROPFIND/list
→ stat/HEAD
→ rename/move
→ delete
```

최소 dataset:

- 300 files
- 1,000 files
- 10,000 files

파일 크기 분포:

- 1 KiB
- 4 KiB
- 64 KiB
- mixed

### D. Large-file data plane

- 1 GiB GET
- 10 GiB GET
- concurrent GET x1/x4/x8/x16
- WebDAV GET
- HTTP X-Accel GET
- SMB read

측정:

- effective throughput
- CPU seconds/GiB
- context switches
- Rust payload bytes
- Nginx/Samba/kernel contribution
- p95 first-byte latency

### E. Upload/write

- 1 GiB PUT/upload
- 10 GiB PUT/upload
- concurrent x1/x4/x8
- overwrite
- resumable upload

측정:

- throughput
- fsync/fdatasync count
- commit latency
- CPU/GiB
- DB transaction count
- crash recovery

### F. Sync/change workload

- 1 file change in 100k tree
- 100 changes in 100k tree
- rename burst
- metadata-only change
- delete/create burst

목표는 전체 tree scan 없이 변경량에 비례하는 비용을 유지하는 것이다.

### G. Resource efficiency

같은 throughput에서:

- CPU usage
- RSS
- open fd
- DB opens/sec
- DB statements/sec
- syscalls/op
- context switches
- allocation rate

### H. Recovery under load

- SIGKILL during upload
- SIGKILL during metadata mutation
- restart under queued jobs
- DB WAL recovery

성능이 좋아져도 recovery correctness가 하나라도 깨지면 경쟁 gate는 실패다.

---

# 4. "훨씬 더 좋다"의 수치 정의

물리적인 network/disk ceiling에 도달한 workload와 application-limited workload를 구분한다.

## 4.1 Application-limited workload

선택한 경쟁군 중 **동일 조건 최고 결과(best competitor)** 대비 stretch target:

- p50 latency: **20% 이상 낮음**
- p95 latency: **20% 이상 낮음**
- p99 latency: **15% 이상 낮음**
- throughput/ops: **20% 이상 높음**
- CPU/op 또는 CPU/GiB: **20% 이상 낮음**
- steady-state RSS: **15% 이상 낮음** 또는 기능 차이를 설명할 수 있는 수준

모든 workload에서 동시에 이 숫자를 달성할 수 있다고 가정하지 않는다. 이 값은 **우위를 만들기 위한 stretch target**이며 실측으로 조정한다.

## 4.2 Hardware-ceiling workload

경쟁 프로젝트와 shNAS 모두 disk/network/kernel ceiling에 도달하면 throughput만으로 차이를 만들 수 없다.

이 경우 승리 기준을 다음으로 바꾼다.

- throughput: best competitor의 98% 이상
- application CPU/GiB: 20% 이상 낮음
- RSS: 15% 이상 낮음
- p95 first-byte latency: 더 낮거나 동등
- payload copy: 더 적음
- crash/durability guarantee: 동등 이상

즉 물리 한계를 이미 포화시킨 상대에게는 **같은 속도를 더 적은 CPU/RAM으로 내는 것**도 명확한 성능 우위로 본다.

## 4.3 Release minimum

"세계 최고" 같은 표현과 별개로, production release에서 최소한 다음은 지킨다.

- 현재 production stable 대비 모든 critical workload regression 없음
- contemporaneous A/B performance gate PASS
- error rate 증가 없음
- 211+ Rust regression suite PASS
- crash matrix PASS
- architecture lint PASS
- DB quick_check/schema/users 보존

---

# 5. 현재 r124 내부 기준선

r124는 같은 시점, 같은 host, 같은 schema54 private clone에서 exact r123과 10회 contemporaneous A/B를 수행했다.

| workload | r123 median | r124 median | 변화 |
|---|---:|---:|---:|
| health p50 | 74.80 ms | 3.64 ms | -95.1% |
| health p95 | 232.00 ms | 210.25 ms | -9.4% |
| health p99 | 315.13 ms | 243.32 ms | -22.8% |
| capabilities p50 | 4.91 ms | 4.00 ms | -18.5% |
| capabilities p95 | 239.86 ms | 206.76 ms | -13.8% |
| capabilities p99 | 326.36 ms | 272.36 ms | -16.5% |
| root p50 | 2.73 ms | 2.54 ms | -7.0% |
| root p95 | 168.21 ms | 161.22 ms | -4.2% |
| root p99 | 188.85 ms | 174.73 ms | -7.5% |
| root throughput | 14.76 MB/s | 15.31 MB/s | +3.7% |

이 결과는 **r124가 r123보다 빠르다는 내부 release evidence**다.

그러나 `/`의 small HTTP response throughput은 NAS large-file throughput을 의미하지 않는다. 경쟁 프로젝트에 대한 우위를 주장하려면 3장의 실제 NAS workload를 별도로 측정해야 한다.

---

# 6. 우선 최적화 연구 영역

## 6.1 WebDAV hot path

현재/향후 집중 영역:

- HTTP keep-alive 유지
- request당 DB open 제거
- auth snapshot hot cache
- global blocking lock 제거
- feature flag snapshot
- PROPFIND streaming
- directory metadata batch
- shared path resolution
- X-Accel GET offload 유지

목표는 authenticated WebDAV stable read에서 다음과 같은 비용 구조를 만드는 것이다.

```text
TCP connection reuse
+ auth cache hit
+ no DB open
+ no global mutex
+ one path resolve
+ one metadata read
+ kernel data plane
```

## 6.2 Metadata Core

- directory catalog와 filesystem metadata의 역할 분리
- change journal 기반 invalidation
- hot directory cache
- path-to-file-identity cache
- negative lookup cache는 짧고 generation-aware하게 제한
- N+1 DB/stat 제거

## 6.3 Protocol-independent mutation core

HTTP, WebDAV, Sync가 각각 별도 mutation semantics를 구현하지 않고 공통 core를 사용한다.

```text
validate
→ reserve quota
→ prepare journal
→ filesystem mutation
→ durable publication
→ catalog/event commit
→ release reservation
```

이를 통해 성능 최적화와 crash correctness를 한 곳에서 동시에 개선한다.

## 6.4 Adaptive scheduling/backpressure

고동시성에서 최고 throughput만 보는 대신 tail latency가 무너지는 지점을 제어한다.

- DB writer contention
- hashing/media jobs
- backup/archive jobs
- metadata burst
- upload commit burst

interactive request를 background job보다 우선하되 starvation은 방지한다.

---

# 7. Competitive Performance Gate

기존 `performance_gate.py`의 stable-vs-candidate regression gate와 별도로 경쟁 benchmark gate를 둔다.

개념적인 입력:

```text
competitor benchmark JSONs
       +
shNAS benchmark JSONs
       ↓
competitive_performance_gate
       ↓
PASS / FAIL + workload별 우위/열세 근거
```

출력에는 최소한 다음을 포함한다.

- competitor name/version/image digest
- shNAS image digest/binary hash
- host/kernel/filesystem 정보
- dataset manifest hash
- benchmark command/config hash
- warm/cold state
- p50/p95/p99
- throughput/ops
- CPU/RSS
- error rate
- winner per metric
- confidence/run count

### 판정 규칙

한 번의 최고 기록으로 승리 판정하지 않는다.

- 최소 5회, 기본 10회 반복
- median을 기본 release 비교값으로 사용
- p95/p99 변동성이 크면 추가 반복
- 실행 순서를 교차하여 시간대 drift 감소
- stable/competitor/shNAS를 같은 시간대에 측정
- background load가 의미 있게 달라지면 run 무효 처리 가능

---

# 8. 단계별 실행 계획

## C0. Benchmark foundation

- competitor matrix 정의
- reproducible synthetic dataset generator
- WebDAV small-file benchmark
- large-file benchmark
- CPU/RSS sampler
- dataset/config manifest hash
- competitive gate JSON format

완료 조건: 누구든 같은 host에서 같은 workload를 재현할 수 있어야 한다.

## C1. WebDAV zero-DB read path

- connection reuse
- auth generation/snapshot
- feature snapshot
- request DB open 제거
- global lock 제거
- PROPFIND allocation/streaming 개선

완료 조건: r124보다 실측 개선 + security invalidation test PASS.

## C2. Metadata-scale dominance

- 1k/10k/100k directory/tree benchmark
- stat/N+1 제거
- catalog-driven listing/search
- change량 비례 sync

완료 조건: metadata workload에서 best competitor 대비 stretch target에 접근하거나 초과.

## C3. Large-file data-plane dominance

- HTTP/WebDAV/SMB 1/10 GiB
- x1/x4/x8/x16 concurrency
- CPU/GiB 측정
- application payload copy 측정

완료 조건: hardware ceiling에서 동등 throughput + 더 낮은 application CPU, 또는 ceiling 미도달 시 더 높은 throughput.

## C4. Durable write dominance

- PUT/upload throughput
- bounded durability batching 연구
- sync count reduction
- crash matrix 확장

완료 조건: 데이터 손실 보장을 약화하지 않고 write throughput/commit latency 우위.

## C5. Long-run and mixed workload

- 1h/6h soak
- metadata + download + upload + background jobs 혼합
- memory growth
- fd leak
- DB busy
- tail latency

완료 조건: peak 성능이 아니라 sustained performance에서 우위.

## C6. Competitive release certification

선정 경쟁군의 exact version/image를 고정하고 최종 A/B 실행.

완료 조건:

- release regression gate PASS
- competitive gate 결과 보존
- correctness/security/crash gate PASS
- 열세 workload가 있으면 명시하고 다음 optimization target으로 남김

---

# 9. 절대 하지 않을 것

성능 경쟁을 이유로 다음을 하지 않는다.

- 경쟁 프로젝트 코드의 무분별한 복제
- benchmark에 유리하도록 기능/보안/durability 제거
- fsync 무조건 삭제
- production DB를 benchmark 데이터로 사용
- 실제 사용자 파일을 destructive benchmark에 사용
- ext4 production에서 Btrfs/ZFS native destructive command 실행
- 하드웨어가 다른 결과를 직접 성능 순위로 사용
- 한 번의 best run으로 승리 선언
- p50만 보고 p95/p99 숨기기
- CPU/RAM 사용량을 무시한 throughput 비교
- `target-cpu=native`를 일반 production 기본값으로 강제
- SQLite를 근거 없이 PostgreSQL/Redis로 교체
- Samba를 성능 명분으로 Rust에서 재구현
- OS/kernel 전체 재작성
- 사용자 기존 미커밋 변경을 reset/clean/stash로 덮어쓰기

---

# 10. 최종 성공 조건

shNAS의 경쟁 성능 목표가 달성됐다고 말하려면 다음이 모두 충족되어야 한다.

1. 동일 하드웨어 contemporaneous A/B에서 선택 경쟁군을 직접 측정한다.
2. control/API, WebDAV metadata, small-file, large-file, upload, resource efficiency를 모두 포함한다.
3. application-limited workload의 대부분에서 best competitor보다 의미 있는 latency/throughput 우위를 보인다.
4. hardware ceiling workload에서는 동등한 속도를 더 적은 CPU/RAM으로 달성한다.
5. p50뿐 아니라 p95/p99에서도 우위를 유지한다.
6. error rate와 correctness가 악화되지 않는다.
7. crash recovery/durability/security test를 모두 통과한다.
8. 결과를 image digest, binary hash, dataset hash와 함께 재현 가능한 evidence로 남긴다.

이 조건을 통과하기 전에는 "경쟁 프로젝트보다 무조건 빠르다" 또는 "최고 성능이다"라고 보고하지 않는다.

통과한 뒤에도 benchmark와 경쟁 버전을 고정해 결과 범위를 명확히 표시한다.

---

# 11. 장기 아키텍처 목표

최종적으로 shNAS는 다음 특성을 가진다.

```text
                     shNAS
                       │
          ┌────────────┴────────────┐
          │                         │
   Ultra-thin Control Path     Kernel-first Data Path
          │                         │
  auth generation snapshot     nginx sendfile
  ACL/quota snapshot           Samba/native SMB
  metadata identity            bounded DAV streaming
  catalog/event journal        filesystem/page cache
          │                         │
          └────────────┬────────────┘
                       │
              Durable Mutation Core
                       │
        SQLite WAL + StorageBackend + ext4
```

핵심 성능 특성:

- stable read의 DB 의존 최소화
- request당 object/client 초기화 제거
- global lock 없는 read hot path
- metadata work를 변경량에 비례시킴
- payload copy를 kernel/data-plane으로 이동
- mutation durability 비용을 명시적으로 관리
- background work가 interactive tail latency를 침범하지 않음
- benchmark가 architecture decision을 결정함

**경쟁 프로젝트는 목표선이지 설계도면이 아니다. shNAS의 최종 목표는 더 적은 경로, 더 적은 상태 전환, 더 적은 DB/lock/copy로 동일 기능을 제공하는 것이다.**

## 2026-08-26 r133 GET / transfer control-path execution plan

### Scope and safety boundary

- Production stays on exact r132 image `sha256:1d85da4f90385dbad7a12af4193ddf8c16346bc70531a73620175de995574922` until all r133 gates pass.
- r132 release `webdav.rs` SHA-256 is `d902cd271271596746a0305682fbd9965b28c66a5f2ab25b21c793ddd6410b40`; the candidate was staged only after the current source matched that release evidence.
- Authentication policy, current user-state / WebDAV feature-flag checks, authorization, quota, write semantics, lock semantics, and path-containment checks are not relaxed.
- The first r133 candidate only removes redundant GET offload work: per-request offload env parsing, repeated canonicalization of the fixed NAS root, and WebDAV-only header construction that was immediately discarded.
- The Nginx `sendfile` data plane is left unchanged because the r132 large-file baseline is already near the loopback/kernel ceiling.

### Isolated r132 GET baseline

The fixture is synthetic and separate from production data. GET is routed through an isolated Nginx `sendfile` proxy using the exact r132 WebDAV image. Page cache and authentication are warmed before measured rounds.

| Payload | Concurrency | p50 | p95 | p99 | Throughput | Rust CPU/request |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 4 KiB | 1 | 0.940 ms | 1.209 ms | 1.614 ms | 1,024 req/s | 373 us |
| 4 KiB | 8 | 3.086 ms | 5.460 ms | 7.760 ms | 2,377 req/s | 323 us |
| 1 MiB | 1 | 1.177 ms | 1.578 ms | 4.417 ms | 640 MiB/s | 395 us |
| 1 MiB | 8 | 4.460 ms | 9.615 ms | 43.732 ms | 1,314 MiB/s | 324 us |
| 64 MiB | 1 | 14.823 ms | 18.263 ms | 19.455 ms | 4,118 MiB/s | 562 us |
| 64 MiB | 8 | 95.267 ms | 153.977 ms | 176.420 ms | 4,259 MiB/s | 478 us |
| 256 MiB | 1 | 70.430 ms | 75.095 ms | 75.510 ms | 3,544 MiB/s | 584 us |
| 256 MiB | 8 | 426.998 ms | 473.650 ms | 480.269 ms | 4,213 MiB/s | 403 us |

Interpretation: 4 KiB GET is dominated by control-path cost, while 64-256 MiB GET already sustains roughly 3.5-4.3 GiB/s. Therefore r133 optimizes control-path work first rather than changing the kernel/Nginx transfer path.

### r133 candidate gates

1. Correctness/security tests must prove canonical-root reuse preserves X-Accel containment and rejects canonical escapes.
2. WebDAV response semantics must retain status, content type, content length, ETag, byte-range support, and X-Accel URI; WebDAV must not add a download disposition header.
3. 4 KiB and 1 MiB alternating r132/r133 A/B must show a repeatable latency and/or CPU improvement; a one-off noisy win is not enough.
4. 64 MiB and 256 MiB throughput must remain effectively flat; any repeatable material regression blocks the candidate.
5. PROPFIND, authentication state checks, PUT/write semantics, architecture lint, migration preflight, and the full Rust test suite remain release gates before production promotion.
6. Every benchmark/result/source hash is preserved in an `.ops-backups` evidence bundle before temporary fixtures, containers, and build layers are cleaned.

### Next transfer work after GET

After the GET candidate is accepted or rejected, continue with PUT in this order: small-file PUT control-path cost, 1 MiB PUT, large-file streaming/fsync cost, then mixed GET+PUT+PROPFIND concurrency. Each phase gets its own baseline, candidate scope, pass/fail gate, evidence bundle, and cleanup record.

### r133 candidate result — REJECTED

The first GET control-path candidate preserved GET/HEAD/Range/X-Accel semantics exactly but did not produce a broad, repeatable performance win, so it was not promoted.

| Payload | Concurrency | p50 change | p99 change | throughput change | Rust CPU/request |
| --- | ---: | ---: | ---: | ---: | ---: |
| 4 KiB | 1 | 0.16% worse | 3.64% worse | 1.38% worse | 1.23% better |
| 4 KiB | 8 | 9.46% worse | 6.64% better | 0.28% better | 1.33% better |
| 1 MiB | 1 | 1.73% worse | 2.24% worse | 1.76% worse | 0.80% better |
| 1 MiB | 8 | 8.70% better | 0.19% better | 4.78% better | 0.88% worse |

Decision: the canonical-root/env/header cleanup was too small relative to the remaining request cost. Production remains r132. The rejected candidate and all A/B evidence are preserved at `.ops-backups/20260826-0952-r133-get-control-rejected`.

Next hypothesis: the dominant remaining small-GET Rust cost is the per-request SQLite projection used to re-check current user state and the WebDAV feature flag before a password-auth cache hit returns. The next candidate will attempt to bypass that SQL only while a cheap database-generation fingerprint proves the auth/state database has not changed; any fingerprint change or fingerprint error falls back to the current SQLite path. This must preserve immediate disabled-user / WebDAV-feature invalidation to the same practical race boundary as the current read path and preserve the existing bounded password-verifier cache behavior.

### r134 auth-state fingerprint candidate plan

The r134 candidate targets the remaining per-request WebDAV authentication/state projection without changing authentication policy.

Current r132 behavior on every authenticated WebDAV request:
1. open/borrow a readonly SQLite connection;
2. query current user state plus the global WebDAV feature flag;
3. only then allow the password-verification cache hit to return.

A 1,000-request direct GET syscall trace showed about 3 `newfstatat` calls and 2 SQLite-related `fcntl` calls per request, confirming that the auth/state validation path is still active on every hot GET.

r134 design:
- An auth cache entry retains the already verified `SessionUser` snapshot plus the exact existing auth expiration time.
- Each snapshot is tied to a database fingerprint consisting of main SQLite file metadata plus WAL metadata (device, inode, length, mtime and ctime with nanoseconds).
- A hot cache hit may bypass SQLite only if the credential entry is unexpired and the current database fingerprint exactly matches the fingerprint attached to the snapshot.
- Any DB/WAL metadata change, missing DB, metadata error, or unstable fingerprint forces the existing SQLite user/feature validation path.
- Fingerprints are sampled before and after a SQL refresh; a refreshed user snapshot is cached only if those two fingerprints match, avoiding publication of a snapshot across a concurrent database write.
- A DB change does not extend the password-auth TTL. Existing behavior in which a password-verifier change may remain accepted until the already bounded auth TTL expires is deliberately preserved.
- User deletion/rename, non-active state, guest/must-change-password state, WebDAV feature disable, and other DB generation changes must be observed through the SQL fallback before a new snapshot is accepted.

Mandatory candidate tests:
- WAL commit changes the fingerprint.
- With an unchanged DB fingerprint, the second verified auth request performs no `load_dav_user` SQL projection.
- Disabling an already cached user changes the DB generation and the next auth attempt is rejected.
- Disabling the global WebDAV feature changes the DB generation and the next auth attempt is rejected.
- Existing password-verifier cache TTL behavior remains unchanged.
- GET/HEAD/Range/X-Accel semantics remain identical to r132.
- Alternating r132/r134 small-GET A/B must show a clear improvement in Rust CPU/request and repeatable latency/throughput improvement before any broader release gate is attempted.

### r134 rejection and r135 GET-only auth snapshot

r134 proved that a DB/WAL fingerprint can safely skip the per-request SQLite user/feature projection on verified WebDAV credentials. GET/HEAD showed material CPU and throughput wins and live user-disable / WebDAV-feature-disable invalidation passed. However r134 is rejected for promotion because a larger cached 10k PROPFIND c8 sample showed unstable tail latency: median per-round p99 was about 41.10 ms on r132 versus 58.54 ms on r134, while p50 improved and throughput was roughly flat. Production remains r132.

r135 narrows the optimization boundary:

- GET and HEAD may use the verified auth snapshot when the DB/WAL fingerprint is unchanged.
- PROPFIND, OPTIONS, PUT, MKCOL, DELETE, MOVE, COPY, LOCK and UNLOCK keep the r132 per-request readonly SQLite user/feature projection.
- Password verification continues to use the existing bounded auth TTL semantics.
- DB/WAL change invalidation, disabled-user rejection and WebDAV-feature rejection remain mandatory on GET/HEAD.
- r135 must prove that PROPFIND behavior/performance returns to the r132 envelope while retaining the GET/HEAD CPU and throughput wins.

Simple metric glossary used in benchmark notes:

- c1: one request stream; approximates one active client doing one thing at a time.
- c8: eight concurrent request streams; approximates several operations/users overlapping.
- p50: typical request latency; half the requests are faster and half are slower.
- p95: slower busy-period requests; 95% finish within this time.
- p99: rare tail latency; 99% finish within this time, so this highlights occasional noticeable stalls.
- RPS: requests completed per second; higher is better when correctness and latency are preserved.
- CPU/request: server CPU consumed per request; lower is better because more headroom remains for other users and jobs.

### r135 GET-only auth snapshot production result

r135 was promoted after narrowing the r134 optimization to GET/HEAD only. PROPFIND and all write methods retain the r132 per-request readonly SQLite user/feature projection, while GET/HEAD may reuse a verified SessionUser snapshot only when the SQLite DB/WAL fingerprint is unchanged.

Release identity:

- image: `shnas-rust:all-features-20260826-r135-get-auth-only-final`
- image id: `sha256:c7147ccd5f84810850332d97876a213ebf5e9fc748385ad40236a3cd8853ee68`
- optimized binary sha256: `2e8c5e42e16c7f534fd856a8e24ba5e43cd39ba4e75ef59910977a06bbac0a70`
- `rust/src/webdav.rs` sha256: `458c52275389bf0b412ebbb36083f47f40ca92f8774d33a14e97c8ccd552e099`

Representative same-host r132 -> r135 results:

- direct authenticated GET, c8: CPU/request -29.5%, typical latency (p50) -5.9%, rare slow 1% (p99) -2.1%, throughput +4.5%.
- Nginx/sendfile 4 KiB GET, longer c8 run: CPU/request -29.0%, p50 -5.7%, p99 -1.8%, throughput +6.5%.
- Nginx/sendfile 1 MiB GET, longer c8 run: CPU/request -28.2%, p50 -12.2%, p95 -5.9%, p99 effectively unchanged (39.963 ms -> 39.995 ms), throughput +12.5%.
- cached 10k PROPFIND, robust c8 run: response bytes/SHA exact, throughput effectively flat (+0.18%), p50 -0.8% (slightly slower), p95 -5.0% (slightly slower), p99 +22.1% improvement, CPU/request -6.5%. This removed the r134 large-tail regression that blocked promotion.

Correctness and release gates:

- GET/HEAD/Range/X-Accel response semantics exact against r132.
- 10k PROPFIND XML response exact against r132.
- live auth invalidation PASS: cached GET immediately rejects disabled users and global WebDAV disable before auth TTL expiry, then recovers after restoration.
- full Rust test suite: 237/237 PASS.
- architecture lint: 22/22 PASS on both candidate input and repo after patch.
- migration preflight: PASS; schema 54 unchanged; automatic image rollback safe; issues 0.
- staged release gate: candidate healthy; promotion allowed; rollback mode image.
- production after promotion: `/api/health` 200; direct DAV unauthenticated request 401; all seven Rust services exact r135 image and restart 0; Nginx syntax PASS/active; Samba unchanged and restart 0.

The next independent transport candidate is Nginx upstream keepalive for the local WebDAV proxy. Long synthetic testing showed connection churn can produce resets when the proxy creates a new upstream connection per request. Keep this as a separate release so its effect and rollback remain independently measurable.


### r136 Nginx upstream keepalive production result

r136 is a transport-only release layered on the exact r135 Rust application image. It changes no Rust code and no database schema. The production gateway now uses a named loopback WebDAV upstream with `keepalive 32`; the existing server-level `proxy_http_version 1.1` and DAV `Connection ""` behavior are preserved.

Candidate identity and rollback:

- Rust image remains `sha256:c7147ccd5f84810850332d97876a213ebf5e9fc748385ad40236a3cd8853ee68`.
- previous gateway config SHA256: `29a360431e7abf04d5a0c406dbb19582a0771ee32ba618bf57353a903a4fa75c`
- r136 gateway config SHA256: `d896098d3c1de2d24a7a631659f1c5ad4d4313b8ca40666ec63a06855d35afa7`
- predeploy rollback snapshot: `.ops-backups/20260826-134716-before-r136-nginx-keepalive`
- canonical release evidence: `.ops-backups/20260826-134837-r136-nginx-keepalive-release`

Fresh isolated protocol gate:

- unauthenticated GET 401 on both baseline and keepalive
- OPTIONS 200 with matching DAV/Allow semantics
- GET 200, HEAD 200, Range 206
- 10k PROPFIND 207 with matching response semantics
- PUT create/read/head/delete path PASS
- LOCK 201 and UNLOCK 204 on both paths after normalizing generated lock tokens
- direct trusted-proxy backend probe preserved X-Accel redirect behavior

Large-sample 1 MiB results on the same exact r135 backend and isolated fixture:

| Workload | Typical response | Busy-period p95 | Rare slow 1% | Throughput | Backend TCP opens |
| --- | ---: | ---: | ---: | ---: | ---: |
| c8, 5,000 requests | 4.278 -> 2.965 ms (30.7% faster) | 7.838 -> 5.378 ms (31.4% faster) | 10.538 -> 6.867 ms (34.8% faster) | 1,717 -> 2,478 req/s (+44.3%) | 5,001 -> 6 (-99.88%) |
| c16, 5,000 requests | 7.800 -> 5.945 ms (23.8% faster) | 14.272 -> 11.108 ms (22.2% faster) | 20.182 -> 14.830 ms (26.5% faster) | 1,887 -> 2,459 req/s (+30.3%) | 5,001 -> 11 (-99.78%) |

Keepalive-only sustained tail checks also completed 50,000 x 4 KiB GET at c8 and c16 and 5,000 x 1 MiB GET at c8 and c16, all HTTP 200 with zero new candidate Nginx errors. The earlier short-run 1 MiB c8 p99 spike did not reproduce: the 5,000-request keepalive run measured about 6.87 ms at c8 and 14.83 ms at c16.

A repeated synthetic baseline 4 KiB c8 sequence eventually returned 8,201 HTTP 200 plus 1,799 HTTP 502 in a 10,000-request round; the comparator Nginx log contained 1,799 matching upstream `Connection reset by peer` entries while both comparator containers remained running with restart 0. This is treated as a synthetic long-run connection-churn failure mode, not evidence of a prior production outage.

Production promotion result:

- `nginx -t` PASS before and after reload
- `/api/health` 200
- unauthenticated DAV 401
- seven production Rust services remain exact r135 image, restart 0
- repo and active Nginx gateway config hashes match the r136 hash
- production reuse probe: 200 concurrent unauthenticated DAV requests all returned 401 and opened 19 new backend TCP connections, confirming connection reuse on the live gateway without touching user files

Decision: **ACCEPT r136**. The connection reuse benefit is large, the prior p99 concern disappeared under a larger sample, protocol semantics passed, and the change is independently reversible at the Nginx config layer.

Next performance work is deliberately separate: small-file/1 MiB PUT control path and durable commit cost, then 1/10 GiB GET+PUT, mixed GET+PUT+PROPFIND concurrency, and explicit cold-path validation. Competitive claims for those workloads require contemporaneous same-host competitor runs.


### r137 home small zero-growth PUT production result

r137 was promoted after a broad PUT exploration was narrowed to the smallest repeatable win. The accepted change applies only to home-scope zero-growth overwrites below 1 MiB: because the target already occupies at least the requested size, the quota growth is zero, so r137 avoids creating and releasing a zero-byte quota reservation row. New files, growth writes, team/shared writes and every PUT at or above exactly 1 MiB keep the r135 path.

Release identity:

- image: `shnas-rust:all-features-20260826-r137-home-small-put-final`
- image id: `sha256:68452e03c7b4a9d0d95428e4e97bf3ac906117ea6a3b1f4ee4c64367bd13dd89`
- optimized binary sha256: `f12de51a905956a960bf11e6d830f779f916b7639c7bacd44aa068700ad8a7d3`
- `rust/src/webdav.rs` sha256: `b5f3cadb84312422af242644cef1887e9f42ee324b1a5be11718e5a73931c408`
- r136 Nginx gateway remains `d896098d3c1de2d24a7a631659f1c5ad4d4313b8ca40666ec63a06855d35afa7`
- predeploy rollback: `.ops-backups/20260826-213439-before-r137-home-small-put`
- canonical release evidence: `.ops-backups/20260826-214225-r137-home-small-put-release`

Final isolated A/B, 4 KiB home zero-growth overwrite:

| Concurrency | Throughput change | p50 change | p95 change | p99 change | Backend CPU/request | Backend write bytes/request |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| c1 | +147.2% | -59.8% | -58.4% | -55.4% | -51.7% | -92.3% |
| c8 | +504.5% | -72.0% | -76.8% | -96.9% | -54.1% | -92.2% |
| c16 | +664.0% | -85.0% | -82.5% | -95.7% | -57.5% | -92.3% |

The exact 1 MiB boundary was intentionally excluded. A balanced 1 MiB c8 C-S-S-C stability run was effectively neutral: throughput +2.9%, p50 -2.6%, p95 +3.9%, p99 +1.5%, all HTTP 204 with no quota or lock leaks. This is evidence that the >=1 MiB path was not materially regressed, not a claim that r137 optimizes 1 MiB PUT.

Safety/reliability gates:

- protocol/auth/quota/ETag/LOCK gate PASS
- direct boundary gate PASS: only candidate 1 MiB-1 zero-growth home overwrite bypasses zero-byte quota reservation; exact 1 MiB still follows baseline quota behavior
- full Rust test suite 237/237 PASS
- crash/durability matrix 9/9 PASS
- explicit process-kill during a throttled 4 KiB overwrite preserved the old target; a completed retry survived a later backend process restart; final quota/lock/temp counts were zero
- migration preflight PASS with schema 54 unchanged, issues 0 and automatic image rollback safe
- staged release gate candidate healthy and promotion allowed; rollback mode is image and no DB rollback bundle is required
- production after promotion: health 200, unauthenticated DAV 401, DB quick-check ok/schema54, seven Rust services exact r137 image and restart 0, Nginx r136 config unchanged, Samba healthy/restart 0

Rejected exploration is important context. Larger PUT candidates that constrained whole-request concurrency, only fsync concurrency, or multiple concurrent writers produced one or more of: receive-window backpressure, materially worse median latency, or multi-second commit/fsync outliers. Those designs were not promoted. r137 therefore does not claim to solve large-file PUT.

Decision: **ACCEPT r137 for small home zero-growth PUT only**. The next independent optimization phase is 1/10 GiB PUT+GET with explicit streaming/fsync attribution, followed by mixed GET+PUT+PROPFIND and cold-path validation. Competitive claims for those workloads still require contemporaneous same-host competitor runs.

### r138 large-transfer baseline and capability result

r138 isolated the actual large-transfer ceiling before changing production behavior. Production remained exact r137 and the r136 Nginx keepalive transport remained unchanged throughout the baseline.

Observed storage behavior:

- 1 GiB durable PUT aggregate throughput stayed roughly 89-92 MiB/s from c1 through c16. Concurrency increased request latency and socket backpressure but did not increase aggregate write throughput, identifying storage rather than Rust CPU as the dominant ceiling.
- 1 GiB warm GET through X-Accel/Nginx sendfile reached multi-GiB/s with near-zero backend CPU/GiB; this is a page-cache/kernel data-plane result, not raw-device throughput.
- A freshly fsynced 10 GiB GET first pass measured about 106.8 MiB/s at c1. Later same-file reads were increasingly cache assisted and are not cold-disk claims.
- r137's WebDAV default body limit rejected 10 GiB PUT with HTTP 400 before disk write.

A config-only `NAS_DAV_MAX_BODY=10737418240` candidate on exact r137 then proved 10 GiB durable PUT feasibility:

| Workload | Aggregate throughput | Median completion | Interpretation |
| --- | ---: | ---: | --- |
| 10 GiB PUT c1 | about 92.49 MiB/s | about 110.7 s | matches the 1 GiB device ceiling |
| 10 GiB PUT c2 | about 92.11 MiB/s | about 221.6 s | two writers do not increase device throughput |

That candidate passed auth/quota/max-body/ETag-precondition/LOCK/UNLOCK, interrupted-write, mixed-load and restart/leak checks, but it was not promoted. Logical quota growth cannot protect physical space during same-size replacement: a 10 GiB target can have zero quota growth while still requiring a new 10 GiB temp file before rename. The next step was therefore admission/safety rather than another throughput optimization.

Evidence: `.ops-backups/20260826-215850-r138-large-transfer-baseline` and `.ops-backups/20260826-232346-r138-large-transfer-hypothesis`.

### r139 large PUT admission production result

r139 is accepted and promoted on top of r137 application behavior and r136 Nginx keepalive. Its purpose is to expose verified 10 GiB PUT capability without allowing concurrent large replacements to exhaust the shared root filesystem.

Final policy:

- WebDAV max body defaults to 10 GiB.
- Exactly 1 GiB and below do not enter the new large-PUT admission path.
- Above 1 GiB, one global large-PUT slot controls active disk streaming.
- The final design is nonblocking: if the slot is busy, a new >1 GiB PUT receives HTTP 503 immediately instead of waiting behind the active upload.
- After acquiring the slot, physical free space must be at least `Content-Length + 10 GiB`; otherwise HTTP 507 is returned before body streaming/temp allocation.

The original r139 candidate used an awaiting semaphore. It limited temp files to one but could leave a second 10 GiB client connected for minutes. Since r138 already proved c2 does not improve the ~92 MiB/s storage ceiling, holding that client/Nginx connection had no throughput benefit. That design was rejected and replaced by the nonblocking 503 policy.

Final identity:

- image: `shnas-rust:all-features-20260827-r139-large-put-admission-final`
- image id: `sha256:3a67041152dc254f69ffe438e68837a63aa5017645414f85f464c2afc07542bc`
- optimized binary sha256: `f7f8d247d78556356d3d2e38f12eade2ee1907bf67d0b562fda697693bf8ad6c`
- `rust/src/webdav.rs` sha256: `06dc84552eda9e95a127a7998b7ed58c31c9bc3fac397807dfdbaa01b4de9260`
- compose sha256: `395d6e310310e80caf8018c655cedc51bbdc4e2037758f76db42e3dfca112d52`
- r136 gateway remains `d896098d3c1de2d24a7a631659f1c5ad4d4313b8ca40666ec63a06855d35afa7`

Final gates:

- targeted admission/free-space tests 3/3 PASS; full optimized Rust suite 240/240 PASS
- architecture lint PASS; crash/durability matrix 9/9 PASS
- final-image protocol gate preserved unauthenticated 401 and small PUT/GET semantics
- 10 GiB + 1 byte is rejected HTTP 400 before body; 10 GiB over quota is rejected HTTP 507 before body
- final-image busy gate: one partial 2 GiB request held the slot; a second 2 GiB request returned HTTP 503 in about 2.9 ms; only one temp file/quota reservation existed, and disconnect cleanup returned temp/quota/lock state to zero
- low-free synthetic same-size 10 GiB replacement was rejected before body/temp allocation, proving physical-space admission is independent of logical quota growth
- migration preflight PASS, schema54 unchanged, automatic image rollback safe
- staged release gate candidate healthy, promotion allowed, rollback mode image
- production after promotion: health 200, DAV 401, DB quick-check ok/schema54/users7, seven Rust services exact r139 image/binary and restart 0, WebDAV max/reserve both 10 GiB, Nginx r136 config unchanged and valid, Samba healthy/restart0

Predeploy rollback: `.ops-backups/20260827-012324-before-r139-large-put-admission`

Canonical release evidence: `.ops-backups/20260827-001640-r139-large-put-admission`

Decision: **ACCEPT r139**. Large PUT is now capability- and space-safe, but the measured single-disk write ceiling remains about 92-93 MiB/s. The next performance phase is mixed GET+PUT+PROPFIND concurrency, then cold-path validation and a contemporaneous same-host competitor matrix. The known X-Accel GET ETag vs Rust PUT ETag mismatch predates r139 and remains a separate correctness-consistency item.



### r140 mixed workload validation result

r140 validated exact r139 under a sustained same-host mixed workload and intentionally produced **no new production candidate**. The canonical isolated proxy matched production Nginx behavior: `worker_processes auto` on the four-vCPU host, `worker_connections 768`, `sendfile on`, `tcp_nopush on`, 75-second keepalive, r136 upstream keepalive, HTTP/1.1, and DAV request/response buffering disabled. Earlier one-worker and missing-`tcp_nopush` runs are diagnostic only and excluded from claims.

Canonical standalone -> mixed results:

| Component | Standalone | Sustained mixed | Interpretation |
| --- | ---: | ---: | --- |
| 4 KiB GET c4 | 667.8 req/s, p95 1.29 ms, p99 1.87 ms | 423.4 req/s, p95 10.52 ms, p99 14.92 ms | still low absolute latency under extreme local contention |
| warm 256 MiB GET c2 | 5.76 GiB/s, p95 92.7 ms | 2.675 GiB/s, p95 400.8 ms, TTFB p95 9.74 ms | kernel/Nginx data plane shares CPU/memory bandwidth with other legs |
| 10k PROPFIND c1 | 106.5 req/s, p95 12.50 ms, p99 16.80 ms | 91.15 req/s, p95 16.63 ms, p99 24.54 ms | modest metadata tail increase; semantics remained exact |
| 1 GiB durable PUT | 93.67 MiB/s, 10.93 s | 71.13 MiB/s, 14.40 s | mixed traffic reduces body delivery bandwidth |

PUT attribution rejects a durable-commit optimization hypothesis. Body-send time increased from 1.443 s to 4.847 s (+3.404 s, +235.9%), while post-send durable wait changed only from 9.489 s to 9.549 s (+0.060 s, +0.63%). The slowdown therefore occurs before the existing fsync/rename durability phase and is dominated by data-plane resource contention. Under the canonical mixed run there were zero Nginx errors, zero leaked quota/lock/temp state, backend restart 0, temp peak exactly one 1 GiB file, backend RSS peak about 13.1 MiB, and Nginx RSS peak about 20 MiB.

The r139 large-PUT admission policy also stayed responsive while metadata traffic was active. With one partial 2 GiB request holding the slot, 100 small GETs all returned 200 with p99 about 8.01 ms, twenty 10k PROPFIND requests all returned 207 with p99 about 9.84 ms, and a second 2 GiB PUT returned 503 in about 1.13 ms. Cleanup returned temp/quota/lock counts to zero.

Decision: **NO CHANGE for r140**. There is no evidence for another Rust/SQLite or Nginx configuration change. Exact r139 remains production. Continue with cold-path validation, then a contemporaneous same-host competitor matrix for PUT/large/mixed claims.

Evidence: `.ops-backups/20260827-014434-r140-mixed-baseline`.


### r141 cold-path validation result

r141 validated exact r139 without global cache flushing and produced **no new production candidate**. Application-cold meant a fresh exact-r139 isolated backend or a never-before-requested synthetic path. Large-file page cold used file-scoped `POSIX_FADV_DONTNEED` only after fsync; production page cache was never dropped.

- Fresh-backend first authenticated GET was 184.65 ms in the main run. Repeated restart splits measured first-auth median 145.14 ms and auth-after-unauth-warmup median 149.07 ms, while verified-cache repeats were 0.85-0.92 ms. This isolates the intentional PBKDF2-SHA256 310,000-round credential verification cold path; unauthenticated warm-up was ~0.98 ms and did not remove the auth cost. Do not weaken password verification rounds for latency.
- 128 unique 4 KiB GETs after file-scoped DONTNEED: p95 1.55 ms, p99 1.96 ms. Immediate warm repeats: p95 0.69 ms, p99 0.94 ms.
- 256 MiB GET page-cold median: 96.25 MiB/s, median TTFB 3.09 ms. Immediate warm median: 4.27 GiB/s, TTFB 0.91 ms. The cold value is a storage/page-cache result, consistent with the previously observed ~92-107 MiB/s single-device range; it is not a Rust data-plane regression.
- 10k PROPFIND application-cold direct median: 49.57 ms. The cache intentionally waits 100 ms before asynchronous watch arming; after 450 ms, direct cache-hit median was 4.11 ms and production-like proxy median was 7.14 ms. Historical r132 path-cold median was 44.93 ms on a slightly smaller response; r135 already established no material PROPFIND throughput regression versus r132, so this does not justify a new cache candidate.
- 1 GiB durable PUT cold median: 90.29 MiB/s, post-send durable wait 9.56 s. Same-path warm median: 89.71 MiB/s, post-send 9.64 s. No cold-write penalty exists within measured variance.
- Correctness/reliability: all expected statuses and response semantics passed; DB quick-check/schema54 stayed clean; quota/lock/temp state returned to zero; Nginx error delta was zero; backend restart count remained zero during the canonical gate.

Decision: **NO CHANGE for r141**. Cold-path behavior is either intentional security work, normal storage/page-cache behavior, or within the established PROPFIND envelope. Exact r139 remains production. Next is a contemporaneous same-host competitor proof for PUT, large-file and mixed workloads.

Evidence: `.ops-backups/20260827-071421-r141-cold-validation`.


### r142 contemporaneous same-host competitor proof

r142 re-ran the current exact-r139 claims contemporaneously on the same host against six pinned comparator services. It is distinct from the historical r132 10k-PROPFIND proof: the r142 workload adds 256 MiB large GET, 256 MiB HTTP PUT, and mixed PUT + 2 GET + PROPFIND activity.

| Service | warm 256 MiB GET c2 | 10k PROPFIND | HTTP PUT* | mixed GET | mixed PROPFIND | mixed HTTP PUT* |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| shNAS r139 | 4,582.82 MiB/s | 119.24 RPS | 93.95 MiB/s | 3,316.07 MiB/s | 64.77 RPS | 84.35 MiB/s |
| SFTPGo 2.7.5 | 2,255.94 MiB/s | 6.02 RPS | 872.41 MiB/s | 1,156.27 MiB/s | 2.26 RPS | 340.77 MiB/s |
| OxiCloud `f1fc790a` | 1,886.24 MiB/s | 15.31 RPS | 253.25 MiB/s | 1,119.36 MiB/s | 7.11 RPS | 153.80 MiB/s |
| KaraDAV `2b39f485` | 611.70 MiB/s | 2.13 RPS | 222.55 MiB/s | 593.53 MiB/s | 1.55 RPS | 125.46 MiB/s |
| Seafile 13.0.25 | 554.74 MiB/s | 1.61 RPS | 156.75 MiB/s | 205.29 MiB/s | 0.46 RPS | 31.75 MiB/s |
| Nextcloud 34.0.2 | 346.95 MiB/s | 1.29 RPS | 213.60 MiB/s | 287.96 MiB/s | 0.56 RPS | 106.21 MiB/s |
| oCIS 8.0.8 | 231.79 MiB/s | 0.81 RPS | 133.77 MiB/s | 131.02 MiB/s | 0.17 RPS | 77.40 MiB/s |

Direct read/metadata ranking is strong and contemporaneous: shNAS is first in large GET (2.03x the best comparator), 10k PROPFIND (7.79x), mixed GET (2.87x), and mixed PROPFIND (9.12x). Large GET is deliberately warm and same-host, so it demonstrates kernel/Nginx/page-cache data-plane efficiency rather than cold-disk or external-network throughput.

`*` Raw HTTP PUT completion is **not durability-normalized**. All rows require successful HTTP completion and read-back, but the benchmark did not independently prove that competitors fsync payload data and directory/metadata state before acknowledging. shNAS temp-write/fsync/atomic-rename behavior and crash recovery are separately verified. Consequently, do not use the raw PUT ranking to claim either that shNAS is slower at equivalent durable writes or that a comparator is faster at equivalent durability. It is useful diagnostic data showing that shNAS explicit durability path is the dominant write cost already identified in r138/r141.

Fairness/provenance notes:

- SFTPGo: v2.7.5, image `sha256:9011fe60...`, revision `9888a3d...`.
- Nextcloud: 34.0.2 from runtime `version.php`, image `sha256:3323e178...`.
- KaraDAV: fixed `2b39f485`, image `sha256:a00b0257...`.
- OxiCloud: fixed image `sha256:f1fc790a...`.
- oCIS: 8.0.8, image `sha256:eb299d3d...`, revision `b250c426...`.
- Seafile: 13.0.25, image `sha256:90c1aaa0...`.
- KaraDAV and OxiCloud synthetic benchmark-user quota only was raised to 20 GiB so the common 256 MiB workload could run; defaults/binaries were unchanged.
- oCIS initial Python PUT failure was a harness duplicate-Host bug; a single-Host corrected run completed the full identical workload. Failed diagnostic rows are preserved but excluded from the canonical matrix.

Decision: **NO CHANGE after r142**. The current performance program has no evidence-backed next code/config candidate. Preserve exact r139 and treat the known X-Accel/Rust ETag mismatch as an independent correctness-consistency task.

Canonical evidence: `.ops-backups/20260827-072831-r142-contemporary-competitor-proof`.

### r143 fair unique-write ceiling and OxiCloud normalization

r143 revisited the apparent raw PUT disadvantage only after normalizing by **physical new payload bytes**, not just HTTP completion bytes. The r142 repeated-byte 256 MiB payload was a pathological dedup-friendly input for OxiCloud: exact FastCDC produced 256 identical 1 MiB chunks, so only one 1 MiB payload was newly stored. Fresh exact-image reproduction returned 201 and full read-back PASS while storage grew by exactly 1,048,576 bytes.

With a fresh high-entropy 256 MiB object every run, OxiCloud measured 91.36 / 88.67 / 88.11 / 85.96 / 86.09 MiB/s, median **88.11 MiB/s**, storage +256 MiB each run, all read-back SHA-256 PASS. Exact shNAS r139 measured **93.95 MiB/s**, about **6.6% faster** on the fair unique-data comparison.

Below WebDAV, shNAS candidates using `sync_file_range`, `O_DIRECT` parallel disjoint `pwrite`, `pwritev + RWF_DSYNC`, and `fdatasync` instead of `fsync` all converged around **93-94 MiB/s**. `fsync` median 93.968 and `fdatasync` median 94.046 MiB/s are effectively the same. ext4 reflink is unsupported on the current filesystem. This establishes the current BlockVolume as the limiting resource for durable unique writes rather than Rust upload scheduling.

Decision: **NO r143 production patch.** Do not use ACK-before-fsync or other durability weakening to inflate benchmark completion. Logical rates far above the physical unique-write ceiling require transparent compression/dedup/CAS or different/striped storage. Any storage-layer design must preserve or deliberately replace the POSIX raw-file contracts used by Samba, Nginx X-Accel and background workers; inserting CAS only into WebDAV is architecturally invalid.

Final r143 gates: architecture lint PASS; crash/durability 9/9 PASS; Rust 240/240 PASS; evidence checksums 26/26; secret scan 0; synthetic residue 0; production unchanged exact r139+r136.

Canonical evidence: `.ops-backups/20260827-120607-r143-upload-ceiling-oxicloud-fairness`.

### Competitive north star after r143

Performance is only one axis. A candidate is promotable only when it preserves or improves **durability, authentication/authorization isolation, path/symlink safety, quota/lock race handling, protocol semantics, recovery behavior and tail latency** together with throughput. Benchmark claims must distinguish logical bytes, physical new bytes, durable acknowledgement, page-cache effects and one-user versus concurrent-user behavior.

The immediate correctness item is r144 WebDAV ETag consistency. After that, the only evidence-backed path to several-times-higher logical writes on current storage is a transparent storage architecture or new physical storage; another WebDAV write-loop micro-optimization is not justified by r143 measurements.

### r144 strong ETag consistency production result

r144 closed the pre-existing validator split without accepting either unsafe shortcut: it did not downgrade the Rust nanosecond/ctime strong ETag to the Nginx second-resolution static ETag, and it did not disable conditional semantics merely to make headers look equal. Root-cause experiments proved that `etag off` plus an upstream ETag still makes a valid `If-Match` fail in the static X-Accel path.

The accepted hybrid keeps ordinary GET/HEAD on X-Accel + Nginx `sendfile`, exposes the Rust validator through a dedicated internal DAV location with Nginx ETag generation disabled, and handles ETag-sensitive GET/HEAD in Rust. Direct conditional reads pin an `O_NOFOLLOW` file descriptor and revalidate identity before streaming. This preserves the stronger PUT/PROPFIND validator, blocks symlink/path swaps, and retains Range/If-Range, Last-Modified, MIME and security-header semantics.

Exact candidate gates: PUT/GET/PROPFIND ETag round-trip and conditional protocol matrix PASS; Rust 244/244 PASS; architecture lint PASS; crash/durability 9/9 PASS; migration preflight schema54 unchanged/image rollback safe; staged release healthy/promotion allowed. Under unrelated host CPU noise, alternating paired performance validation measured median candidate/stable ratios of **0.9525 small-GET RPS**, **0.9775 small-GET p95 latency**, and **0.9889 warm 256 MiB c2 throughput**, satisfying the predeclared parity thresholds.

Production identity: image `shnas-rust:all-features-20260827-r144-etag-consistency`, image id `sha256:cd2e42cf492f376f5c6f11cf4ba3ebcd306b4528d363b1f7265bfe813ae76853`, binary `16d19ec96e4d760721979f0f6d066306316131ff756b9e19fc6308e7e7526856`, WebDAV source `a33befa9d9f97b556103b0301b3e87c46e71199e1cbf082b5d610da8c97f0d15`, gateway `26e3b8658f1049e362ed867de7fc1c4865115b4e41e42f0ef170e3701ea8b312`, compose `495ce7981d7b64996f314cb21163b2795ef7d91a5657aee80a60f315a485fbd8`. Final production checks: health 200, DAV 401, DB quick-check ok/schema54/users7, seven exact r144 Rust services restart0, Nginx syntax PASS, Samba healthy/restart0, quota reservations 0 and active DAV locks 0. Evidence closure: 46/46 listed artifact checksums PASS, secret scan 0 hits, synthetic residue 0; r144 production and r139 rollback images retained.

Decision: **ACCEPT r144**. Correctness improved without trading away durability, security or the ordinary sendfile data plane. The next performance work is architectural: transparent compression/dedup/CAS or different physical storage, with physical-byte and privacy/refcount gates rather than another WebDAV-loop micro-optimization.

Canonical evidence: `.ops-backups/20260827-133440-r144-etag-consistency`.
Predeploy rollback: `.ops-backups/20260827-142141-before-r144-etag-consistency`.

### r145 non-destructive storage architecture discovery

r145 made no production change. It converted the post-r143 storage idea into a testable architecture decision. The 197 raw-path matches split into **106 production dependencies / 91 test-only**, confirming that Samba, Nginx, Rust direct I/O, watchers, snapshots/restores, SQLite and workers all depend on one normal POSIX tree. A WebDAV-only CAS is therefore rejected as the first design.

The first isolated candidate is Btrfs normal CoW/checksums with normal zstd compression and the already-existing FICLONE path. Global continuous dedupe, forced compression, NOCOW, autodefrag, native snapshots and qgroups stay out of the first comparison. Same-owner/same-scope FIDEDUPERANGE is a later independent candidate after privacy/refcount/quota gates. RAM-only zstd diagnostics exceeded the current device ceiling by a wide margin, so CPU compression is not expected to be the first limiter, but only an actual disposable Btrfs run may support a filesystem performance claim.

The live ext4 mount also uses synchronous discard while weekly fstrim is enabled, so discard policy must be a separate isolated A/B. SQLite/WAL p95/p99 and crash behavior are mandatory because `.shnas.db` resides in the same data root. Btrfs checksum detection must not be marketed as repair/self-healing unless runtime device/profile redundancy proves repair capability.

Decision at discovery: production remained exact r144 and the Btrfs hypothesis advanced to a disposable test. Discovery evidence closure: 29/29 checksums PASS, secret scan 0 hits, and no discovery temp/loop/mount residue.

Evidence: `.ops-backups/20260827-143545-r145-storage-architecture-discovery`.

### r145 disposable Btrfs validation and storage-correctness candidate

With explicit approval, r145 formatted only a brand-new `/tmp` loop-backed image and never targeted or remounted production `/dev/sda*`. Btrfs normal CoW/checksums without compression and Btrfs normal `compress=zstd:3` both passed POSIX behavior, FICLONE/CoW isolation, xattr, SQLite WAL/NORMAL/`secure_delete=ON`, concurrent writers, forced-writer-kill recovery, scrub and read-only check. The zstd variant additionally passed actual SMB I/O, ACLs, Samba↔WebDAV interoperability and the exact r144 Nginx X-Accel/WebDAV protocol matrix.

Allocation results support the transparent-compression hypothesis without making an absolute speed claim. A comparable synthetic mix used about **536.9 MiB Data Used without compression versus 282.9 MiB with zstd**. In a dedicated delta, 512 MiB of zero/compressible data added exactly **16 MiB** Data Used, while 512 MiB of high-entropy data added exactly **512 MiB**. Because this is loopback on the current BlockVolume, throughput numbers are diagnostic only; fair latency/throughput claims require a dedicated/new test BlockVolume.

The spike also produced correctness hardening rather than enabling unsafe dedupe. Filesystem-kind-only `self_healing=true` was removed: Btrfs checksum/scrub detection stays explicit while repair capability is false absent redundant topology. FIDEDUPERANGE now requires queue/payload principal equality, home scope, pinned-root `openat2` beneath/no-symlink resolution, regular/different inodes, bounded nonzero range, exact ioctl success/status/bytes, and excludes lifecycle/control directories. `shared` scope fails closed because Samba/POSIX writes do not provide atomic owner fencing; encrypted vault data lives outside home scope. Real Btrfs integration proved one successful 8 MiB home dedupe plus CoW isolation and five expected fail-closed cases: shared, principal mismatch, symlink escape, different data and internal path.

Candidate software gates passed **architecture lint 22/22** and **Rust release-optimized 248/248**. The exact evidence-only runtime is `shnas-rust:all-features-20260827-r145-storage-correctness`, image `sha256:0f36a558cbbc85bc04a25cf6eeb161b5d14d36ba34ffebaf05d544e03a3a5adc`, binary SHA-256 `63b93c027d18d3d03f39e9a04553111a40376134abdf58aaa900f0fb2d8e1d84`. Its runtime Btrfs capability output reports `native_checksum=true` and `self_healing=false`; the full r144 WebDAV protocol gate passed again on this exact candidate.

Decision: **ACCEPT r145 as a storage architecture/correctness candidate, NOT as a production release.** Production remains exact r144. The disposable Btrfs image, loop, synthetic containers, ports and credentials were removed after final scrub/check. Next: a dedicated/new BlockVolume for fair ext4-versus-Btrfs-zstd throughput/tail testing; keep ext4 discard policy as a separate A/B and keep shared dedupe disabled until owner fencing is solved.

Evidence: `.ops-backups/20260827-184416-r145-disposable-btrfs-validation`.



### r146 storage-performance preflight and noise-controlled ext4 parity

r146 intentionally made no production change. Preflight found no spare test BlockVolume: only production `/dev/sda` is attached, and the host has no OCI CLI. Therefore a direct-device ext4-versus-Btrfs-zstd performance comparison was not possible without external provisioning, and no resource/cost was created automatically.

The ext4 discard-policy experiment was also kept independent. A new sparse `/tmp` image and guarded loop target were created, but `mkfs.ext4` was blocked by the destructive-action boundary before formatting. The empty loop/image/mount were removed immediately. This A/B remains pending explicit destructive approval and is not evidence for changing the live `discard` mount.

The non-destructive fallback question was whether the exact r145 correctness candidate regresses r144 on the existing ext4 data plane. The first paired run was noisy: small GET appeared at 86.19% RPS and 122.49% p95, but PROPFIND passed at **97.23% RPS / 107.28% p95**, and warm 256 MiB c2 passed at **98.37% throughput / 98.06% p95**. Same-image r144↔r144 controls then showed pair variance from **0.693 to 1.489**, proving the host was too noisy for a naive single run. Unrelated four-way `oci_keepalive.py` load remained active, and transient ProjectVoid work was observed but not modified.

Two stronger controls rejected an image-specific small-GET regression. After swapping the images between ports, the r145 candidate measured **100.53% RPS / 98.07% p95** versus r144. In the final same-backend-port/same-Nginx test, only the image alternated per pair; candidate/stable median pair RPS was **95.42%** and p95 ratio **108.24%**, passing the predeclared >=95% / <=110% gate. The first small-GET failure is therefore classified as a noisy-host false negative, not a reproducible candidate regression. Warm 256 MiB results remain page-cache/memory-path diagnostics and are not storage-throughput claims.

Decision: **r145 current-ext4 data-plane parity PASS after noise control; still NO production promotion and NO storage-performance superiority claim.** A dedicated/new test BlockVolume remains mandatory for fair storage A/B. The separate discard-policy diagnostic may proceed only after explicit destructive approval. Production ended exact r144 and all r146 synthetic residue was removed.

Evidence: `.ops-backups/20260827-211736-r146-storage-performance-preflight`.


### r147 destructive-guard hardening and discard-harness readiness

The user explicitly approved the disposable ext4 A/B, but the current host could not complete the MCP one-time destructive confirmation: `mkfs.ext4` produced the expected challenge and the host-level safety layer blocked the approval-route write. No bypass was attempted, no filesystem was formatted, and the two exact blank `/tmp` loop images were detached and deleted. Therefore r147 produces **no discard-policy performance result** and does not justify changing the live mount.

Instead, r147 made future experiments harder to mis-target. `scripts/storage_test_target_guard.py` is read-only and rejects the live root/data device and its parent disk, mounted targets, unexpected loop backing and nonblank media when requested. Integration tests rejected `/dev/sda1` and `/dev/sda`, accepted a new blank loop only with the exact expected backing file, and rejected a backing mismatch. `scripts/storage_discard_benchmark.py` operates only after two otherwise-empty ext4 filesystems are already mounted; it refuses protected production paths, checks `discard` semantics, alternates sample order and separates interactive delete latency from explicit `fstrim` maintenance and backing-file allocation reclamation. Built-in self-test and production-path rejection passed; architecture lint remained **22/22 PASS**.

Decision: **ACCEPT r147 as storage-test safety/tooling hardening only.** No production release, no format result and no storage-performance claim. The next fair claim still requires a dedicated/new test BlockVolume; the disposable discard A/B may be retried only on a runtime that can complete the platform-native destructive confirmation.

Evidence: `.ops-backups/20260827-220214-r147-ext4-discard-policy`.


### r148 OCI dedicated-volume authorization preflight

r148 tested whether a fair direct-device benchmark could be unblocked without installing persistent credentials. OCI IMDS v2 and a temporary OCI Python SDK venv successfully produced an instance-principal signer, but BlockStorage volume listing and Compute volume-attachment listing were both denied with `NotAuthorizedOrNotFound`. No home/root OCI config or OCI credential environment was present, and no cloud resource was created. The temporary SDK environment was removed after the probe.

This moves the bottleneck from software to IAM. For the dedicated benchmark automation, prefer a narrow dynamic-group policy granting `manage volumes`, `manage volume-attachments`, and `use instances` in only the test compartment. Once read-only inventory succeeds, create/attach a disposable test volume, validate it with the r147 target guard, run the normalized ext4-versus-Btrfs matrix, and delete the resource after closure. Do not broaden permissions merely to make the benchmark convenient.

Decision: **NO storage claim and NO cloud resource creation in r148.** Production remains r144. Evidence: `.ops-backups/20260827-221709-r148-oci-blockvolume-preflight`.
