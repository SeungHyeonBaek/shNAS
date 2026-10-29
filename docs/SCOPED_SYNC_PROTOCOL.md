# 홈·공유·팀 동기화 v2 프로토콜과 클라이언트 상태

개선계획 SYNC01의 서버 feed와 공식 Rust 클라이언트 사이 계약이다. 토큰의 단일 namespace 권한과 등록 승인은 [SCOPED_SYNC_CREDENTIALS.md](SCOPED_SYNC_CREDENTIALS.md)에 별도로 정의한다. 구현의 기준 파일은 `rust/src/sync_feed.rs`, `rust/src/sync_catalog.rs`, `rust/src/sync_client.rs`와 그 파일에 포함한 `sync_client_v2.rs`, `sync_client_binding.rs`, `sync_client_legacy.rs`, `sync_client_history.rs`, `sync_client_deletion.rs`다. 공식 CLI는 같은 클라이언트 소스를 포함한다.

## 버전 협상과 namespace

홈 `home`, 공유 `shared`, `team:<id>` 클라이언트는 모두 먼저 `GET /api/v2/sync/capabilities`를 호출한다. feed v2, 요청한 namespace 종류, 문자열 정수, namespace를 포함한 파일 ID, 고정 checkpoint를 사용하는 bootstrap과 인증된 계정 binding을 모두 지원해야 진행한다. 지원하지 않는 서버에는 업데이트 필요 오류를 반환한다. 전체 파일 목록 API, 구형 v1 엔진, WebDAV로 자동 전환하지 않는다.

자격의 버전과 feed 버전은 다른 계약이다. 기존 st1 자격은 계속 home 하나에 제한되며, 새 클라이언트에서 홈 v2 feed와 전송을 인증할 수 있다. st2 역시 발급 시 승인한 namespace 한 곳만 접근한다. 서버의 v1 API는 구형 클라이언트 호환 범위지만 새 클라이언트는 모든 namespace에서 v2 엔진을 사용한다. 기존 홈의 manifest와 숫자 cursor를 v2의 완료 기준으로 변환하지 않는다.

capabilities의 `principal_id`는 서버 키와 사용자 ID에 목적을 구분한 HMAC을 적용한 64자리 소문자 hex다. 같은 계정의 토큰 회전·epoch 변경으로 이 식별값은 바뀌지 않지만, 각 호출의 현재 사용자와 자격은 다시 확인한다. `home_namespace_tag`는 실제 `home:<user>` namespace의 SHA-256 앞 16바이트를 hex로 표현한다. 클라이언트는 계정·서버·scope·원격 prefix·namespace tag를 private `principal-v2.json`에 fsync한다. 이후 계정이나 namespace가 달라지면 파일 복구나 feed 요청 전에 중단하며, cursor 만료를 이유로 다른 계정을 자동 채택하지 않는다. home의 모든 원격 ID와 저장된 전송 상태도 이 tag를 확인한다.

| 필드 | v2 형식과 검사 |
|---|---|
| `scope` | 요청한 `home`, `shared`, `team:<id>`와 정확히 일치 |
| `file_id` | `sf2.<namespace 해시 32자리>.<base64url 원본 ID>` |
| `seq`, `revision`, `size` | 10진 정수 문자열. 숫자 JSON, 소수, 지수, 공백, 선행 0, 오버플로 거절 |
| `mtime_ns`, `ctime_ns` | 부호를 포함할 수 있는 64비트 10진 정수 문자열 |
| `cursor` | `sc2` 형식의 opaque 서버 토큰. 클라이언트가 내부 값으로 권한을 판단하지 않음 |
| `etag` | 범위와 다운로드를 같은 관측 객체에 묶는 강한 ETag |

서버가 서명한 cursor는 사용자·현재 epoch·namespace·경로 prefix·namespace 세대에 결합된다. cursor 소지만으로 접근을 허용하지 않으며 각 호출에서 현재 계정, 토큰, 팀 권한을 다시 확인한다.

