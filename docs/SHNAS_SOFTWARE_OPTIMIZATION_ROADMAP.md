# shNAS Software Optimization & NAS Platform Roadmap

> 작성일: 2026-08-24 KST  
> 프로젝트: `/home/ubuntu/my/shNAS`  
> 범위: **하드웨어 차이를 완전히 제외한 소프트웨어·아키텍처 개선**  
> 목표: 현재 shNAS 코드베이스를 유지하면서 DSM/TrueNAS급 NAS 플랫폼 구조와 파일 서비스 효율에 근접한다.

---

## 0. 이 문서의 역할

이 문서는 shNAS를 별도 전용 OS나 자체 Linux 배포판으로 다시 만드는 계획이 아니다. 현재의 Rust/Axum, Nginx, Samba, SQLite, worker 구조를 유지하면서 NAS 전용 제품 수준으로 다음을 개선하는 단일 실행 계획서다.

- 파일 전송 hot path에서 불필요한 사용자 공간 중계 제거
- 파일/메타데이터/해시/이벤트를 공통 core에서 관리
- 내구성(durability)을 명시적인 commit protocol로 설계
- filesystem 기능을 `StorageBackend` capability로 추상화
- SMB/WebDAV/HTTP/Sync/Media/Backup이 동일한 file identity와 event journal을 공유
- 반복 directory scan, 반복 SHA-256, 반복 DB/client 초기화를 제거
- 성능 회귀를 숫자로 차단하는 benchmark/observability/release gate 구축
- 기존 보안, crash recovery, quota, atomic publish, backup/restore 보장을 약화하지 않음

CPU 코어 수, RAM 용량, 디스크 종류, RAID 물리 구성, 네트워크 링크 속도는 이 문서의 비교 범위가 아니다. 성능 평가는 동일 환경에서 변경 전/후의 상대 비교와 소프트웨어 지표를 사용한다.

---

# 1. 결론과 방향

## 1.1 OS 재작성은 하지 않는다

shNAS가 DSM보다 느릴 필연적 이유는 현재 배포 형태에 있지 않다.

- Linux kernel을 그대로 사용하는 한 파일 I/O의 핵심은 page cache, VFS, filesystem, TCP stack이다.
- Samba는 NAS 제품에서도 일반적으로 user-space daemon이며, shNAS가 Samba를 사용한다는 점은 약점이 아니다.
- 일반 파일 HTTP 다운로드는 이미 Rust가 payload를 중계하지 않고 Nginx `X-Accel-Redirect`와 `sendfile`을 사용한다.
- Rust/Axum 자체도 control plane으로 충분히 적합하다.

따라서 목표는 `custom OS`가 아니라 **NAS platform core를 현재 애플리케이션에 구축하는 것**이다.

## 1.2 최종 아키텍처

```text
┌──────────────────────────────────────────────┐
│                  shNAS UI                    │
│ Files / Photos / Vault / Share / Backup     │
├──────────────────────────────────────────────┤
│                 shNAS Core                   │
│                                              │
│ Identity / ACL / Quota                       │
│ Metadata Catalog / Search Index              │
│ Content Identity / Hash Cache                │
│ Durable Event Journal / Job Queue            │
│ Durability Coordinator                       │
│ Storage Capability Layer                     │
├──────────────────────────────────────────────┤
│ HTTP Data Plane │ Samba │ WebDAV │ Sync      │
│ Nginx sendfile  │ SMB3  │ DAV    │ Clients   │
├──────────────────────────────────────────────┤
│ ext4 fallback │ Btrfs adapter │ ZFS adapter  │
├──────────────────────────────────────────────┤
│                Linux kernel                  │
└──────────────────────────────────────────────┘
```

핵심은 **control plane과 data plane을 분리**하는 것이다.

- Rust: 인증, ACL, quota, catalog, transaction, event, 정책
- Nginx/Samba/kernel: 가능한 모든 대용량 byte transfer
- StorageBackend: snapshot/reflink/scrub/quota/clone 등 filesystem capability
- Metadata Core: 검색, 미디어, 중복검사, 동기화, 백업이 공유하는 파일 상태

---

# 2. 현재 코드 기준선

## 2.1 유지해야 하는 강점

### Rust/Axum core

핵심 API와 worker가 Rust로 구현되어 있고, upload/session/snapshot/backup 경로에는 crash recovery와 fail-closed 설계가 존재한다. 동기 filesystem/SQLite 작업 중 상당수는 blocking worker로 분리되어 있다.

### Nginx X-Accel 데이터 경로

`rust/src/files.rs`는 일반 파일 response에서 `x-accel-redirect`를 생성한다. `deploy/nginx/shnas-gateway.conf`에는 `sendfile on`이 설정되어 있다.

이 경로는 향후 모든 가능한 HTTP 파일 전송의 기준 implementation으로 사용한다.

### Samba

Samba가 실제 data mount를 직접 처리하는 현재 구조를 유지한다. SMB 프로토콜을 자체 구현하거나 컨테이너라는 이유만으로 native binary로 교체하지 않는다. 변경은 측정된 병목이 있을 때만 한다.

### SQLite WAL

SQLite는 개인/가정용 NAS metadata DB로 충분히 적합하다. PostgreSQL/Redis 도입은 기본 계획에 포함하지 않는다. 먼저 connection lifecycle, prepared statement, transaction scope, index, cache를 정리한다.

### Crash-safe storage 기능

기존 snapshot journal, backup integrity, upload lease/publication, no-follow open, atomic rename, recovery 기능을 성능 개선보다 상위의 correctness invariant로 취급한다.

## 2.2 현재 확인된 개선 대상

| 영역 | 현재 코드 상태 | 목표 | 우선순위 |
|---|---|---|---|
| 일반 HTTP 파일 다운로드 | `files.rs` X-Accel + Nginx sendfile | 기준 경로로 유지 | P0 유지 |
| 공유 링크 다운로드 | `shares.rs` `ReaderStream` | 가능한 케이스 offload | P0 |
| WebDAV GET | `webdav.rs` `ReaderStream` | gateway offload 또는 최소-copy 경로 | P0/P1 |
| WebDAV proxy | `server.rs`에서 요청마다 `reqwest::Client::builder()` | shared client + connection pool | P0 |
| PDF engine client | `pdf_tools.rs`에서도 client 생성 | shared engine client | P1 |
| SQLite access | 소스 내 `db::open()` 호출 지점 다수 | 공통 DB access layer | P0 |
| Upload durability | `uploads.rs` request/part마다 `sync_all()`, marker도 `sync_all()` | 명시적 durability protocol | P0 |
| Media hashing | `media.rs`에서 동일 파일 SHA-256 재계산 가능 | content identity/hash cache | P0 |
| Search | `control.rs::search_files`가 `WalkDir` + 작은 파일 내용 scan | persistent catalog/index | P0/P1 |
| Duplicate scan | `control.rs::duplicate_groups`가 tree scan + 후보 hash | catalog + cached digest | P1 |
| Sync catalog | filesystem walk 기반 seed/reconcile | durable change journal과 결합 | P1 |
| Release build | `lto=false`, `codegen-units=16` | benchmark 기반 production profile | P2 |

---

# 3. 절대 보존해야 하는 correctness/security invariant

모든 단계는 다음을 깨뜨리면 성능 향상과 무관하게 실패로 판정한다.

1. path traversal 방지와 canonical root boundary
2. symlink/no-follow 정책
3. user/scope ACL
4. guest/share capability 제한
5. quota reservation과 release
6. upload idempotency와 resumable state
7. atomic publish / rename conflict semantics
8. crash 후 upload/snapshot/restore reconciliation
9. backup manifest/hash/encryption integrity
10. DB migration/rollback compatibility
11. Range/ETag/Content-Length/HEAD의 HTTP 의미
12. 공유 링크 expiry/password/max-download 정책
13. Vault 암호화 데이터의 무결성 검증
14. Samba/WebDAV/HTTP 간 파일 namespace 일관성

성능 PR에는 관련 invariant test를 반드시 함께 포함한다.

---

# 4. 공통 측정 규칙

하드웨어 숫자를 목표로 쓰지 않는다. 동일 환경의 A/B 상대 비교로 평가한다.

## 4.1 필수 지표

### HTTP/API

- request p50 / p95 / p99
- request CPU time
- bytes served per application CPU-second
- Rust process를 통과한 payload bytes
- active stream count

### Upload

