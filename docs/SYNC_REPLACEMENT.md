# 동기화 교체 원본 보존과 재시도 응답

2026-10-17 구현 후보. SYNC01의 `sync_replace.rs`, `uploads_sync.rs`, schema 81 추가 테이블과 실제 업로드 최종화 통합 계약을 설명한다. 외부 API는 기존 `uploads::complete_sync` / `complete_sync_scoped`를 유지하고 분리 모듈을 재export한다. 실제 SMB 다중 writer·서버 강제 종료·파일시스템 장애 시험을 마치기 전 모든 외부 writer에 대한 원자적 CAS를 보증하지 않는다.

## 보존하는 것은 기존 inode다

동기화가 기존 파일을 교체할 때 원본을 통째로 복사하지 않는다. 준비된 업로드 `.uploads/<id>.part`와 현재 파일을 `renameat2(RENAME_EXCHANGE)`로 교환하고, 밀려난 기존 inode를 `.versions/<opaque-id>`로 `RENAME_NOREPLACE` 이동한다. 이동한 파일을 기존 `versions` 목록에도 등록한다.

이 방법은 큰 원본 파일의 복사 I/O를 없애고, 교체 전에 열어 둔 파일 디스크립터의 후속 쓰기를 같은 inode에 남긴다. 예를 들어 다른 프로그램이 기존 파일을 연 상태에서 동기화가 교체해도 그 프로그램의 이후 append는 보관된 버전 파일에 반영된다. 원래 파일명에는 새 동기화 파일이 남는다.

따라서 이 버전은 **변경될 수 있는 보존 inode**다. 특정 시점의 내용을 고정한 스냅샷이나 읽기 전용 사본으로 표시하지 않는다. `versions.size`는 보존 시점의 관찰값으로, 기존 writer가 계속 쓰면 실제 크기가 달라질 수 있다. 버전 목록과 게시 정보에 `retained_inode`, `mutable`, `automatic_retention`을 표시하여 일반적인 복사 버전과 구분한다.

자동 버전 개수·기간 정리는 `sync_replacements.version_id`가 참조하는 inode를 제외한다. 열린 외부 writer가 모두 닫혔는지를 일반 파일 메타데이터로 증명할 수 없기 때문이다. 기존 업로드 세션의 7일 정리와 이 참조의 수명은 분리한다. 원본과 새 업로드가 차지하는 바이트는 계속 실제 사용량에 포함되며, 공간이 공짜가 되는 것은 아니다. 명시적 보존 해제 정책·UI 없이 자동 정리한다고 주장하지 않는다. 계정 자체의 명시적 purge는 기존 사용자 데이터 삭제 정책을 따른다.

## 경로별 프로세스 간 직렬화

`lock(config, namespace, relative)`는 NAS 루트의 private `.sync-locks` 디렉터리에서 Linux `flock`을 획득한다. 디렉터리는 0700, 파일은 0600이며 symlink·예상치 않은 소유자·다중 hardlink를 거절한다. namespace와 정규화된 상대 경로의 SHA-256으로 4,096개 stripe 중 하나를 고르므로 lock 파일이 파일 개수만큼 무한히 늘지 않는다.

잠금은 `LOCK_EX|LOCK_NB`와 최대 5초 대기를 사용한다. 프로세스가 종료되면 커널이 디스크립터 잠금을 해제한다. 보유 중인 잠금 파일을 지우는 청소 작업은 만들지 않는다. 해시 충돌은 서로 다른 경로를 잠깐 직렬화할 수 있으나 동일 경로의 동시 교체를 허용하지 않는다.

`complete_sync`는 현재 revision을 확인하기 전에 잠금을 얻고 최종 응답 기록까지 유지한다. rename은 `lock_many`로 출발·도착 경로를 함께 잠근다. 이 함수는 stripe 순서로 정렬하고 충돌을 중복 제거해 A→B/B→A와 같은 역순 잠금을 방지한다. 한 번에 최대 64개 경로, 전체 대기 5초다. 이 계약에 참여하는 동기화 writer 사이에서 현재 revision 판단과 게시가 직렬화된다. SMB 프로그램 등 별도 writer가 이 advisory lock을 자동으로 사용한다고 가정하지 않는다.

## 파일 변경 전에 내구 intent를 저장한다