## 기존 홈 상태의 이전

새 홈 엔진은 빈 v2 기준에서 bootstrap한다. v1 manifest의 크기·mtime·raw ID를 동기화 완료 증거나 삭제 근거로 승격하지 않는다. 처음 양쪽에 같은 크기의 서로 다른 내용이 있어도 이를 이미 같은 파일로 기록하지 않으며, 필요하면 로컬 내용을 conflict 및 private history에 보존한다. 기존 manifest, 숫자 cursor, size/mtime 기반 업로드 journal은 그대로 남긴다. 이전 업로드 journal은 내용 digest와 정확한 게시 전제조건이 없으므로 v2 resume 상태로 변환하지 않는다.

레거시 다운로드 임시 파일 `.<name>.shnas-download-<raw-id>-<revision>.part`는 일반 파일로 업로드하지 않도록 이전한다. v1 manifest의 부모 경로·원래 이름·raw ID가 정확히 일치하고 revision이 양수의 정규 십진수인 항목만, 현재 fingerprint와 삭제 intent 절차로 private history에 보존한다. manifest가 R1이고 임시 파일이 R2여도 내용은 완료 바이트로 신뢰하지 않는다. 일반 `.part` 파일은 이 대상이 아니다. 출처를 확인할 수 없는 특수 패턴 파일이 있으면 후보 전체의 처리를 시작하기 전에 오류를 반환하고 바이트를 보존한다. 해당 파일을 따로 보관하거나 올바른 v1 manifest를 복구한 후 다시 진행할 수 있다.

이전 성공은 server·scope·원격 prefix·pair ID에 묶인 `legacy-migration-v2.json`으로 fsync한다. 이후 pass에서는 전체 이전 탐색을 반복하지 않는다. `--dry-run`은 읽기 전용 preflight로 알려진 임시 파일을 `UPLOAD` 대신 `RETAIN`으로 표시하며 파일 이동과 완료 marker 저장을 하지 않는다.

폴더 identity는 version 2로 올리되 기존 pair UUID·기기 ID·keyring account는 유지한다. 구형 CLI의 정확한 version 검사에서 이전한 폴더를 거절하도록 한 것이다. 이미 실행 중인 구형 프로세스까지 이 marker가 멈추지는 못하므로 같은 폴더의 구형 클라이언트를 중지한 뒤 새 바이너리로 전환해야 한다. 새로운 계정 binding이 없는 기존 v2 checkpoint·전송·보존·이전 marker를 발견하면 그 상태를 새 계정에 자동 연결하지 않는다.

## bootstrap과 변경 피드

클라이언트는 `/api/v2/sync/changes?v=2&scope=...&path=...&cursor=...&limit=200`를 사용하며 서버가 더 작은 상한을 알리면 그 값으로 낮춘다. 길이가 4096바이트인 이전·신규 경로가 모두 JSON에서 escape되는 경우에도 정상 한 페이지가 4 MiB 안에 들어가도록 정한 상한이다. 초기 cursor가 없으면 서버가 checkpoint와 유효기간이 있는 bootstrap lease를 만든다. 모든 bootstrap 페이지는 같은 checkpoint를 유지해야 한다. 클라이언트는 응답 scope, 증가하는 sequence, checkpoint 상한, pagination 플래그, 파일 ID 및 경로를 검증한다.

각 페이지의 cursor와 누적 remote map은 임시 `feed-pending-v2.json`에 함께 저장하고 파일과 부모 디렉터리를 fsync한다. 한 pass는 최대 256페이지, 페이지 JSON은 최대 4 MiB, 객체 수는 최대 200,000개로 제한한다. 진행 중 관측 작업이 남았거나 pass의 페이지 예산을 다 쓰면 저장한 지점에서 다음 시도에 계속한다. 관측 미완료 상태에서 누락을 파일 삭제로 해석하지 않는다.