- bytes written
- `fsync`/`fdatasync`/directory sync 횟수
- commit latency
- crash recovery 결과
- resume 후 중복 write bytes

### SQLite

- connection open count
- transaction count/duration
- busy/locked count
- slow query count
- statement execution count
- WAL checkpoint duration

### Filesystem/catalog

- directory walk count
- `stat`/metadata call count
- full-tree scan bytes/files
- catalog hit/miss
- reconciliation count

### Hash/media

- total bytes hashed
- hash cache hit ratio
- duplicate detector hash bytes
- derivative 생성 전 source 재검증 bytes

### Workers

- queue latency
- execution latency
- retry count
- duplicated job count
- lease conflict count

## 4.2 Benchmark dataset

기존 readiness synthetic dataset을 확장하여 다음 profile을 고정한다.

- small-tree: 작은 파일 다수, 깊은 directory
- mixed-tree: 문서/이미지/영상/압축 혼합
- large-file: 큰 단일 파일
- duplicate-heavy: 동일 크기/동일 내용 후보 다수
- media-heavy: 사진/영상 + thumbnail/preview
- unicode-tree: 한글/Unicode/긴 파일명
- concurrent-mutation: listing/search 중 rename/upload/delete

## 4.3 성능 개선 합격 원칙

- correctness 결과가 동일해야 한다.
- p95/p99가 악화되면 평균 처리량 향상만으로 통과시키지 않는다.
- CPU 절감과 I/O 절감은 별도 기록한다.
- 캐시를 추가했다면 stale correctness test가 필수다.
- 절대 처리량 목표 대신 변경 전 대비 개선율을 기록한다.

---

# 5. 단계별 실행 로드맵

---

## Phase 0 — 문서/기준선 통합 [P0]

### 목표

중복된 과거 계획 문서를 제거하고 이 문서를 software architecture의 단일 source of truth로 사용한다.

### 현재 정리 정책

보존:

- `PROJECT_STATUS.md` — 현재 제품 상태
- `DESIGN.md` — UI/UX 설계 규칙
- `SHNAS_SYNC.md` — sync client 사용법
- `docs/history/PHASE8_COMPATIBILITY.json` — release compatibility 기계 판독 데이터
- `docs/PHASE8_HOST_UPDATE_RUNBOOK.md` — 운영 절차
- `docs/PHASE8_RELEASE_RUNBOOK.md` — release 절차
- `docs/PHASE8_SECRET_ROTATION_RUNBOOK.md` — secret rotation
- `docs/PHASE8_SECURITY_AUDIT.md` — security audit
- `docs/SHNAS_SOFTWARE_OPTIMIZATION_ROADMAP.md` — 이 문서

삭제/통합 대상:

- 과거 Synology readiness baseline/report/roadmap
- 개별 phase 결과 요약
- 이 문서와 중복되는 snapshot/storage-health 설계 설명
- compatibility JSON을 그대로 설명하는 중복 markdown

### 완료 기준

- [ ] docs의 계획 문서는 이 문서 하나로 수렴
- [ ] 운영 runbook과 machine-readable compatibility 파일은 유지
- [ ] 삭제된 문서 이름을 active code/script가 참조하지 않음

---

## Phase 1 — Performance Observability & Benchmark Harness [P0]

### 목표

그 이후 모든 최적화를 추측이 아니라 수치로 판단할 수 있게 한다.

### 주요 대상

- `rust/src/server.rs`
- `rust/src/files.rs`
- `rust/src/uploads.rs`
- `rust/src/db.rs`
- `rust/src/media.rs`
- `rust/src/control.rs`
- `rust/src/workers.rs`
- `scripts/`

### 구현 작업

1. request route별 latency histogram 추가
2. 파일 전송 logical bytes / application-streamed bytes 분리
3. upload durability counter 추가
   - file sync
   - dir sync
   - DB commit
4. DB instrumentation 추가
   - open
   - busy
   - txn duration
   - query class
5. hash byte counter 추가
6. filesystem full-scan counter 추가
7. worker queue/lease/retry counter 추가
8. benchmark CLI 또는 script 추가
9. 결과를 JSON으로 저장해 git revision 간 비교 가능하게 함
10. release gate가 이전 baseline과 비교할 수 있도록 summary schema 고정

### 검증

- 동일 dataset을 연속 3회 실행해 지표 변동폭 기록
- counter를 켰을 때 기능 결과가 변하지 않음
- instrumentation 자체의 overhead를 별도 비교

### 완료 기준

- [ ] 핵심 10개 이상 route의 p50/p95/p99 확보
- [ ] 1GB logical transfer당 Rust-streamed bytes 계산 가능
- [ ] upload 1회당 sync count 계산 가능
- [ ] search/duplicate/media 작업당 scan/hash bytes 계산 가능
- [ ] benchmark 결과가 machine-readable artifact로 생성됨

### 롤백

모든 instrumentation은 feature flag 또는 low-overhead counter로 비활성화 가능해야 한다.

---

## Phase 2 — HTTP Data Plane Offload 통일 [P0]

### 목표

Rust는 authorization/control만 하고 가능한 대용량 payload는 Nginx/kernel로 넘긴다.

### 현재 기준

`rust/src/files.rs`의 X-Accel 경로를 표준 구현으로 삼는다.

### 2A. Public Share Download

대상: `rust/src/shares.rs`

현재 `ReaderStream` 기반 byte relay를 다음과 같이 분리한다.

```text
request
→ share authorization/password/expiry
→ path & inode/metadata validation
→ transfer policy decision
→ X-Accel-Redirect
→ Nginx sendfile
```

#### 주의: max_downloads/transfer completion semantics

무조건 X-Accel로 바꾸면 현재 `TransferGuard`의 완료/실패 판정 의미가 달라질 수 있다.

따라서 세 경로로 설계한다.

1. unlimited share: 즉시 offload
2. request-count 의미가 허용되는 제한 share: authorization transaction 후 offload
3. 정확한 completed-download count가 필요한 share: 기존 streaming 유지 또는 별도 completion telemetry 구현 후 전환

Range request가 max-download를 여러 번 소모하지 않는 현재 정책도 회귀 테스트한다.

### 2B. WebDAV GET/HEAD

대상:

- `rust/src/webdav.rs`
- gateway Nginx 설정

WebDAV가 동일 Nginx gateway를 통과하는 경우 내부 location으로 offload할 수 있는 구조를 우선 검토한다. DAV method/authorization/ETag/Range semantics가 보존되지 않으면 GET/HEAD만 분리하거나 기존 stream을 유지한다.

### 2C. Media/derivative/static secure file

대상:

- `rust/src/server.rs`
- `rust/src/media.rs`
- `rust/src/vault.rs` 중 평문 artifact

서버에서 직접 `ReaderStream`을 사용하는 경로를 inventory하고 다음으로 분류한다.

- 반드시 Rust가 암복호화해야 함 → streaming 유지
- 결과 artifact가 이미 평문 파일 → X-Accel 후보
- 생성 중인 archive/temp stream → stream 유지 또는 파일 publish 후 offload 검토

### 검증

- HTTP Range 0-, suffix range, invalid range
- HEAD
- Content-Length/Content-Range/ETag
- disconnect
- protected share
- expired share
- max-download race
- symlink replacement race

### 완료 기준

- [ ] 일반/공유/미디어의 offload 가능 경로가 공통 helper를 사용
- [ ] offload 가능한 대용량 응답에서 Rust payload bytes가 0에 근접
- [ ] 기존 security/transfer accounting test 전부 통과
- [ ] offload 경로의 application CPU/GB가 기존 ReaderStream 경로보다 유의미하게 감소

### 롤백

route별 `NAS_HTTP_OFFLOAD_*` feature flag를 둬 streaming path로 즉시 복귀 가능하게 한다.

---

## Phase 3 — Shared HTTP Client / Connection Reuse [P0]

### 목표

내부 서비스 호출에서 매 요청 connection pool/TLS 상태를 새로 만들지 않는다.

### 현재 확인 대상

- `rust/src/server.rs` WebDAV proxy: 요청 처리 중 `reqwest::Client::builder()`
- `rust/src/pdf_tools.rs`: engine 호출 시 client 생성
- 기타 OnlyOffice/HTTP target/client builder 전수 검색

### 구현

`AppState` 또는 service-specific shared context에 client를 생성한다.

```rust
struct AppState {
    webdav_client: reqwest::Client,
    pdf_client: reqwest::Client,
    // ...
}
```