`prepare`는 이미 `prepared`인 업로드 publication과 현재 finalizer를 읽는다. 호출자가 제공한 `Finalizer { generation, token, fence, source_meta }`의 세 임대 값과 실제 행이 정확히 일치하고 임대가 유효해야 한다. 다른 finalizer의 새 값을 그대로 채택하지 않는다. `source_meta`는 호출자가 업로드 FD를 hash하기 전에 보관하고 hash 후 다시 검증한 metadata다. 이 값과 prepare가 연 파일의 나노초 metadata도 같아야 하므로 hash 이후 같은 inode·같은 크기의 변경을 새 정상 버전으로 받아들이지 않는다.

Intent에는 다음을 저장한다.

- 업로드 ID, 소유자, namespace, 상대 경로, 기대 file_id·revision.
- finalizer generation·token·fence.
- 새 업로드와 기대 원본의 device, inode, size, mtime_ns, ctime_ns.
- 루트·도착 부모·업로드 부모·버전 부모 디렉터리의 identity.
- 고유 버전 ID, 새 업로드 SHA-256, 이후 실제로 밀려난 inode와 게시 inode의 identity.

파일 디스크립터를 열 때 symlink를 따라가지 않고, 디렉터리 체인도 `openat(O_DIRECTORY|O_NOFOLLOW)`로 고정한다. 교환과 보관은 이 디렉터리 FD를 기준으로 실행한다. source·target·version 디렉터리가 다른 파일시스템이면 교체 전에 거절한다. 새 파일과 기존 파일을 `fsync`하고 이름의 디렉터리도 동기화한 뒤 SQLite intent를 commit한다.

아직 목적지가 없는 최초 업로드도 `FirstPublication`이 `.uploads` 부모와 목적지 부모를 각각 열린 FD로 고정한다. 그 디렉터리에서 source의 identity를 확인하고 `renameat2(RENAME_NOREPLACE)`로 게시한 뒤 두 부모를 `fsync`한다. 부모 경로가 이후 다른 디렉터리나 symlink로 바뀌어도 그 경로를 새로 따라가서 게시하지 않는다. 게시 뒤 현재 namespace의 경로가 열린 게시 파일과 다르면 성공 receipt를 저장하지 않고 충돌로 처리한다. rename 성공 뒤의 fsync 오류는 finalizer를 남겨 복구하게 한다.

`publish`는 현재 경로·열린 파일 metadata 및 finalizer를 다시 확인한다. EXCHANGE 후 두 디렉터리를 동기화하고 실제 displaced inode를 기록한다. 그 inode를 NOREPLACE로 이동하고 관련 디렉터리를 동기화한 뒤 버전 등록과 `preserved` 상태를 같은 DB 트랜잭션에 기록한다. 원본을 보관하는 과정에는 파일 크기에 비례한 복사가 없다.

교환 직전에 다른 writer가 목적지를 바꿨다면 교환 결과의 displaced inode가 기대 metadata와 다르다. 그 inode도 보존하고 `sync-revision-conflict`를 반환한다. 새 목적지에 다시 역 EXCHANGE를 실행하지 않는다. 교환 뒤 다른 writer가 새 목적지를 또 교체했어도 최신 목적지를 덮지 않고 이전 displaced inode를 보존한다. 공개한 원자적 CAS 보증 대신 이 구체적인 바이트 보존·충돌 동작을 제공한다.

## Chunk와 검사 버전의 일치

동기화 최종화는 incoming FD의 배타 `flock`을 잡고 권한을 먼저 적용한 뒤 metadata를 저장하고 hash한다. `chmod`의 ctime 변경을 hash 이후 변경으로 오인하지 않도록 순서를 고정한다. 길이는 hash 시작 시점의 길이로 제한하고 읽기 뒤 동일 FD의 나노초 metadata와 경로 identity를 확인한다. 계속 append하는 파일 때문에 검사 읽기가 무한히 늘어나지 않는다.

병렬 chunk는 동일 파일 FD의 공유 잠금을, 순차 chunk는 배타 잠금을 쓰기·내구화·DB 반영 동안 유지한다. 최종화나 보존 중인 행은 chunk 생성·할당·쓰기 전에 현재 상태와 generation을 다시 확인하여 거절한다. 이미 검사한 source를 협조적 chunk writer가 최종화 도중 수정할 수 없게 한다. SMB 등 이 잠금에 참여하지 않는 writer는 여전히 나노초 identity 검증과 충돌 처리의 대상이다.

업로드 digest cache도 `seed_open_file`을 통해 검증한 FD와 고정 metadata에 결합한다. 캐시 저장 직전에 mutable pathname을 다시 열어 다른 파일의 metadata에 이전 digest를 붙이지 않는다. 후속 reader는 해당 inode/나노초 버전이 일치할 때만 캐시를 사용한다.