만료나 서버의 `sync-resync-required` 응답을 받으면 임시 bootstrap을 비우고 새 lease로 다시 시작한다. 마지막으로 완료한 checkpoint는 그대로 남는다. 모든 페이지가 끝나기 전에는 임시 remote map을 근거로 로컬 파일을 삭제하거나 교체하지 않는다.

## cursor와 완료 기준을 한 번에 저장

`checkpoint-v2.json`은 다음 두 종류의 상태를 한 파일에 저장한다.

1. 특정 cursor까지 읽은 원격 스냅샷과 그 cursor/sequence.
2. 경로별로 실제 적용이 끝난 로컬 fingerprint와 원격 파일 ID/revision/ETag.

파일 전송 중 새 원격 변경이 생겨도 pass가 끝날 때 최신 cursor를 추가로 소비하지 않는다. 업로드·이름 변경의 완료 응답은 해당 경로의 완료 기준에만 반영한다. 원격 스냅샷은 처음 읽은 cursor에 해당하는 상태를 유지한다. 다음 pass에서 자신의 변경과 다른 클라이언트의 후속 변경을 함께 읽고 비교한다.

같은 이유로 pass 마지막에 로컬 디렉터리를 다시 스캔해 그 결과를 모두 완료 상태로 기록하지 않는다. 업로드 중 사용자가 로컬 파일을 수정하면 업로드에 사용한 fingerprint를 남긴다. 후속 변경은 다음 pass에 남는다.

최종 checkpoint는 임시 파일 작성, flush/fsync, atomic rename, 부모 디렉터리 fsync 순서로 저장한다. 임시 피드는 기반 checkpoint generation에 결합되므로 완료된 새 checkpoint에 이전 pass의 임시 페이지가 섞이지 않는다. 전송 중 실패한 pass는 마지막 완료 checkpoint를 교체하지 않는다.

동일한 로컬 폴더는 실행 중인 클라이언트 하나만 소유한다. Unix `flock` 또는 Windows 파일 공유 모드 제한으로 인증·폴더 identity 저장·재시도 기록·주기 대기까지 잠금을 유지한다. 종료하면 OS가 잠금을 해제하며 잠금 파일 자체를 지워 서로 다른 inode를 잠그는 경쟁을 만들지 않는다. 다른 프로세스의 pause/resume/status 제어는 계속 사용할 수 있다.

## 로컬 변경 및 이름 변경

v2 엔진은 파일 크기와 mtime 외에 SHA-256을 완료 기준에 포함한다. Unix에서는 device, inode, ctime을 함께 기록한다. 관측한 메타데이터가 모두 같으면 이전 digest를 재사용하며, 변경된 파일은 열린 파일 descriptor를 기준으로 해시를 계산한다. 해시 계산 전후 descriptor와 경로의 메타데이터가 달라지면 그 fingerprint를 완료 기준으로 사용하지 않는다. Unix ctime을 사용할 수 없는 플랫폼은 내용을 다시 해시한다.

같은 크기로 수정하고 mtime을 복원한 파일도 내용 변경으로 판단한다. mtime만 달라지고 내용이 같은 경우에는 내용 변경을 이유로 다시 업로드하지 않는다. 이 엔진은 현재 주기적으로 디렉터리를 순회한다. OS 파일 watcher와 이벤트 오버플로 복구는 아직 구현한 것으로 간주하지 않는다.

원격 이름 변경은 같은 파일 ID의 경로 이동을 근거로 로컬에 반영한다. 로컬 이름 변경은 사라진 기존 경로와 새 경로의 유일한 내용 digest 일치를 확인한다. 후보가 여러 개이거나 원격 revision이 달라진 경우에는 추측으로 rename하지 않는다. 이름 변경은 `--delete`와 별도로 처리한다.