정책:

- connection pool reuse
- per-service timeout
- connect timeout과 request timeout 분리
- redirect policy 명시
- max idle connections 설정은 benchmark 후 결정
- TLS trust/config를 service별로 명확히 분리

### 완료 기준

- [ ] request hot path의 `Client::builder()` 제거
- [ ] 내부 반복 요청에서 TCP connection reuse 확인
- [ ] timeout/error mapping 회귀 없음
- [ ] p95 proxy latency가 baseline보다 개선 또는 동일하면서 CPU 감소

---

## Phase 4 — SQLite Access Layer 정리 [P0]

### 목표

SQLite를 NAS embedded metadata engine처럼 사용한다. DB 자체 교체는 하지 않는다.

### 문제

현재 다수 subsystem이 직접 `db::open()`을 호출한다. 이 패턴은 단순하지만 connection lifecycle, PRAGMA 적용, busy behavior, read/write isolation, instrumentation이 분산된다.

### 설계

`Db`/`DbPool`/`DbAccess` 계층을 추가한다.

권장 구조:

```text
AppState
  └── DbAccess
       ├── read connection pool 또는 thread-local read connection
       ├── bounded writer access
       ├── migration/admin exclusive path
       └── metrics
```

SQLite의 single-writer 특성을 무시한 무제한 pool은 만들지 않는다.

### 구현 순서

1. `db::open()` PRAGMA/flags를 중앙화
2. read-only/read-write 목적 API 분리
3. prepared statement cache 정책 정의
4. request-scope read connection 재사용
5. writer transaction helper 도입
6. busy timeout과 retry가 한곳에서 관리되게 함
7. long transaction logging
8. indexes 점검
9. control/list/search API의 N+1 query 제거
10. worker batch transaction 검토

### migration 우선순위

1. auth/session
2. files/capabilities
3. upload
4. share
5. media
6. sync catalog
7. workers
8. snapshots/backup
9. admin/control

### 검증

- WAL crash recovery
- concurrent login
- parallel upload
- share lease
- media job lease
- snapshot reconciliation
- backup/restore DB interaction

### 완료 기준

- [ ] 신규 코드에서 raw `db::open()` 직접 호출 금지 규칙
- [ ] hot API는 공통 DB access 사용
- [ ] connection open count가 baseline보다 크게 감소
- [ ] DB busy/locked p99가 악화되지 않음
- [ ] SQLite `quick_check` 및 전체 regression 통과

### 롤백

migration 중에는 old `db::open()` helper를 유지하고 subsystem별 feature flag/branch로 단계적으로 전환한다.

---

## Phase 5 — Upload Durability Protocol 재설계 [P0]

### 목표

현재의 강한 crash-safety는 유지하면서 불필요한 sync barrier를 줄인다.

### 현재 확인 지점

`rust/src/uploads.rs`

- `write_body()` 종료 후 `file.sync_all()`
- resumable chunk 종료 후 `file.sync_all()`
- parallel marker write 후 `file.sync_all()`
- allocation/repair 경로의 `sync_all()`

### 원칙

`fsync를 줄인다`가 목표가 아니다. **어떤 시점까지 어떤 상태가 durable해야 하는지 계약을 먼저 정의**한다.

### 상태 계약

예:

```text
RECEIVED_VOLATILE
  body bytes written but not promised durable

DATA_DURABLE
  file range durable

METADATA_DURABLE
  marker/journal durable

COMMITTED
  DB state and publication contract complete
```

API가 client에게 반환하는 state는 이 durability level과 일치해야 한다.

### 개선 후보

1. `sync_all()` vs `sync_data()` 구분
2. part marker와 DB update의 commit ordering 재정의
3. 여러 작은 marker를 durable journal/table로 통합
4. parallel part 완료를 작은 파일 수천 개 대신 bitset/DB row로 표현하는 대안 benchmark
5. group commit 가능한 범위 도입
6. 최종 completion에서 directory durability 보장
7. configurable durability mode는 기본값을 safe로 유지

### 반드시 수행할 crash matrix

각 지점에서 SIGKILL/power-loss 상당 simulation:

- body write 중
- data sync 전
- data sync 후 marker 전
- marker 후 DB 전
- DB 후 response 전
- complete publish 전/후

재시작 결과는 다음 중 하나여야 한다.

- 안전하게 resume 가능
- 이미 commit됨을 idempotently 인식
- 명확하게 실패/재시작 요구

절대 false completion을 만들지 않는다.

### 완료 기준

- [ ] durability state machine 문서/코드가 일치
- [ ] crash matrix 자동 테스트
- [ ] 1GB logical upload당 sync syscall count가 baseline보다 유의미하게 감소
- [ ] resume correctness 동일
- [ ] corruption/false complete 0

---

## Phase 6 — File Identity & Content Hash Cache [P0]

### 목표

동일한 파일을 subsystem마다 다시 SHA-256하지 않는다.

### 현재 확인 지점

`rust/src/media.rs`

- index 시 `sha_file`
- duplicate validation 시 `sha_file`
- derivative queue 시 `sha_file`
- derivative worker 실행 전 `sha_file`

`rust/src/uploads.rs`도 publication 과정에서 SHA-256 identity를 계산한다.

### 공통 identity

```text
FileIdentity
- scope
- path / object id
- device
- inode
- size
- mtime_ns
- ctime_ns
- content_sha256 (optional)
- hash_verified_at
- source_generation
```

### 신뢰 규칙

- inode/size/mtime/ctime이 모두 동일하면 cache candidate
- upload pipeline이 열린 descriptor에서 최종 digest를 계산한 경우 high-confidence seed
- 외부 writer(Samba/WebDAV)가 수정하면 metadata mismatch로 cache invalidation
- security-sensitive 검증은 cache trust level을 명시
- snapshot/backup manifest digest와 연결 가능하되 목적별 trust를 구분

### 구현

1. `content_identities` table 또는 catalog column 추가
2. `get_or_hash(file)` 공통 API
3. media index 전환
4. derivative queue/worker 전환
5. duplicate detector 전환
6. backup hash와 재사용 가능한 범위 평가
7. cache invalidation event 연결

### 완료 기준

- [ ] 동일 unchanged media에 대한 연속 index/thumbnail에서 두 번째 full hash 제거
- [ ] duplicate 재실행 시 unchanged 파일 hash 재사용
- [ ] 전체 hashed bytes가 baseline보다 대폭 감소
- [ ] inode reuse/mtime race/replace 공격 회귀 test
- [ ] content 변경 시 stale digest 사용 0

---

## Phase 7 — Durable Metadata Catalog 구축 [P1]

### 목표

Files/Search/Media/Duplicate/Sync가 매 요청 filesystem tree를 독립적으로 스캔하지 않게 한다.

### 현재 문제 예

- `control.rs::search_files`는 `WalkDir`를 수행하고 작은 파일 내용을 즉시 읽는다.
- `control.rs::duplicate_groups`는 tree scan 후 size group마다 hash한다.
- `sync_catalog.rs`도 filesystem walk 기반 catalog seed/reconcile가 필요하다.

### catalog schema 개념

```text
file_objects
- object_id
- scope
- path
- parent_path / parent_id
- kind
- size
- mtime_ns
- ctime_ns
- device/inode
- mime
- owner
- revision
- content_sha256
- deleted
- indexed_generation
```

추가:

- directory child counts
- media metadata
- FTS searchable name/text
- event generation

### source of truth

filesystem이 최종 source of truth다. DB catalog는 authoritative path policy와 consistent cache 역할을 한다.

### mutation path

shNAS 내부 mutation은 filesystem publish + durable outbox/event를 함께 남긴다.

```text
filesystem operation
→ DB mutation/outbox transaction
→ catalog worker
→ search/media/duplicate consumers
```

### 외부 writer 처리

Samba/WebDAV처럼 shNAS API 밖에서 발생하는 변경을 지원해야 한다.

우선순위:

1. Samba VFS/audit/event integration 가능성 검토
2. inotify/fanotify 기반 watcher
3. overflow/missed event 대비 periodic bounded reconciliation
4. startup reconciliation

watcher만 믿지 않는다. overflow 시 full/bounded reconcile로 복구 가능해야 한다.

### 완료 기준

- [ ] folder listing/search hot path에 full-tree WalkDir 없음
- [ ] shNAS mutation이 즉시 catalog event 생성
- [ ] Samba/WebDAV 외부 변경이 eventual catalog에 반영
- [ ] watcher overflow 후 reconcile 가능
- [ ] catalog 삭제/재생성으로 filesystem에서 복구 가능