## 장애 복구 순서

`sync_replace::reconcile`은 일반 업로드 최종화·부분 파일 크기 보정·만료 정리·삭제보다 먼저 실행해야 한다. 업로드 원본이 `.part` 위치에 남아 있는 순간이 있기 때문이다. 일반 업로드 복구가 이 파일을 새 업로드의 길이로 줄이거나 완료 세션의 임시 파일이라고 삭제해서는 안 된다.

| 중단 시점 | 디스크에서 확인하는 상태 | 복구 동작 |
| --- | --- | --- |
| intent commit 뒤, EXCHANGE 전 | `.part`가 기록된 incoming inode, 보관 파일 없음 | 해당 finalizer만 해제하고 incoming 파일은 유지 |
| EXCHANGE 뒤, displaced identity 기록 전 | `.part`가 incoming과 다른 inode, 원래 경로의 게시 inode 확인 | 실제 displaced identity 기록 후 보존 완료 |
| displaced identity 기록 뒤, NOREPLACE 이동 전 | `.part`가 기록한 displaced inode | 보관소로 이동·동기화·등록 |
| NOREPLACE 이동 뒤, 버전 DB 등록 전 | 보관소에 기록한 inode, `.part` 없음 | 기존 보관 파일을 다시 복사하지 않고 등록 |
| 보존 완료 뒤, 업로드 완료 기록 전 | `preserved`와 고정 게시 identity | 기존 업로드 publication 검증을 거쳐 완료·receipt 기록 |
| 부모 디렉터리 변경·보관 ID 충돌·inode 누락 | 안전한 동일성을 확인할 수 없음 | `blocked`로 유지, 일반 업로드 정리 금지 |

`protects_in`이 참인 `prepared`, `exchanged`, `blocked` 업로드는 generic finalizer에서 제외한다. `pending_in`은 `preserved`까지 포함하며, 이 네 상태 모두 live-part 길이 보정, chunk 쓰기, 임대 해제, 만료·취소 및 part 삭제에서 제외한다. `preserved`에는 기존 원본 `.part`가 남지 않으므로 일반 publication 검증만 수행하여 완료할 수 있다. startup은 replacement 복구를 legacy part marker 가져오기와 process lease 초기화보다 먼저 실행한다. 미완료 보존 작업의 예약 용량은 만료·orphan 정리에서도 유지한다. 복구는 batch당 최대 256건이며 현재 경로 잠금을 다른 프로세스가 보유하면 건너뛴다. 잠금을 얻은 뒤 intent를 다시 읽어 이미 완료된 작업을 되돌리지 않는다.

복구에서 임대가 오래된 finalizer를 정리할 때도 generation·token·fence가 일치해야 한다. 더 새 finalizer를 해제하지 않는다. 복구 실패 시 중간 단계에서 이미 기록한 actual displaced identity를 잃지 않고 `blocked`로 전환한다. 잠금이 잡힌 상태에서는 만료 시각만 보고 두 번째 협조적 writer를 실행하지 않는다.

Namespace 이동은 `prepared`, `exchanged`, `preserved`, `blocked` replacement가 있으면 이를 먼저 복구해야 한다. 디렉터리의 실제 identity가 달라진 상태에서 과거 journal을 새 저장소에 적용하지 않는다. 업로드 생성·최종화와 정리의 트랜잭션은 현재 namespace root를 `write=true`로 재확인한다. 이동 장벽이 설치된 namespace는 새로운 writer를 거절하고 일반 복구/정리는 건너뛴다. Schema 81의 replacement INSERT/UPDATE 장벽 트리거는 과거 root를 먼저 조회한 writer의 늦은 intent 생성을 거절한다.

## 게시 결과와 재시도 응답

업로드가 완료되었다는 사실만 보고 현재 같은 경로의 최신 파일을 재시도 응답에 넣으면 다른 파일·다른 revision을 최초 게시 결과로 오인할 수 있다. 교체 intent는 고정 `intent_id`와 게시 당시 inode·나노초 metadata·SHA-256을 내구 저장한다. 첫 업로드도 `sync_upload_receipts`에 같은 종류의 고정 응답을 저장한다.