삭제 전파는 `--delete`가 있어야 하며, 이전에 양쪽이 존재하던 경로와 현재 수정 여부를 확인한다. 원격에서 삭제했더라도 로컬에 새 수정이 있으면 그 수정을 무조건 지우지 않는다. 로컬 삭제와 원격 수정이 경쟁하면 원격 수정 또는 충돌본을 보존하는 방향으로 처리한다.

원격 삭제를 로컬에 적용할 때는 `Prepared → Staged → Retained → StagedRemoved` intent를 내구 저장한다. 사용자 경로의 실제 항목을 private staging으로 덮어쓰기 없는 원자 rename한 뒤 fingerprint와 inode를 확인한다. 이전 inode를 아래의 보존 기록에 연결하고 그 증거를 fsync한 후에만 staging 이름을 제거한다. 검사와 이동 사이에 파일이 바뀌었으면 실제로 이동한 파일을 보존하고 원래 경로 또는 새 conflict 경로로 복구한다. 다른 프로그램이 새로 만든 목적지를 덮어쓰지 않는다.

중단 복구는 새 피드나 사용자 파일 변경 전에 실행한다. 배치의 모든 삭제 intent가 현재 server·scope·로컬 root와 일치하는지 먼저 확인한다. 원본과 staging이 모두 사라진 경우에는 실제 보존 journal과 inode 증거 없이 intent를 지우지 않는다. 예상 밖 directory나 symlink가 이동되었으면 내용을 읽거나 target을 따라가지 않고 해당 항목 자체를 되돌린다. Linux는 `renameat2(RENAME_NOREPLACE)`, macOS는 `renamex_np(RENAME_EXCL)`, Windows는 replace/copy 플래그 없는 `MoveFileExW`를 사용한다. 지원하지 않는 파일시스템에서는 덮어쓰기 가능한 rename으로 자동 전환하지 않는다.

## 재개 업로드

일반 resumable 세션 생성·chunk API의 v1 DTO를 사용하되 실제 `scope`를 전달한다. 게시 완료는 `/api/v2/sync/upload/complete`의 v2 DTO로 요청하며 `expected_file_id`와 10진 문자열 `expected_revision`을 보낸다. 신규 파일은 null ID와 revision `"0"`으로 create-only 게시를 요청한다. 서버는 업로드 세션 자체의 namespace와 현재 쓰기 권한을 확인한다.

`upload-v2.json`에는 서버·namespace·경로·원본 fingerprint·게시 전제조건·idempotency key·업로드 ID를 저장한다. 원문 인증 토큰은 저장하지 않는다. deterministic idempotency key는 세션 생성 POST 전에 fsync하므로 생성 응답을 잃어도 같은 세션을 다시 확인할 수 있다.

서버가 만료·철회 상태를 반환하거나 상태 조회에서 기존 세션이 사라진 것을 확인한 경우에는 새 attempt nonce와 그 key를 먼저 내구 저장한다. 서버가 같은 key에 만료 세션을 계속 반환해도 새 시도를 시작할 수 있다. 상태 문자열이 아직 `uploading`이어도 `expires`가 지났으면 만료로 처리한다. 일반 네트워크 오류나 생성 응답 유실만으로 key를 바꾸지는 않는다.

chunk는 처음 열어 확인한 파일 descriptor에서 읽는다. 각 chunk와 게시 직전에 원본의 device/inode/ctime/mtime/크기를 재검사한다. 서버 offset은 요청한 바이트 수와 정확히 맞아야 하며 범위를 넘긴 ACK를 허용하지 않는다. 전송 도중 바뀐 파일을 이미 전송한 내용으로 간주하지 않는다.

완료 응답은 게시 당시의 파일 객체와 연결되어야 한다. 같은 세션 완료 POST를 재시도했을 때 현재 경로의 더 최신 파일을 임의로 완료 객체로 반환해서는 안 된다. 서버 구현은 게시 artifact와 고정 receipt로 이 계약을 검증해야 하며, 클라이언트는 완료 scope·경로·ID 형식·revision·크기를 검사한다.

## 재개 다운로드와 충돌 보존