---

## Phase 8 — Search / Duplicate / Media를 Catalog 기반으로 전환 [P1]

### 8A. Search

현재 실시간 tree walk/content read를 제거한다.

- filename/path: SQLite indexed query
- text: SQLite FTS5 또는 별도 embedded index 검토
- content extraction: background worker
- query request는 indexing을 수행하지 않음

### 8B. Duplicate

- size grouping: catalog
- known SHA-256 grouping: hash cache
- unknown hash만 background 계산
- 결과 generation/version 저장

### 8C. Media

- upload completion event → media index
- file identity cache 재사용
- thumbnail/preview job dedupe
- stale derivative invalidation은 source identity 기반

### 완료 기준

- [ ] 검색 request가 filesystem 전체를 읽지 않음
- [ ] duplicate request가 즉시 full hash scan을 시작하지 않음
- [ ] gallery/index가 catalog query 중심
- [ ] search/duplicate/media 작업 중 hashed/read bytes가 baseline보다 감소

---

## Phase 9 — Event Journal / Outbox / Worker Core 통합 [P1]

### 목표

subsystem별 queue/lease/retry 구현을 공통 durable job/event primitive로 수렴한다.

### 공통 모델

```text
Event
- id
- type
- object_id/path
- generation
- payload
- created

Job
- id
- kind
- dedupe_key
- state
- lease_owner
- lease_fence
- lease_expires
- attempts
- retry_at
- result
```

### 대상

- media index outbox
- derivative jobs
- notification events
- backup jobs
- restore jobs
- archive/dedup jobs
- catalog reconcile jobs

### 요구사항

- at-least-once delivery
- idempotent consumer
- fencing token
- dedupe key
- exponential backoff
- dead-letter/failed state
- startup reconciliation
- bounded batch claim

### 완료 기준

- [ ] 새로운 worker가 자체 lease schema를 만들 필요 없음
- [ ] 공통 job metrics 제공
- [ ] duplicate job 실행 방지
- [ ] process kill 후 안전한 reclaim

---

## Phase 10 — StorageBackend Core 확대 [P1]

### 목표

OS를 새로 만들지 않고 DSM/TrueNAS의 filesystem-native 이점을 adapter로 흡수한다.

### 기존 자산

현재 snapshot 쪽에는 backend abstraction의 기반이 있다. 이를 snapshot 전용이 아니라 storage capability layer로 확장한다.

### 계약 예

```rust
trait StorageBackend {
    fn capabilities(&self) -> StorageCapabilities;
    fn snapshot(...);
    fn restore_snapshot(...);
    fn clone_file(...);
    fn clone_tree(...);
    fn quota(...);
    fn usage(...);
    fn scrub_status(...);
    fn start_scrub(...);
    fn health(...);
    fn sync_barrier(...);
}
```

### capabilities

- native_snapshot
- point_in_time_snapshot
- reflink
- checksums
- scrub
- self_healing
- native_quota
- send_receive
- clone_range

### adapters

#### ext4 fallback

현재 application snapshot/backup 방식 유지. 지원하지 않는 capability는 명확히 `unsupported`.

#### Btrfs

- subvolume boundary 설계
- readonly snapshot
- reflink clone
- qgroup은 신뢰성/운영 복잡도를 benchmark/검증 후 사용
- scrub status
- send/receive는 별도 phase

#### ZFS

- dataset boundary
- snapshot/clone
- quota
- scrub/status
- send/receive

### 중요한 원칙

shNAS API가 `btrfs`/`zfs` shell command를 여기저기 직접 호출하지 않는다. privileged operation은 maintenance-controller/StorageBackend 경계를 통한다.

### 완료 기준

- [ ] application code가 filesystem 종류를 직접 분기하지 않음
- [ ] ext4 fallback regression 유지
- [ ] Btrfs/ZFS adapter contract test
- [ ] native snapshot backend에서 app-level copy 경로 우회

---

## Phase 11 — Namespace / ACL / Quota 일관성 [P1]

### 목표

HTTP, WebDAV, Samba, Sync가 같은 파일을 서로 다른 규칙으로 해석하지 않게 한다.

### 작업

1. canonical scope/path resolver 공통화
2. owner/ACL evaluation 공통 library화
3. quota accounting source 통합
4. Shared ownership 변경 event 통합
5. rename/move/copy semantics matrix 정의
6. hidden/internal directory 정책 통일
7. ETag/revision generation 통일
8. sync file_id/revision과 catalog object_id 연결
9. Samba 외부 mutation 후 ownership/cached quota reconcile

### 완료 기준

- [ ] 동일 파일의 HTTP/WebDAV/Sync object identity가 연결됨
- [ ] protocol 간 rename 후 stale metadata 없음
- [ ] quota가 protocol별로 다르게 보이지 않음

---

## Phase 12 — Control Plane Cache & API Latency [P1]

### 목표

작은 API가 매번 비싼 filesystem/DB/system probe를 수행하지 않게 한다.

### 후보

- lifecycle/recovery status
- capability set
- storage health summary
- quota/usage cache
- user profile/capability metadata
- service status

### 원칙

- TTL만 사용하는 막연한 cache보다 event invalidation 우선
- security/authorization 결과를 위험하게 장기 cache하지 않음
- stale 허용 범위를 endpoint별로 명시

### 완료 기준

- [ ] health/capability hot API에서 반복 system scan 제거
- [ ] cache invalidation test
- [ ] p95/p99 개선

---

## Phase 13 — Directory Listing / Pagination 최적화 [P1]

### 목표

대형 directory에서도 전체 entry materialize/sort 비용을 통제한다.

### 현재 대상

`rust/src/files.rs`의 `read_dir` + Vec sort/list path.

### 개선 단계

1. 현재 listing 크기 distribution 계측
2. threshold 이상 directory는 catalog-backed pagination
3. stable cursor 정의
4. directory child count를 catalog에서 유지
5. sort key index 추가
6. UI infinite/virtualized list와 API cursor 계약 정리

### 완료 기준

- [ ] 대형 directory request에서 전체 child Vec materialize 제거
- [ ] cursor 중복/누락 regression 0
- [ ] concurrent rename/create 중 pagination consistency 계약 명시

---

## Phase 14 — Archive / Document / PDF / Media Pipeline 최적화 [P2]

### 목표

외부 엔진/임시파일/압축 작업을 data plane과 명확히 분리하고 재사용 가능한 client/cache를 사용한다.

### 작업

- PDF/OnlyOffice client reuse
- archive bundle이 temp file을 생성한 뒤 Nginx offload 가능한지 검토
- generated artifact cache identity 정의
- thumbnail/preview cache eviction policy
- identical document conversion dedupe
- worker concurrency를 공통 scheduler에서 제어
- 외부 process spawn 수 계측

### 완료 기준

- [ ] 반복 동일 변환의 중복 작업 감소
- [ ] 외부 엔진 connection reuse
- [ ] 생성 완료 artifact의 byte relay 최소화

---

## Phase 15 — Production Rust Build Profile [P2]

### 현재

`rust/Cargo.toml` release profile:

```toml
[profile.release]
lto = false
codegen-units = 16
panic = "abort"
strip = true
```

### 목표

컴파일 옵션은 추측으로 바꾸지 않고 benchmark로 선택한다.

### 후보 matrix

- baseline: 현재 설정
- `lto = "thin"`
- `lto = "fat"`
- `codegen-units = 1/4/16`
- `opt-level = 3`
- PGO 후보
- target CPU 정책은 portable image 요구와 충돌 여부 검토

### 평가

- API CPU time
- JSON-heavy routes
- hash/crypto path
- upload control path
- binary size
- build time은 production runtime 판단의 부차 지표

### 규칙

3% 미만의 불안정한 미세 개선을 위해 portability/build complexity를 늘리지 않는다.

### 완료 기준

- [ ] production profile 선택 근거 benchmark artifact 존재
- [ ] ARM64/x86-64 portability 정책 명시
- [ ] release runbook에 profile 고정

---

## Phase 16 — Memory Allocation / Buffer Strategy [P2]

### 목표

byte-heavy 작업의 불필요한 allocation/copy를 줄인다.

### 대상

- upload body chunks
- hash buffers
- backup chunks
- archive streams
- sync upload/download
- Vault encrypted chunks

### 작업