`store_upload_receipt_in`은 완료 세션·committed publication의 owner, namespace, device, inode, size, digest가 전달된 게시 파일 metadata와 일치해야 허용한다. 일반 응답의 object metadata/ETag도 일치해야 한다. 이미 저장한 body나 identity를 나중에 다른 값으로 갱신하지 않는다. `upload_receipt`는 저장한 JSON을 그대로 반환하며 현재 파일을 다시 열어 응답을 바꾸지 않는다.

Receipt가 없는 장애 복구에서는 현재 목적지 FD의 identity·digest가 publication에 저장한 incoming과 정확히 맞을 때만 projection/object와 묶어 새 receipt를 기록한다. 맞지 않으면 conflict다. 삭제된 원래 경로의 다른 파일을 대신 성공으로 반환하지 않는다. 정상 최초 완료에서는 업로드 완료·게시 상태·replacement terminal 상태·정확한 response를 같은 DB 트랜잭션에 저장한다. Projection은 그 앞 단계지만, 경로 잠금과 열린 게시 FD를 유지하고 projection의 device/inode·크기·나노초 metadata가 게시 버전과 같은지 완료 트랜잭션에서 다시 확인한다. 장애 복구 시 projection이 이미 정확하게 존재하면 복구 완료와 receipt도 한 트랜잭션으로 저장한다. Projection이 아직 없으면 원래 publication identity/digest 확인을 통과하는 재완료 요청만 이를 관찰하고 receipt를 생성한다.

감사 이벤트와 카탈로그·본문 색인·백신·용량 관측 알림은 파일 게시 뒤, 정확한 파일 관측과 receipt 기록 **이전**에 생성한다. `sync-upload:<upload-id>`라는 고정 operation ID를 사용하여 같은 업로드의 복구가 알림을 다시 적용하지 않게 한다. 완료 응답 뒤에 다시 파일 내용을 무효화하면, 실제 inode·바이트·나노초 metadata가 같아도 뒤늦게 실행한 카탈로그 작업자가 새 revision을 만들어 정상적인 rename을 원격 충돌로 오인할 수 있다. 알림을 먼저 기록한 뒤 해당 세대의 파일 관측을 확정하며, 완료 뒤에는 열린 FD의 digest 캐시만 갱신한다.

## 구현 API

```rust
lock(&Config, namespace: &str, relative: &str) -> Result<PathGuard>
lock_many(&Config, namespace: &str, relatives: &[&str]) -> Result<Vec<PathGuard>>
prepare(&Config, &PathGuard, root: &Path, upload_id: &str,
        &UploadTargetSpec, Finalizer<'_>) -> Result<Replacement>
publish(&Config, &PathGuard, &Replacement) -> Result<PublishOutcome>
commit_in(&Connection, upload_id: &str, receipt: Option<&Value>) -> Result<()>
publication(&Config, owner: &str, upload_id: &str) -> Result<Option<Value>>
receipt(&Config, owner: &str, upload_id: &str) -> Result<Option<Value>>
reconcile(&Config) -> Result<RecoveryReport>
protects_in(&Connection, upload_id: &str) -> Result<bool>
pending_in(&Connection, upload_id: &str) -> Result<bool>
store_upload_receipt_in(&Connection, owner: &str, namespace: &str,
        upload_id: &str, published: &Metadata, digest: &str, body: &Value) -> Result<()>
upload_receipt(&Config, owner: &str, upload_id: &str) -> Result<Option<Value>>
```

호출자는 `publish` 도중 I/O 오류가 났을 때 finalizer를 무조건 해제하지 않는다. Intent를 남기고 복구에 넘겨야 한다.

## 회귀시험과 남은 검증

추가한 보존 모듈 시험 17개는 별도 프로세스 flock, stripe 충돌, private lock의 symlink 거절, 각 crash 경계, NOREPLACE 충돌 후 재복구, 오래된 finalizer의 권한 상실, 교환 전후 다른 writer, 기존 FD의 후속 append, 신규 파일의 고정 receipt, 세션 정리 후 receipt·보관 참조 유지, 실제 generic startup/expiry/cancel이 blocked 원본과 용량 예약을 보존하는지를 다룬다.