다운로드는 namespace, qualified ID, revision, If-Match로 같은 원격 관측 객체에 묶는다. 재개 시 Range와 If-Range를 함께 보내고 정확한 Content-Range, ETag, 응답 길이를 검사한다. 서버가 Range를 무시하면 받은 바이트를 기존 partial에 이어 붙이지 않는다.

GET 완료 후 같은 revision과 ETag의 HEAD를 다시 확인한다. 서버는 이 요청에서 관측 객체의 device/inode/size/mtime/ctime와 현재 파일을 재검사하므로, GET 도중 같은 inode에 in-place 쓰기가 발생한 경우에도 ready journal과 로컬 게시를 진행하지 않는다. 완전히 수신한 partial을 재개하는 경우에도 이 검사를 수행한다. HEAD 오류에는 JSON 본문이 없을 수 있으므로 해당 다운로드의 404/409/412는 피드를 다시 읽어 조정해야 할 리비전 경쟁으로 분류한다.

partial과 journal은 사용자 파일 목록에서 제외되는 `.shnas-sync-state` 안에 저장한다. 다운로드 중 4 MiB마다 실제 파일을 fsync한 후 committed byte offset과 prefix SHA-256을 journal에 fsync한다. 재개 시 committed offset 뒤의 미확정 꼬리를 자르고 저장한 prefix digest를 확인한다. partial은 최종 파일로 게시하기 전에는 동기화 대상으로 올라가지 않는다.

로컬 파일이 없는 경로는 create-only로 게시한다. 파일이 뒤늦게 생기면 이를 무조건 덮어쓰지 않는다. Linux에서 기존 파일 교체는 atomic exchange를 사용하고, 실제로 밀려난 inode를 확인한다. 로컬 수정이나 최초 양쪽 파일의 충돌은 별도 conflict 경로로 보존한다. conflict는 가능한 한 기존 inode에 대한 hard link이므로 기존 열린 descriptor에 계속 쓰는 프로그램의 내용도 보존 경로에서 접근할 수 있다.

새 파일 게시 직후에도 최종 경로의 digest가 다운로드한 내용과 같은지 확인한 후에만 적용한 fingerprint를 반환한다. 게시와 검사 사이에 생긴 편집을 원격 revision과 동기화된 내용으로 기록하지 않는다.

교체된 이전 inode는 검사 당시 내용 변경이 없더라도 `.shnas-sync-state/retained-local`에 항상 보존한다. 이미 열린 FD의 늦은 쓰기가 이름 없는 파일로 사라지는 일을 막기 위한 것이다. JSON journal을 먼저 fsync하고 실제 inode의 hard link와 동일성을 확인한 다음 보존 완료를 기록한다. 원본의 파일 권한을 바꾸지 않으며 private 디렉터리 0700과 journal 0600을 사용한다. `shnas-sync --local ./folder --status`의 `retained_local`에서 원래 경로, 보존 위치, 관측 크기와 시각, 복구 상태를 확인할 수 있다. 보존 inode는 계속 쓰일 수 있는 파일이며 불변 snapshot이 아니다. 최대 4096개의 기록을 허용하고 자동 삭제하지 않는다. 미완료 기록도 이 상한에 포함하므로 한도에 이르면 기존 내용을 검토할 때까지 새 보존을 중단한다.

교체 준비 journal을 먼저 fsync하고, 중단 복구는 정상 수신이 끝난 ready 파일과 밀려난 로컬 inode 모두를 새 피드 전에 처리한다. Linux journal에는 수신한 원래 partial의 device/inode도 기록한다. 바이트가 우연히 같더라도 exchange로 밀려난 다른 inode를 수신 파일로 오인해 삭제하지 않기 위한 것이다.