- buffer size를 subsystem별 임의 값이 아니라 workload benchmark로 정리
- `Bytes` zero-copy clone 가능한 경로 유지
- 큰 `Vec` 재할당 제거
- reusable buffer pool은 contention/보안 지우기 비용을 검토 후 제한적으로 사용
- 민감 plaintext buffer는 reuse 정책에 보안 요구 반영

### 완료 기준

- [ ] peak allocation과 allocation count 감소
- [ ] 메모리 최적화로 plaintext lifetime이 늘어나지 않음

---

## Phase 17 — Concurrency / Scheduler / Backpressure [P2]

### 목표

subsystem이 각자 무제한 concurrency를 만들어 tail latency를 악화시키지 않게 한다.

### 범위

- hash workers
- thumbnail/ffmpeg
- archive
- backup
- restore
- search indexing
- sync
- document conversion

### 공통 scheduler class

```text
LATENCY_CRITICAL
INTERACTIVE
BACKGROUND_IO
BACKGROUND_CPU
MAINTENANCE
```

각 class에 semaphore/backpressure를 제공한다.

### 원칙

하드웨어 코어 수에 고정된 숫자를 문서화하지 않는다. runtime concurrency는 capability/default + measurement로 결정한다.

### 완료 기준

- [ ] background 작업이 interactive p99를 과도하게 악화시키지 않음
- [ ] queue saturation 시 명확한 backpressure/error
- [ ] starvation test

---

## Phase 18 — Protocol-Specific 성능 마감 [P2]

### SMB

Samba 자체 재작성 금지. 다음만 검증한다.

- config 옵션 중 안전한 performance 관련 설정
- aio/sendfile 지원 여부
- durable handles/oplocks/leases correctness
- xattr/ACL mapping
- VFS event integration

### WebDAV

- GET/HEAD offload
- PROPFIND metadata catalog 활용 가능 범위
- ETag/revision 통일
- connection reuse

### Sync

- catalog change generation을 delta feed의 source로 활용
- unnecessary tree diff 최소화
- hash cache 재사용

### HTTP

- offload 가능한 모든 file path 통일
- auth/control response cache policy 정리

---

## Phase 19 — Crash/Chaos Regression Matrix [P0 지속]

이 단계는 마지막에 한 번 하는 것이 아니라 Phase 2 이후 모든 구조 변경에 계속 적용한다.

### failure injection

- DB transaction 직전/직후 kill
- file sync 직전/직후 kill
- rename 직전/직후 kill
- worker lease 중 kill
- watcher overflow
- catalog DB 삭제/손상
- file externally modified during hash
- share transfer interrupted
- backend snapshot command 실패

### 합격 조건

- false success 없음
- orphan state는 reconcile 가능
- user data가 silent disappear하지 않음
- rollback/retry가 idempotent

---

## Phase 20 — Performance Release Gate [P1]

### 목표

한 번 빨라진 뒤 다시 느려지는 것을 막는다.

### PR/release gate

최소 benchmark suite:

1. health/auth API
2. directory list small/large
3. X-Accel ordinary download control path
4. public share download
5. direct upload
6. resumable upload
7. search
8. duplicate scan
9. media index/thumbnail
10. DB contention workload

### 정책 예

- p95 10% 이상 악화 → review/block
- p99 큰 악화 → 평균이 좋아도 block
- logical 1GB upload당 sync count 증가 → 근거 없으면 block
- unchanged repeat workload hash bytes 증가 → block
- full-tree scan 신규 추가 → architecture review

정확한 threshold는 Phase 1 baseline의 변동폭을 측정한 뒤 고정한다.

---

# 6. 우선순위와 의존성

## Wave A — 즉시 효과 / 저위험

1. Phase 1 observability/benchmark
2. Phase 3 shared HTTP clients
3. Phase 2 offload 가능한 public/media path
4. Phase 15 build profile A/B

이 Wave는 구조를 크게 바꾸지 않고 measurable overhead를 줄인다.

## Wave B — I/O 핵심

5. Phase 5 upload durability protocol
6. Phase 6 file identity/hash cache
7. Phase 4 DB access layer

이 Wave부터 crash/integrity regression이 필수다.

## Wave C — NAS platform core

8. Phase 7 metadata catalog
9. Phase 9 event/job core
10. Phase 8 search/duplicate/media 전환
11. Phase 11 namespace/ACL/quota 통일
12. Phase 13 listing pagination

이 Wave가 shNAS를 단순 파일 웹앱에서 NAS platform으로 바꾸는 핵심이다.

## Wave D — filesystem-native integration

13. Phase 10 StorageBackend 확대
14. Btrfs adapter
15. ZFS adapter
16. protocol별 capability integration

## Wave E — 마감

17. Phase 12 control cache
18. Phase 14 document/media pipeline
19. Phase 16 allocation/buffer
20. Phase 17 scheduler/backpressure
21. Phase 18 protocol tuning
22. Phase 20 release gate 강화

---

# 7. 예상 영향도

하드웨어와 무관한 소프트웨어 구조 기준의 예상 우선순위다.

| 개선 | 처리량 영향 | latency 영향 | CPU 영향 | I/O 영향 | 위험 |
|---|---:|---:|---:|---:|---:|
| Share/Media X-Accel | 높음 | 중간 | 매우 높음 감소 | 낮음 | 중간 |
| shared reqwest client | 낮음~중간 | 중간 | 중간 감소 | 낮음 | 낮음 |
| Upload durability 재설계 | 매우 높음 가능 | 높음 | 낮음 | 매우 높음 | 매우 높음 |
| Hash cache | 중간~높음 | 높음 | 높음 감소 | 매우 높음 감소 | 중간 |
| DB access layer | 중간 | 중간~높음 | 중간 | 낮음 | 중간 |
| Metadata catalog | 중간 | 매우 높음 | 높음 감소 | 매우 높음 감소 | 높음 |
| Search index | 낮음 | 매우 높음 | 높음 감소 | 매우 높음 감소 | 중간 |
| StorageBackend native snapshot | 기능/복구 중심 | 높음 | 중간 | 매우 높음 | 높음 |
| LTO/CGU | 낮음 | 낮음 | 낮음~중간 | 없음 | 낮음 |
| Scheduler/backpressure | 중간 | p99 매우 높음 | 중간 | 중간 | 중간 |

---

# 8. 하지 않을 것

다음은 기본 로드맵에서 제외한다.

- shNAS 전용 Linux kernel 개발
- 자체 init/systemd 대체
- Samba 자체 재구현
- Rust로 SMB 프로토콜 새 구현
- PostgreSQL을 성능 이유만으로 도입
- Redis를 캐시라는 이유만으로 도입
- microservice 분할 자체를 목표로 함
- 모든 container를 host-native daemon으로 변경
- unsafe mmap/direct-I/O를 benchmark 없이 적용
- fsync를 단순히 제거
- checksum/security 검증을 속도 때문에 비활성화

이 중 하나가 필요하다는 주장은 반드시 benchmark와 명확한 bottleneck evidence가 있어야 한다.

---

# 9. 단계별 PR 규칙

각 단계는 가능한 한 작은 PR/commit 단위로 나눈다.

각 PR에 포함할 것:

1. 현재 병목 수치
2. 변경 의도
3. 변경 파일
4. correctness invariant
5. benchmark before/after
6. failure test
7. feature flag/rollback 방법
8. DB schema migration이 있다면 downgrade/restore 정책

한 PR에서 catalog + DB pool + upload durability처럼 여러 core를 동시에 바꾸지 않는다.

---

# 10. 권장 신규 모듈 구조

최종적으로 다음 구조를 목표로 한다. 실제 이름은 구현 중 조정 가능하다.

```text
rust/src/
  core/
    db.rs
    events.rs
    jobs.rs
    catalog.rs
    identity.rs
    durability.rs
    metrics.rs

  storage/
    mod.rs
    ext4.rs
    btrfs.rs
    zfs.rs
    health.rs

  transfer/
    accel.rs
    range.rs
    share.rs

  services/
    http_clients.rs
    document_engine.rs

  files.rs
  uploads.rs
  media.rs
  backup.rs
  snapshots.rs
  webdav.rs
  sync_catalog.rs
  ...
```

초기에 파일 이동 자체를 목표로 하지 않는다. 먼저 interface를 만들고 기존 모듈을 단계적으로 연결한 뒤 마지막에 구조를 정리한다.

---

# 11. 상세 완료 체크리스트