`uploads::sync_impl::tests` 10개는 실제 v2 동기화 token 발급 함수와 `sync_tokens::authenticate`를 통해 만든 principal로 create→part→complete를 호출한다. 최초 업로드와 기존 파일 교체 각각의 L1 완료 응답을 유실시키고, 같은 크기의 L2를 게시한 뒤 L1을 재완료해 정확한 L1 response가 돌아오는지 검사한다. 게시 직후 중단·startup 복구·누락 receipt 생성, 같은 inode의 다른 bytes와 다른 inode의 같은 bytes 거절, 활성 chunk FD와 권한 적용 순서, 현재 principal/namespace 재검사도 포함한다. 별도 시험은 최초 게시 전에 source·target 부모를 모두 옮기고 그 자리에 외부 디렉터리로 향하는 symlink를 놓아 외부 파일이 변경되지 않는지 확인한다. Descriptor digest seed의 다른 경로 occupant 오염 방지 회귀 1개가 `content_identity::tests`에 추가되어 있다.

추가된 두 회귀는 ACK 이후의 background 작업과 복구 순서를 확인한다. `fixed_ack_keeps_its_revision_after_catalog_av_and_fulltext_work`는 최초 업로드와 교체 각각의 완료 뒤 실제 catalog·projection·본문 색인·백신 작업자를 실행하고, 기록한 object 전체와 revision·ETag가 유지되며 같은 버전의 clean artifact와 본문 색인이 만들어지는지 확인한다. 백신 작업자는 loopback INSTREAM 가짜 검사기와 통신하므로 실제 악성코드 탐지 성능 시험으로 세지 않는다. `crash_after_observation_keeps_the_ack_revision_when_workers_resume`는 정확한 파일 관측 뒤 receipt 저장 전에 중단하고 startup 복구와 작업자를 실행하여 응답 버전이 달라지지 않는지 검사한다. 두 시험 모두 고정 operation ID의 감사 알림이 한 번만 기록되는지도 확인한다.

2026-10-17 `r210-integration` / schema83 후보의 최종 전체 Rust 실행 결과는 **880개 통과, 0개 실패, 2개 ignored**이며, 등록된 시험은 총 882개다. 실행 시간은 146.94초다. 이 실행에 포함된 `sync_replace::tests` **17/17**, `uploads::sync_impl::tests` **10/10**, 기존 `uploads::crash_recovery_tests` **14/14**, `content_identity::tests` **3/3**의 44개가 모두 통과했다. 실행 로그는 `shnas-r210-full-core-final-tests.log`다. 시험은 `/proc`와 loopback을 제공하는 로컬 일회용 환경에서 단일 시험 스레드로 실행했다. ignored 두 항목은 실제 FFmpeg/ffprobe와 Linux Landlock ABI 6을 각각 요구하는 별도 환경 게이트이며, 여기의 880개 합격 수에는 포함하지 않았다.

같은 소스 후보의 실제 HTTP 서버와 공식 동기화 CLI를 사용하는 [`scripts/r210_sync_http.py`](../scripts/r210_sync_http.py)도 별도로 실행하여 **22/22** 항목이 통과했다. 공식 CLI를 실제로 24회 실행했고 전체 fixture 시간은 25.527초다. home·shared·team 각각에서 업로드 ACK 뒤 catalog 작업자를 처리해도 revision·ETag가 유지되며, 중첩 rename이 file ID를 유지하는지 확인했다. 프록시가 실제 L1 완료 응답을 끊은 사이 같은 크기의 L2를 게시한 뒤, L1 재완료가 고정 L1 receipt를 돌려주고 공식 CLI가 원격 L2를 받으면서 로컬 L1을 충돌 사본으로 보존하는 흐름도 통과했다. 이 결과는 private 임시 루트·새 DB·loopback을 사용하는 일회용 서버 fixture의 증거다.

HTTP 실행 결과는 [r210-sync-http-20261017.json](evidence/r210-sync-http-20261017.json)에 보관했다. 이 파일은 실행 직후 생성한 `r210-sync-http-result.json`과 같은 결과이며, 실행 로그 이름은 `r210-sync-http.log`다. 실행한 서버의 SHA-256은 `7aee75fe19cca763266be15cf03ad1834403cb1685f630f77216a295a3fb115b`, 공식 CLI의 SHA-256은 `3202557d1c077271bdfd1843cb7c04d4ffbd563fe98d762604752308629dc1a0`이다. 이후 바이너리 변경은 이 결과와 구분하여 다시 검증해야 한다.

실제 SMB 클라이언트, 서로 다른 Linux 파일시스템, 저장장치 연결 중단·I/O 오류·전원 차단에서의 디렉터리 fsync와 DB 복구는 릴리스 전 통합 시험 항목이다. 합격 결과는 실제로 실행한 로그와 환경에 기록하며, 단위 fixture만으로 모든 외부 writer의 안전성이나 다른 제품과 비교한 성능을 선언하지 않는다.