atomic exchange를 사용할 수 없으면 이전 파일을 삭제 intent의 no-replace staging과 history에 먼저 보존하고, 새 파일은 create-only hard link로 게시한다. 검증 후 overwrite rename을 사용하지 않는다. 두 단계 사이에 새 목적지가 생기면 목적지와 ready 파일을 모두 남긴다. 중간에 프로세스가 종료되어 경로가 잠시 없어진 경우에는 ready 게시를 먼저 복구하므로 이를 사용자의 삭제로 해석하지 않는다. staging도 없고 확인 가능한 최종 파일도 없으면 원본 상태를 추측해 진행하지 않으며 journal을 유지한다. 이 fallback의 제어 흐름은 Linux에서 강제로 선택해 검증했지만 Windows/macOS의 실제 파일시스템 검증은 별도 gate다.

완료된 피드에서 더 이상 사용할 수 없는 `ready: false` 다운로드 임시 파일은 소유자·권한·단일 링크·journal의 서버와 namespace를 확인하고 정리한다. 현재 revision을 받는 partial과 `ready: true` 기록은 이 정리 대상에서 제외한다. `ready: true`는 중단된 교체의 실제 이전 inode를 가리킬 수 있으므로 복구 흐름이 담당한다.

## 검증과 남은 gate

```bash
cargo test --manifest-path rust/Cargo.toml sync_client::scoped_v2::tests -- --test-threads=1
cargo test --manifest-path rust/Cargo.toml sync_client:: -- --test-threads=1
cargo test --locked --manifest-path clients/sync-cli/Cargo.toml -- --test-threads=1
cargo build --locked --manifest-path clients/sync-cli/Cargo.toml
python3 scripts/r210_sync_http.py --binary rust/target/debug/shnas --cli clients/sync-cli/target/debug/shnas-sync --web web --output artifacts/r210-sync-http.json
```

v2 회귀 26개는 정수 정밀도·scope 변경·bootstrap 만료·임시 generation·mtime 복원 수정·symlink 경로·지원하지 않는 서버의 fallback 금지·Range 재개·후속 원격 리비전 미소비·종료 HEAD 실패·전송 중 로컬 수정·exchange 중단 복구·게시 직후 편집·이전 FD의 늦은 쓰기·만료 업로드와 생성 ACK 유실·페이지 크기 상한·임시 파일 정리·홈 이전·다른 계정과 namespace 거절·no-exchange 게시 중단을 다룬다. HTTP 계약 회귀는 실제 로컬 TCP 서버에 요청을 보내며 요청 경로, Bearer 인증, scope, 조건부 헤더와 JSON DTO를 검사한다.

Linux에서 공식 CLI crate를 잠금 파일을 유지한 별도 Cargo target으로 컴파일했고 전체 **71/71**을 통과했다. 구성은 v2 엔진 26개, 보존 history 5개, 삭제 intent·복구 8개, 계정 binding 3개, 레거시 이전 10개, 폴더 잠금 2개, downgrade 방지·자격 연결 유지 1개, 기존 공통 회귀 14개와 CLI 등록 2개다. 삭제 intent 시험은 네 가지 durable phase의 중단, 원본 교체, 목적지 경합, 잘못된 namespace·server, symlink 치환을 포함한다. 이 빌드는 배포 CLI의 keyring·webbrowser 의존성과 실제 포함 소스를 함께 검사한다. 앞선 schema82 서버 통합 바이너리에서는 당시의 공통 클라이언트 28/28과 AUTH01 버전·휴지통 권한 2/2를 통과했으며, 최신 CLI 71개를 서버 전체 시험 결과로 합산하지 않는다.

2026-10-17에는 `r210-integration`/schema83의 실제 서버 프로세스와 공식 CLI 실행 파일을 함께 실행해 **22/22 HTTP 통합 항목**을 통과했다. 공식 CLI를 24회 실행했고, home·shared·team 각각의 생산용 catalog worker, feed, 업로드·다운로드·rename·delete 경로를 사용했다. 결과와 전체 항목은 [r210-sync-http-20261017.json](evidence/r210-sync-http-20261017.json)에 기록했다.