## Data Plane

- [ ] ordinary file X-Accel regression suite
- [ ] public share offload policy
- [ ] WebDAV GET offload 검토/구현
- [ ] media artifact offload
- [ ] Range/HEAD 공통 helper
- [ ] streaming-only path 목록 명시

## HTTP Clients

- [ ] WebDAV shared client
- [ ] PDF shared client
- [ ] OnlyOffice/other internal client inventory
- [ ] timeout/connect/redirect policy

## Database

- [ ] DbAccess interface
- [ ] read/write access policy
- [ ] statement cache
- [ ] transaction metrics
- [ ] slow query report
- [ ] hot subsystem migration
- [ ] direct db::open lint/review rule

## Upload

- [ ] durability state model
- [ ] sync syscall counter
- [ ] sync_data feasibility
- [ ] marker/journal redesign
- [ ] crash matrix
- [ ] group commit feasibility
- [ ] final directory durability

## Identity/Hash

- [ ] FileIdentity contract
- [ ] content identity table
- [ ] upload digest seed
- [ ] media reuse
- [ ] derivative reuse
- [ ] duplicate reuse
- [ ] invalidation race tests

## Catalog

- [ ] file_objects schema
- [ ] initial rebuild
- [ ] internal mutation events
- [ ] watcher
- [ ] watcher overflow handling
- [ ] periodic reconciliation
- [ ] catalog rebuild tool

## Search

- [ ] filename/path index
- [ ] FTS decision
- [ ] background content extractor
- [ ] no request-time full scan

## Jobs

- [ ] common lease/fence
- [ ] retry/backoff
- [ ] dedupe
- [ ] dead-letter
- [ ] media migration
- [ ] backup/notification migration evaluation

## Storage Backend

- [ ] common capability contract
- [ ] ext4 fallback
- [ ] Btrfs adapter
- [ ] ZFS adapter
- [ ] privileged operation boundary
- [ ] native snapshot
- [ ] reflink
- [ ] scrub
- [ ] quota

## Protocol Consistency

- [ ] canonical path/object id
- [ ] HTTP/WebDAV/Sync revision alignment
- [ ] Samba external change integration
- [ ] shared owner reconciliation
- [ ] quota reconciliation

## Runtime

- [ ] benchmarked Cargo release profile
- [ ] allocation metrics
- [ ] concurrency classes
- [ ] backpressure
- [ ] interactive/background isolation at scheduler level

## Release

- [ ] performance baseline artifact
- [ ] regression threshold
- [ ] crash regression suite
- [ ] migration gate
- [ ] rollback runbook update

---

# 12. 최종 Acceptance Matrix

| 영역 | 목표 상태 |
|---|---|
| HTTP 파일 전송 | control만 Rust, payload는 가능한 경우 kernel/Nginx offload |
| SMB | Samba 유지, catalog/event와 통합 |
| WebDAV | client reuse + GET 효율화 + 공통 identity |
| Upload | 명시적 durability protocol, 최소 필요 barrier |
| Metadata DB | 공통 SQLite access layer + index/cache |
| Search | persistent index, request-time full tree scan 없음 |
| Duplicate | catalog + cached digest |
| Media | upload digest/cache/event 기반 index/derivative |
| Sync | common catalog revision/change feed |
| Snapshot | StorageBackend capability 사용 |
| Backup | common identity/event 활용, integrity 유지 |
| Workers | durable common job/lease primitive |
| Build | benchmark로 선택된 production profile |
| Observability | software bottleneck을 route/subsystem별로 수치화 |
| Release | 성능 + correctness 회귀 자동 gate |

---

# 13. 최종 판단 기준

shNAS가 다음 상태가 되면 소프트웨어 구조만 놓고 DSM/TrueNAS와 비교할 때 더 이상 "일반 웹 애플리케이션 위에 NAS 기능을 얹은 구조"가 아니라 **NAS platform**으로 본다.

1. byte transfer hot path가 kernel/offload 중심이다.
2. 파일 metadata와 content identity가 공통 core에 있다.
3. 모든 기능이 tree scan/hash를 제각각 반복하지 않는다.
4. durability가 protocol로 정의되어 있다.
5. external protocol writer 변경을 catalog가 따라간다.
6. filesystem-native capability를 backend adapter로 사용할 수 있다.
7. 성능을 릴리스마다 자동 측정하고 회귀를 차단한다.
8. 이 모든 최적화가 기존 crash-safety와 security invariant를 유지한다.

**최종 방향: shNAS를 새 OS로 다시 만들지 않는다. 현재 Rust 코드베이스를 `shNAS Core + Data Plane + StorageBackend` 구조로 진화시킨다.**

---

## 2026-08-27 r143 이후 실행 원칙

r143 공정 비교와 디바이스 계측으로 현재 raw-file 구조의 durable unique-write ceiling이 약 94 MiB/s임을 확인했다. 반복 바이트처럼 압축/중복제거 가능한 데이터의 **논리 처리량**과 실제 새 물리 바이트 기록량을 분리해서 보고한다.

다음 구조 변경은 WebDAV 함수 단독 최적화가 아니라 다음 계약을 함께 만족해야 한다.

- Samba에서 일반 POSIX 파일처럼 동일 namespace/내용/mtime/locking을 관찰할 것
- Nginx X-Accel 또는 동등한 zero/low-copy read path를 유지할 것
- worker/search/snapshot/restore가 raw path를 직접 읽는 기존 계약을 깨지 않을 것
- crash 후 manifest/object/refcount와 visible file state를 재조정할 수 있을 것
- dedup/compression으로 얻는 논리 처리량과 high-entropy unique-write 처리량을 따로 계측할 것
- encrypted/private data의 dedup leakage, cross-user hash oracle, symlink/path escape, quota/refcount race를 보안 gate에 포함할 것

r144에서는 이 구조 변경 전에 WebDAV strong ETag 일관성을 먼저 닫는다. PUT/PROPFIND가 사용하는 ns-mtime/size/ctime validator를 유지하면서 X-Accel GET이 같은 ETag를 노출하고, 조건부 GET/PUT 및 Range/If-Range 의미가 동일해야 한다.

## 2026-08-27 r144 완료 및 다음 구조 후보

r144 strong ETag consistency는 production으로 승격됐다. PUT/GET/PROPFIND가 동일한 ns-mtime/size/ctime validator를 사용하고, 조건부 GET/PUT 및 Range/If-Range 의미를 Rust가 일관되게 판정한다. ordinary GET/HEAD는 X-Accel/Nginx sendfile을 유지한다. 직접 조건부 read는 `O_NOFOLLOW` fd와 identity recheck를 사용한다.

검증 결과: Rust 244/244, architecture lint, crash/durability 9/9, schema54 migration preflight, staged release, protocol matrix 모두 PASS. 배경 CPU 부하를 상쇄한 paired 성능 중앙값은 r139 대비 small GET RPS 95.25%, p95 ratio 97.75%, warm 256 MiB c2 98.89%로 release parity gate를 만족했다. production은 image `sha256:cd2e42cf492f376f5c6f11cf4ba3ebcd306b4528d363b1f7265bfe813ae76853`이며 7개 Rust 서비스 restart0, Samba unchanged/healthy 상태로 확인됐다.

다음 후보는 transparent storage architecture spike다. 구현 전부터 다음을 필수 계약으로 둔다.

- high-entropy unique / compressible unique / duplicate 세 workload를 분리하고 logical bytes와 physical new bytes를 동시에 계측한다.
- Samba, X-Accel, worker, search, snapshot, restore가 보는 namespace/content/mtime/locking 계약을 유지하거나 전체 소비자를 같은 release에서 명시적으로 전환한다.
- compression/dedup/CAS metadata와 visible file state의 crash reconciliation 및 idempotent rollback을 증명한다.
- cross-user dedup leakage/hash oracle, encrypted/private object sharing, refcount/quota race, GC/use-after-free, symlink/path escape를 보안 gate로 둔다.
- high-entropy unique write가 물리 디바이스 한계를 넘지 못하는 것은 실패가 아니라 정상이다. 그 경우에는 더 빠른/striped Block Volume을 hardware path로 선택한다.

## 2026-08-27 r145 비파괴 storage discovery

r145 discovery에서는 production을 변경하지 않고 storage 구조 후보를 좁혔다. 197개 raw-path match를 production 106 / test-only 91로 분류했고, Samba bind mount, Nginx X-Accel, Rust direct file I/O, lifecycle, snapshot/restore, SQLite/WAL, catalog/watcher, worker가 동일 POSIX tree를 전제로 한다는 것을 확인했다. 따라서 WebDAV-only CAS는 첫 후보에서 제외한다.

1차 후보는 **Btrfs normal CoW/checksum + normal zstd compression + 기존 FICLONE 경로**다. 첫 실험에서는 `compress-force`, `autodefrag`, NOCOW/nodatasum, global continuous dedupe, native snapshot/qgroup을 섞지 않는다. 같은-owner/scope FIDEDUPERANGE는 Btrfs 기본 의미론이 통과한 뒤 독립 후보로 둔다.

현재 ext4는 synchronous `discard`와 weekly `fstrim.timer`가 동시에 활성화돼 있으므로, discard 정책은 별도 disposable ext4 A/B로 분리한다. RAM-only zstd CPU 상한은 level 1에서 약 1.5 GiB/s 이상으로 현재 ~94 MiB/s device ceiling보다 충분히 높았지만, 이는 Btrfs 실제 처리량 주장이 아니다.

SQLite는 data root 내부에서 WAL + `secure_delete=ON`을 사용하므로 Btrfs 후보는 transaction/checkpoint p50/p95/p99, mixed file I/O, kill/restart, quick_check를 독립 gate로 통과해야 한다. `self_healing`은 filesystem type만으로 true라고 주장하지 않고 checksum detection과 실제 redundant repair capability를 topology/profile 기반으로 분리한다.

Discovery 시점에는 disposable filesystem 생성/포맷이 승인 경계였고 production `/dev/sda`, `/dev/sda1`, live data root 대상 format/remount는 금지했다. 이후 명시적 승인을 받아 새 `/tmp` loop image에만 destructive 테스트를 수행했으며 production storage는 그대로 유지했다.

Evidence: `.ops-backups/20260827-143545-r145-storage-architecture-discovery`.

## 2026-08-27 r145 disposable Btrfs validation

새 8 GiB sparse image를 `/dev/loop15`에 연결하고 backing-file/loop target guard를 매 단계 확인한 뒤, Btrfs no-compression과 normal `compress=zstd:3`를 순서대로 검증했다. 두 변형 모두 POSIX mode/hardlink/rename/xattr/fsync, FICLONE reflink/CoW isolation, SQLite WAL/NORMAL/`secure_delete=ON`, 동시 writer, kill/restart `quick_check`, scrub 및 read-only `btrfs check`를 통과했다. zstd 변형에서는 Samba 실제 SMB I/O, POSIX ACL, symlink escape 차단, Samba↔WebDAV 상호운용과 r144 Nginx X-Accel/WebDAV 전체 protocol matrix도 통과했다.

투명 압축의 allocation 효과는 확인됐다. comparable mix의 Data Used는 no-compression 약 536.9 MiB에서 zstd 약 282.9 MiB로 줄었고, 별도 512 MiB zero 파일은 Data Used를 정확히 16 MiB 늘린 반면 512 MiB high-entropy 파일은 정확히 512 MiB 늘렸다. loopback이므로 이 결과는 semantics/allocation 증거이며 absolute throughput 또는 production performance 우위 주장이 아니다.

StorageBackend capability는 filesystem type만 보고 `self_healing=true`를 반환하지 않도록 보수화했다. `native_checksum`/scrub은 손상 감지 capability이고 실제 repair는 redundant data topology가 증명될 때만 별도로 주장한다. single-device Btrfs `Data,single`은 자동 데이터 복구 구성으로 표시하지 않는다.

archive FIDEDUPERANGE 경로도 r145에서 보강했다. queue/payload submitter 일치, **home-only scope**, shared fail-closed, lifecycle/control path 제외, pinned root + `openat2(RESOLVE_BENEATH|RESOLVE_NO_SYMLINKS|RESOLVE_NO_MAGICLINKS)`, source/destination identity 및 range validation, ioctl destination status와 exact `bytes_deduped` 검증을 요구한다. `.vaults/{user}`는 home scope 밖이라 encrypted vault 데이터가 이 dedupe 경로에 들어오지 않는다. 실제 Btrfs에서는 8 MiB home dedupe 성공 + CoW 분리와 shared/principal/symlink/different-data/internal-path 5개 fail-closed를 확인했다.

검증은 architecture lint **22/22 PASS**, Rust release-optimized **248/248 PASS**다. evidence-only candidate는 `shnas-rust:all-features-20260827-r145-storage-correctness`, image `sha256:0f36a558cbbc85bc04a25cf6eeb161b5d14d36ba34ffebaf05d544e03a3a5adc`이며 production에는 배포하지 않았다. 테스트 종료 후 loop/image/mount, synthetic container/port/credential을 모두 제거했고 production은 exact r144/ext4 상태를 유지했다.

다음 단계는 **dedicated/new test BlockVolume**에서 ext4 baseline과 Btrfs normal zstd의 fair throughput/p50/p95/p99/physical-byte matrix를 수행하는 것이다. ext4 synchronous discard vs periodic trim은 별도 A/B로 유지하고, shared dedupe는 Samba/POSIX writer까지 포함하는 atomic owner fencing이 생기기 전까지 활성화하지 않는다.

Evidence: `.ops-backups/20260827-184416-r145-disposable-btrfs-validation`.



## 2026-08-27 r146 storage-performance preflight

r146에서는 production을 변경하지 않고 다음 storage-performance 단계의 실행 가능성을 먼저 확인했다. 호스트에는 production `/dev/sda` 외 별도 BlockVolume이 없고 OCI CLI도 없으므로, 직접 디바이스에서 ext4 baseline과 Btrfs zstd를 공정하게 비교하는 실험은 외부에서 dedicated/new test volume을 attach하기 전에는 수행하지 않는다.

별도 ext4 discard policy 실험은 6 GiB sparse `/tmp` image와 guarded loop까지만 준비했다. `mkfs.ext4`는 destructive-action guard에서 포맷 전 차단됐고 loop/image/mount를 즉시 정리했다. 따라서 live ext4의 synchronous `discard`를 바꿀 근거는 아직 없으며, 이 A/B는 명시적 destructive 승인 후 disposable target에만 실행한다.

동시에 r145 correctness 후보가 현재 ext4 data plane을 회귀시키는지 비파괴 parity를 확인했다. 초기 dual-port small GET은 86.19% RPS로 실패했지만, 같은 r144 image끼리도 pair ratio가 0.693~1.489로 흔들릴 정도로 unrelated CPU load가 컸다. image port swap에서는 candidate/stable **100.53% RPS / 98.07% p95**, 최종 same backend port + same Nginx + alternating image 실험에서는 **95.42% RPS / 108.24% p95**로 >=95% / <=110% gate를 통과했다. PROPFIND도 97.23% RPS / 107.28% p95, warm 256 MiB c2도 98.37% throughput / 98.06% p95로 통과했다. warm large-file 수치는 page-cache diagnostic이지 physical storage throughput이 아니다.

따라서 r146 결론은 **software parity PASS after noise control, production promotion 없음**이다. 다음 구조 성능 증거는 dedicated/new test BlockVolume에서 logical bytes / physical new bytes / durability / p50-p95-p99를 함께 측정해야 한다. 이 호스트에서 small-request benchmark를 해석할 때는 same-image control과 same-port image swap을 필수로 둔다.

Evidence: `.ops-backups/20260827-211736-r146-storage-performance-preflight`.


## 2026-08-27 r147 destructive storage-test guard hardening

사용자가 disposable ext4 A/B 진행을 명시적으로 허용했지만, 현재 ChatGPT host에서는 MCP가 발급한 one-time destructive challenge의 승인 write 자체가 상위 safety layer에서 차단됐다. 우회하지 않았고 `mkfs.ext4`는 실행되지 않았다. 새 `/tmp` sparse image 두 개와 loop도 mount 전에 즉시 detach/delete했으므로 production `/dev/sda*`에는 변화가 없다.

대신 재실행 안전성을 코드로 고정했다. `scripts/storage_test_target_guard.py`는 read-only이며 live root/data source와 parent disk, mounted target, loop backing mismatch, blank-media 조건 위반을 fail-closed 처리한다. 실제 검증에서 `/dev/sda1`과 `/dev/sda`를 거부했고, 정확한 backing을 가진 새 blank loop만 허용했으며 backing mismatch를 거부했다.