| 실행 파일 | SHA-256 |
|---|---|
| shNAS 서버 | `7aee75fe19cca763266be15cf03ad1834403cb1685f630f77216a295a3fb115b` |
| 공식 `shnas-sync` CLI | `3202557d1c077271bdfd1843cb7c04d4ffbd563fe98d762604752308629dc1a0` |

실제 capabilities HTTP handler가 `sync_tokens::capabilities(config,user)`의 계정 binding을 반환하며, 업로드 완료의 고정 receipt는 실제 `complete_sync_scoped`에 연결되어 있다. 통합 시험은 다음 동작을 확인했다.

- st1·st2·브라우저 세션의 같은 계정 binding, 다른 계정 거절, 단일 namespace와 endpoint 제한, 정규형 문자열 정수와 cursor 서명 검증.
- 세 namespace의 실제 CLI 다운로드·업로드, 게시 뒤 worker 관측에서 ACK revision·ETag 불변, 중첩 목적지의 안전한 부모 생성과 stable ID rename, 같은 크기의 외부 수정 수신, 로컬 삭제의 원격 반영.
- 페이지를 읽는 도중 생긴 파일을 다음 delta에 남기는 고정 bootstrap, 만료 lease의 resync 응답, epoch가 바뀐 namespace에서 CLI의 내구 checkpoint 교체. 만료와 epoch 변경은 격리 DB에서 해당 시험 행에만 적용했다.
- 구형 v1 feed의 숫자·raw ID 형식과 complete·download·rename·delete 호환, 동일 계정 토큰 회전, 팀 grant 강등·철회와 토큰 철회의 즉시 반영.
- **L1 완료 ACK 유실 → 같은 크기 L2 원격 교체 → L1 완료 재시도**에서 L1의 고정 receipt 반환, 원격 L2 바이트 보존, 후속 CLI 복구 시 L2 수신과 로컬 L1 충돌 파일 보존. 응답마다 새로 만드는 `request_id`만 제외하고 최초 완료 body 전체가 같은지도 검사했다.

fixture는 시작할 때 두 실행 파일의 private 사본을 만들고 해시를 확인한다. 테스트 중 별도 빌드가 진행돼도 서로 다른 바이너리를 한 결과로 섞지 않는다. 정상 경로뿐 아니라 catalog의 pooled TEMP 상태 누수와 업로드 ACK 뒤 불필요한 revision 증가가 실제 production 경로에서 발견돼 수정됐으며, 수정 후 위 전체 시나리오를 다시 통과했다. 실행 시간은 단일 합성 fixture의 관측값이며 다른 NAS 제품과의 성능 비교 수치가 아니다.

Windows/macOS의 파일시스템·자격 저장소 실기 검증, 동기화 도중 상위 디렉터리가 치환되는 경합 검증은 남아 있다. 특히 Unix ctime을 사용할 수 없는 플랫폼에서는 각 업로드 chunk 전후의 변경 확인에 전체 내용을 다시 해시하므로 큰 파일의 총 읽기량이 제곱에 비례해 늘 수 있다. 이 경로의 성능 개선에는 불변 업로드 snapshot 또는 실제 전송 바이트의 내구 digest 같은 추가 설계가 필요하며, mtime·크기만 확인하는 방식으로 검사를 약화하지 않는다.

운영 NAS 데이터에 대한 동기화나 서버 재시작을 이 테스트로 수행하지 않는다. 이 통합 fixture의 자격은 명시적인 환경변수로 전달했으며 실제 OS 자격 저장소·브라우저 등록 세션은 열지 않았다. Oracle의 운영 데이터와 native 스토리지에 대한 동기화, 여러 독립 CLI의 동시 교체 부하, OS별 파일시스템 및 실제 자격 저장소 세션은 별도의 통합 gate다. Linux에서의 keyring 의존성 컴파일 성공을 다른 OS의 자격 저장소 동작 검증으로 표현하지 않는다.