`scripts/storage_discard_benchmark.py`는 format/mount를 하지 않고 이미 준비된 두 ext4 test filesystem만 사용한다. production path를 쓰기 전에 거부하고 `discard`/no-`discard` mount 의미를 확인하며 sample 순서를 교차한다. create throughput, unlink p50/p95/p99, delete+`syncfs` wall time, explicit `fstrim` 시간, loop backing allocation 회수를 분리해서 기록한다. self-test와 production-path reject가 통과했고 architecture lint도 **22/22 PASS**다.

r147은 **tooling/safety hardening**이며 실제 discard A/B 결과가 아니다. live ext4 mount option은 그대로 유지한다. 다음 단계는 destructive confirmation이 정상 완료되는 runtime에서 이 두 script로 disposable A/B를 실행하거나, 더 우선적으로 dedicated/new test BlockVolume에서 ext4 vs Btrfs zstd direct-device matrix를 수행하는 것이다.

Evidence: `.ops-backups/20260827-220214-r147-ext4-discard-policy`.


## 2026-08-27 r148 OCI BlockVolume IAM preflight

r148에서는 dedicated BlockVolume을 host에서 자동으로 준비할 수 있는지 read-only로 확인했다. IMDS v2와 임시 `/tmp` OCI SDK 환경을 통해 instance-principal signer 생성은 성공했지만, BlockStorage `list_volumes`와 Compute volume-attachment 조회는 모두 IAM `NotAuthorizedOrNotFound`로 거부됐다. `/home/ubuntu/.oci/config`, `/root/.oci/config`, OCI credential environment도 없었고 cloud resource는 생성하지 않았다. 임시 SDK venv는 검사 후 제거했다.

다음 자동화에 필요한 최소 권한은 target compartment의 instance dynamic group에 `manage volumes`, `manage volume-attachments`, `use instances`를 부여하는 것이다. 권한이 열리면 먼저 read-only inventory가 성공하는지 확인하고, 그 다음 명시적 temporary volume 생성 → attach → `scripts/storage_test_target_guard.py` 검증 → ext4/Btrfs direct-device matrix → cloud resource 삭제 순서로 진행한다.

r148은 IAM preflight이며 성능 결과가 아니다. production은 exact r144로 유지한다. Evidence: `.ops-backups/20260827-221709-r148-oci-blockvolume-preflight`.

## 2026-08-28 schema59 LDAP/Active Directory source candidate

schema55~58 제품 후보 위에 LDAP/AD 인증과 안정적인 로컬 계정 매핑을 schema59로 추가했다. 전송은 인증서를 검증하는 LDAPS 또는 StartTLS만 허용하고, 사용자 입력은 RFC4515 방식으로 escape한 뒤 exact-one-result 검색을 요구한다. 실제 자격 증명은 검색 결과의 정확한 DN으로 다시 bind해 검증한다. 로컬 매핑 키는 provider ID와 `entryUUID`/binary `objectGUID` 같은 stable subject이며 username/DN 변경에 종속되지 않는다. 자동 생성 role은 항상 `user`이고 LDAP password는 저장하지 않는다. required group은 direct membership만 지원하며 nested AD group 기능으로 과장하지 않는다.

후보 image는 `sha256:6755d5a40e73bd06e9c792022ba38a48c30ba3940bb01934b7b57d03a5ac83c8`, binary SHA-256은 `698266781481344c8cab13f54ea46b8e7a62928061d9a54894642104fee01970`이다. release-optimized Rust **280/280**, architecture lint **25/25**, 실제 private-CA OpenLDAP StartTLS E2E **13/13**, schema55~59 combined HTTP 회귀 **19/19**, production read-only clone schema54→59 두 번 migration과 staged health가 통과했다.

ordinary GET/PROPFIND/durable PUT parity는 아직 닫지 않았다. 두 실행 모두 same-image control까지 크게 흔들린 `inconclusive-noisy-host`였고, 측정 중 범위 밖 `oci_keepalive.py` 프로세스 4개가 합계 약 100% CPU를 사용했다. 실패 결과를 숨기거나 유리한 sample을 선택하지 않고 둘 다 evidence에 보존했다. clean-host exact-r144 parity 재실행이 promotion 전 필수다.

이 후보는 source-only다. production은 exact r144/schema54/ext4이며 restart나 migration을 수행하지 않았다. schema59 DB는 r144 image-only rollback과 호환되지 않으므로, 승격이 별도로 승인되더라도 사전에 검증·복원 연습한 schema54 DB bundle이 필요하다. 상세 경계는 `docs/SHNAS_LDAP.md`, evidence는 `.ops-backups/20260828-schema59-ldap-candidate`다.

## 2026-08-28 schema60 secure desktop-sync pairing source candidate

schema60은 기존 sync engine의 가장 큰 UX/보안 마찰인 수동 bearer token 복사를 browser approval + OS credential vault 흐름으로 대체한다. user code는 keyed hash만 저장하고, client secret은 challenge만 저장한다. 승인 후 token은 처음에는 revoked 상태이며 client-secret 기반 AES-GCM 암호문으로만 재전달된다. 클라이언트가 OS vault 저장을 마친 뒤 ACK해야 활성화되고 암호문은 삭제된다. ACK는 response loss에 대비해 멱등이며, 미ACK 만료 token은 revoke되고 ACK 완료 receipt 만료는 활성 token을 건드리지 않는다. `unpair`는 exact token을 self-revoke한 뒤 로컬 credential을 제거한다.

Exact candidate는 `shnas-rust:schema60-sync-pairing-candidate`, image `sha256:57ab3f1f0a21281be37c3ab5967d3ba306fdaae7fd33d10f323c73a7d4f588ee`, binary SHA-256 `1f85154ead19a5f448c011b25c2ba6dc1fe0cd49a2af59661ae0691eea032d03`이다. release-optimized Rust **284/284**, standalone client **15/15**, architecture lint **26/26**, secure pairing E2E **12/12**, combined HTTP regression **19/19**, production read-only clone schema54→60 2회 migration과 staged health가 통과했다.

ordinary data-plane parity는 `inconclusive-noisy-host`다. same-r144 control 자체가 크게 흔들렸고 candidate는 small GET/PROPFIND/durable PUT gate를 통과했지만 warm large GET median이 throughput 0.910× / p95 1.105×로 threshold를 벗어났다. 이 결과는 숨기지 않고 보존하며 clean-host 재실행 전 promotion 근거로 사용하지 않는다.

production은 exact r144/schema54/ext4 그대로다. schema60 승격에는 clean-host parity, schema54 rollback restore rehearsal, writer quiescence와 명시적 operator 승인이 필요하다. 상세 경계는 `docs/SHNAS_SYNC_PAIRING.md`, evidence는 `.ops-backups/20260828-schema60-sync-pairing-candidate`다.

## 2026-08-28 native desktop sync manager/package source candidate

기존 CLI와 schema60 secure pairing을 사용자 제품으로 묶는 `clients/sync-desktop`을 추가했다. GUI/tray, 명시적 login startup, 최대 64개 folder profile, per-folder schedule/direction/delete/bandwidth, sync-now/pause/resume/status, 로컬 폴더·서버 열기, exact-token unpair를 제공한다. 데이터 작업은 직렬화하고 pause/unpair/shutdown 때 active child를 종료하며 normal exit에서 worker를 join한다. GUI 설정에는 token/password/secret이 없고 자격 증명은 CLI의 OS vault 경계에 남는다.

desktop **7/7**, shared CLI **15/15**, Windows x86_64 cross-check, Linux ARM64 release package 구조와 embedded-binary equality, 추출한 package의 Xvfb 5초 launch가 통과했다. 최초 launch에서 발견된 `libxkbcommon-x11.so` 누락은 Debian dependency `libxkbcommon-x11-0`을 추가해 반복 검증했다. 최종 local `.deb` SHA-256은 `5b547effcdee660c20e8741979bfb40f659baad3a1fcbe1df6c3bf973871be46`이다.

GitHub workflow는 Debian/WiX/Intel-DMG와 checksum release를 정의하지만 아직 remote execution·Windows/macOS installer smoke·signing/notarization·Apple Silicon·auto-update를 증명하지 않았다. 이 항목은 source/package candidate이며 production r144는 변경하지 않았다. schema60 server promotion gate도 그대로 유지한다. 상세는 `docs/SHNAS_SYNC_DESKTOP_APP.md`, evidence는 `.ops-backups/20260828-sync-desktop-candidate`다.
