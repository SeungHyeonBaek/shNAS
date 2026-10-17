# r210 성능·보안·기능 통합 기록

이 릴리스는 [23개 과제의 개선계획](IMPROVEMENT_PLAN_2026-10-17.md)을 따라 만든 서버·웹·공식 동기화 CLI·Android 인증 변경을 통합한다. 기준은 `73ac455b53e271475992346743c1b03e7f2542b4`이며 DB 목표는 schema 83이다. 과제 전체의 상태와 아직 필요한 수용 시험은 [개선 구현 기록](IMPROVEMENT_LEDGER.md)에 남긴다.

## 현재 판정

검증한 소스 **`fb749d93f6ce810ee097488b5516aed5b04dc713`는 GitHub `master`에 반영했다.** 핵심 통합 CI 전체가 성공했고 Rust 시험은 **900개 중 898 통과·0 실패·환경 전용2개 제외**였다. 같은 소스의 새 Oracle ARM 실행물도 빌드와 파일1,200개·192/192 HTTP를 통과했다. 이 소스 통합과 [23개 과제 전체의 완료](IMPROVEMENT_LEDGER.md)는 다른 판정이다. 이전 ARM 후보의 두 번째 백만 파일 시험은 준비 단계의 1시간 제한을 넘겨 실패했고, 최신 변경의 실제 규모 성능 합격은 확인하지 않았다. 운영 서비스에는 적용하지 않았다.

처음 148개 파일의 통합 변경은 `improve/20261017-plan`의 [082fc41ea6ae06bfaacf4684c516bc079a8fd959](https://github.com/SeungHyeonBaek/shNAS/commit/082fc41ea6ae06bfaacf4684c516bc079a8fd959)에 반영했다. 이후 스타일·성능 수정을 포함한 `fb749d93`에서 핵심 CI를 확인하고, `master`를 기준 `73ac455b53e271475992346743c1b03e7f2542b4`에서 같은 소스로 정상 fast-forward했다. 소스 통합 시점의 변경 파일151개, 원격 두 브랜치 일치, 이력 재작성 없음과 운영 checkout의 기준 소스·clean 상태 유지는 [master 소스 통합 근거](evidence/r210-master-source-integration-20261017.json)에 기록했다. 후속 시험·실패·정리 근거는 같은 통합 브랜치의 별도 문서 변경으로 관리한다. 새 `Dockerfile.docrender` 패키지의 빌드·준비 검사·합성 변환은 아래에 명시한 이전 후보로 검증했다.

후속 스타일 계약 보완 3개 파일은 [a8b078db6e759ececc0b9447a93417c37555302e](https://github.com/SeungHyeonBaek/shNAS/commit/a8b078db6e759ececc0b9447a93417c37555302e)로 같은 브랜치에 반영했다. Rust 소스는 바뀌지 않았다. 정확한 22개 CSS의 4개 계약, 계약 회귀17개, 페이지 처리6개, 자산67개를 Oracle 후보에서 확인한 [스타일 통합 근거](evidence/r210-style-integration-20261017.json)를 별도로 보존한다.

추가 성능 수정 4개 Rust 파일은 [fb749d93f6ce810ee097488b5516aed5b04dc713](https://github.com/SeungHyeonBaek/shNAS/commit/fb749d93f6ce810ee097488b5516aed5b04dc713)로 같은 브랜치에 반영했다. [소스 전달 근거](evidence/r210-catalog-batch-git-integration-20261017.json)의 네 파일 해시가 로컬에서 검증한 입력과 일치한다. 종료된 Oracle 백만 파일 시험은 이전 후보 `1324c9dd…`를 유지했으며 이 네 파일 변경을 포함하지 않았다. 해당 실패를 최신 변경의 재측정 결과로 바꾸어 적지 않는다.

GitHub 소스 반영, 격리된 후보 실행, 운영 서비스 적용은 각각 실제로 수행한 상태만 기록한다. 아래 시험 결과는 명시된 후보와 소스에 해당한다. 후속 변경의 선택 시험이나 전체 컴파일을 최종 전체 시험 실행으로 표시하지 않는다.

## 사용자가 달라지는 동작

### 인증과 파일 공개

인증수단을 바꾸는 요청은 현재 세션만으로 승인하지 않는다. 재인증 증명은 사용자·세션·목적·대상·인증수단 세대·만료에 결합하고 한 번 소비한다. TOTP 등록 pending도 시작 세션에 결합하며 성공 전까지 기존 인증수단을 유지한다. 웹과 Android의 등록 흐름을 같은 API에 연결했다. IdP의 인증 강도를 검증할 수 없는 외부 재인증은 교체 근거로 승인하지 않는다. 자세한 API와 호환 범위는 [인증 보안](R210_AUTHENTICATION_SECURITY.md)에 있다.

공개 파일은 검사했던 버전의 private 사본과 descriptor에 결합한다. 같은 경로의 새 파일이나 같은 inode의 수정에 이전 clean 판정을 재사용하지 않는다. 검사 작업의 세대·claim·lease를 조건으로 완료하여 늦은 worker가 새 작업이나 판정을 지우지 못하게 한다. 외부 유입은 격리 영역과 용량 예약을 거치며, 검사 불가를 자동으로 clean으로 올리지 않는다.

공개 다운로드 ticket은 현재 계정·세션 세대·공유 철회를 재검사한다. HTTP 조건과 Range는 이미 연 파일의 같은 validator로 판정한다. `If-Range`가 맞지 않으면 전체 새 표현을 제공하며, HEAD·빈 파일·범위 오류·사전조건을 공통 판정기로 처리한다. 일반 mutable 개인 파일의 모든 외부 writer까지 불변 전송으로 바꾸었다는 뜻은 아니다.

압축 파일 목록·멤버 읽기·묶음 생성·해제, 문서 편집과 서명된 편집 링크의 후속 요청, 미디어 색인·작업·캐시·갤러리도 현재 저장 공간의 예약 경로 규칙을 적용한다. 과거에 등록된 캐시나 metadata를 현재 권한의 근거로 재사용하지 않는다. 저장소 내부 임시 영역은 압축 순회에서도 내려가지 않으며 일반 `.env` 파일과 사용자가 만든 `project/.uploads` 같은 하위 폴더는 정상 접근 대조로 검사한다.

### 미리보기와 문서 변환

문서·사진·영상 파서는 공통 시간·출력·프로세스 그룹 제한과 Linux 파일/통신 제한을 사용한다. 입력은 읽기 전용, 작업 출력은 전용 private 디렉터리에 두며 허용하지 않은 파일·네트워크·프로세스 그룹 이탈을 차단한다.

일반 LibreOffice CLI는 변환 전에 IPC 소켓을 사용하여 이 정책에서 정상 문서도 실패했다. 이를 해결하기 위해 통신 차단을 완화하지 않고, 일회용 C 프로그램에서 LibreOfficeKit의 C API로 직접 문서를 열고 변환한다. 공식 25.2.5.2 헤더와 라이선스를 [third_party/libreofficekit](../third_party/libreofficekit/README.md)에 고정했다. C 프로그램은 입력·출력·profile 경로, ABI 함수 크기, 출력 파일 종류와 magic을 검사한다.

변환 서비스는 시작할 때 같은 sandbox에서 작은 합성 문서를 PDF로 변환한다. 설치 파일의 존재만으로 준비 완료를 표시하지 않는다. 엔진을 열거나 초기화할 수 없으면 `office-engine-unavailable`과 HTTP 503을 사용하여 입력 문서 오류와 구분한다. 이 검증은 엔진 설치와 기본 변환 가능성의 확인이며 모든 지원 형식의 품질 검증을 대신하지 않는다.

### 목록·검색·백그라운드 작업

관리 변경은 관련 경로를 관측하여 색인을 갱신한다. 전수 대조는 요청 처리 밖에서 수행하고, 관측과 파일 stat은 DB writer 잠금 밖에 둔다. 게시 시에는 시작 세대와 현재 저장 공간의 root를 다시 확인한다. 다른 폴더 변경은 관련 없는 폴더 cursor를 무효화하지 않는다. 외부 변경 watcher의 불확실성은 dirty 범위와 대조 작업으로 복구한다.

큰 폴더의 최초 관측에서 각 변경 행마다 전체 새 항목을 다시 세던 rename 후보 집계는 한 번의 identity별 집계로 바꿨다. 유일한 rename의 ID 보존과 여러 hardlink의 모호성 거절은 유지한다. 이전 home ID 조회도 사용자·scope·경로 인덱스를 사용한다. 전체 대조에 쓴 SQLite 연결은 풀에 반환하지 않아 그 연결의 TEMP backing file을 닫으며, 다른 조회 경로의 연결 풀은 유지한다. [실제 파일 벤치마크](CATALOG_BENCHMARK.md)는 임시 파일의 현재값과 관측 최대값, apparent/allocated bytes, 표본 누락과 비용을 구분해 기록한다.

전체 대조의 고정된 TEMP INSERT는 최대 1,024개 SQL 단위로 DEFERRED 트랜잭션에 묶는다. 추정 입력4MiB와 250ms 경과는 작업 사이에 확인하며, 단일 SQLite 호출의 강제 시간 제한을 뜻하지 않는다. 작업 임대 갱신과 최종 main DB 게시 전에 묶음을 닫고, 오류·중단 시 미완료 묶음과 임시 테이블을 정리한다. 전수 대조 연결에만 16MiB의 main 페이지 캐시를 요청하고 종료 시 연결을 닫는다. 이는 프로세스 RSS 상한이 아니다. 현재 root·변경 세대·임대 검사와 최종 원자적 게시, TEMP 설정·WAL 내구성·일반 연결의 캐시 설정은 관련 실제 SQLite 회귀에서 확인했다.

검색은 ACL·즐겨찾기·태그를 후보 LIMIT 전에 적용하고, 정확한 이름과 부분 이름·본문 후보를 합친다. 본문과 snippet은 파일의 content version과 현재 권한에 결합한다. 빈 파일·새 내용·저장 공간 전환 뒤 늦게 도착한 추출 결과는 이전 본문을 다시 게시하지 못한다.

HWP5와 HWPX의 실제 추출기를 연결했다. PDF/이미지 OCR은 기본적으로 꺼져 있으며 사용자가 정한 범위·정책에서 실행한다. 페이지·이미지·구역 출처를 결과에 남긴다. 도구·시간·페이지·픽셀·출력량 상한과 정책 세대를 검사하고, vault의 평문 OCR 색인은 만들지 않는다. [검색 추출 계약](SEARCH_EXTRACTION.md)은 지원 형식과 현재 검증 범위를 설명한다.

작업 알림은 내구 큐를 보조하고 신호 유실은 fallback 조회로 복구한다. 프로세스 간 작업 admission과 잠금, private 파생 캐시의 크기·항목·유효기간·중복 생성 제한을 연결했다. 비용 추정에 의한 admission을 모든 컨테이너의 실제 RSS/cgroup 강제나 혼합 부하 성능 합격으로 표시하지 않는다.

### 개인·팀 동기화와 충돌 보존

home/shared/team이 scope를 포함한 v2 변경 피드를 사용한다. 서버·계정·namespace·prefix가 다른 기존 상태나 자격을 조용히 재사용하지 않는다. 큰 식별자와 sequence는 JavaScript 정밀도 손실을 피하도록 정규 십진 문자열로 검증한다. GET 변경 피드는 namespace 전수 스캔을 실행하지 않는다.

bootstrap은 고정 checkpoint와 임대에 결합한다. 완료된 임대도 원래 유효기간 동안 보존하여 마지막 페이지의 응답 유실을 재시도할 수 있다. 완료 임대는 사용자의 활성 bootstrap 개수에서 제외하되 전체 보존 상한과 prune 보호는 유지한다. 100만 개 보존 SQL 이벤트의 무변경 조회 시험은 실제 100만 파일을 순회한 성능 시험과 구분한다.

업로드 완료 상태와 응답 receipt는 같은 트랜잭션에 저장한다. L1 완료 응답을 받지 못한 동안 같은 경로에 L2가 게시되어도 L1의 재시도는 최초 L1의 결과를 반환한다. 재시도 시 현재 권한은 다시 검사한다.

관리 업로드의 변경 알림은 파일 관측과 완료 응답 기록 전에 처리한다. 실제 파일을 이미 관측한 뒤 늦게 도착하거나 중복된 inotify 알림은 같은 파일의 동기화 revision을 다시 올리지 않는다. 파일 크기와 mtime이 같아도 ctime·device·inode를 포함한 관측 identity가 바뀌면 변경을 게시한다. 검사·본문 추출 작업의 무효화 세대와 사용자에게 반환하는 파일 revision을 같은 의미로 취급하지 않는다.

교체 업로드는 내구 intent, 경로별 프로세스 잠금, 원자적 exchange와 실제 이전 inode 보존을 사용한다. 최초 게시도 source/target 부모를 열린 디렉터리 FD로 고정한다. 클라이언트는 다운로드 종료 후 리비전을 재검사하고, 로컬 교체·삭제의 중단 journal과 이전 inode를 보존한다. 열려 있던 writer가 나중에 쓴 내용도 보존 경로에 남을 수 있으므로 이 보존물은 mutable 파일이다. 불변 snapshot으로 표시하지 않는다.

서버 경계는 [교체 업로드](SYNC_REPLACEMENT.md), 자격은 [scope 자격](SCOPED_SYNC_CREDENTIALS.md), CLI 상태·충돌·재개는 [v2 프로토콜](SCOPED_SYNC_PROTOCOL.md)에 명세했다. Linux CLI 검증을 Windows Cloud Files나 macOS File Provider의 구현·실기 합격으로 바꾸어 쓰지 않는다.

### 네이티브 저장소와 데이터 이동

스토리지 API와 화면은 기능의 지원·설정·활성·검증 상태를 구분한다. 관측 유효기간·root 정책·mapping 세대·실제 대상 identity가 맞아야 작업할 수 있다. 파일시스템 이름이나 명령 성공만으로 quota 강제·앱 전체 시점 복구·중복 장치 복구를 표시하지 않는다.

ZFS/Btrfs adapter와 관리자 검토 → 대상에 결합한 재인증 → 내구 job → privileged worker 흐름을 연결했다. API에는 임의 shell·장치·수신 URL을 받는 인터페이스가 없다. 실제 명령 직전마다 세션·권한·job fence·root 정책·대상 identity를 재확인한다. snapshot, clone/restore-clone, scrub, quota, 로컬 send/receive를 [네이티브 저장소 계약](NATIVE_STORAGE.md) 범위로 제공한다.

저장 공간 이동은 초기 복사, metadata/hash 검증, 커널 쓰기 장벽 확인, 최종 대조, 서명된 참조 전환, 활성화로 진행한다. API·업로드·검색·사용량·스냅샷은 현재 root를 해석한다. 참조 전환과 카탈로그/본문 무효화·대조 작업 등록을 한 DB 트랜잭션으로 처리한다. 중단된 intent와 root 세대는 재개 때 다시 검증한다.

현재 이동은 같은 Btrfs 파일시스템 또는 같은 ZFS 풀 안의 검증 가능한 경로로 제한한다. kernel이 이미 열린 FD와 더러워진 공유 mmap의 쓰기를 차단하지 못하면 이동을 거절한다. 다른 풀의 암호화 보존, SMB remapping, source 자동 삭제는 지원 범위에 넣지 않았다. 세부 제약은 [저장 공간 이동 계약](NAMESPACE_MOVES.md)에 있다.

Oracle의 실제 Btrfs 시험에서는 `ro=true` 이후에도 기존 FD의 쓰기가 가능했다. 같은 후보의 HTTP 이동 작업은 이 조건에서 `quiesce`를 거절했고, 새 승인을 받은 `cancel`이 원본과 private 복사본을 보존했다. 보호 경계는 확인했지만 해당 커널에서 실제 이동은 사용할 수 없다. 이 결과의 `move_verified`와 전체 `passed`는 모두 false로 유지한다.

## DB와 호환성

schema 74–83의 확장과 무효화는 각 migration의 DDL·데이터 변경·버전 기록을 한 트랜잭션으로 적용한다. 새 빈 DB와 이전 schema에서의 마이그레이션은 회귀 시험의 일부다. 실제 운영 DB를 시험 fixture로 사용하지 않는다.

- 이전 등록 pending과 보안 증명은 새 세션/목적 계약의 근거로 재사용하지 않는다.
- 이전 AV clean은 새 고정 공개 버전의 clean 근거로 재사용하지 않는다.
- 카탈로그·본문·네임스페이스·동기화 확장과 완료 bootstrap 임대는 schema 버전에 따라 순차 전환한다.
- 공식 CLI의 v2 상태는 서버·계정·scope에 먼저 결합한다. 레거시 폴더 전환은 기존 keyring 연결을 보존하고, 상태 version marker로 구형 클라이언트의 새 실행을 거절한다. 이미 실행 중인 구형 프로세스를 marker만으로 멈추지는 못한다.
- API/worker/renderer를 전환할 때는 동일 후보의 호환 실행물을 사용해야 한다. DB만 되돌리거나 보안 수정 이전 worker를 섞는 것을 안전한 rollback으로 취급하지 않는다.

## 통합 검증

직전 전체 코어 실행은 **894개 중 892 통과, 0 실패, 환경 전용 2개 제외**였다. 후보 `b3baa8d4675cd17bca635ca6d1792f474a86ea15327d3eb36b587d77a511c0de`와 시험 실행 동안 변경되지 않은 소스 해시를 [전체 코어 증거](evidence/r210-core-final-20261017.json)에 보존했다. 이 결과는 이동 재사용의 HTTP 409 분류와 전체 대조 연결의 TEMP 수명 보완 **이전** 소스의 전체 실행이다.

그 후속 변경을 포함한 로컬 후보 `004e16f2d9ec87608fbb15dfd190d9393dafec478d1ba470483e33264987fe9c`는 schema83과 `r210-integration`을 보고한다. **895개 전체 시험의 컴파일과 일반 빌드가 성공**했고, 관련 선택 시험은 **64/64** 통과했다. 구성은 카탈로그 36개, namespace_move 27개, SQLite TEMP 수명 1개다. [후속 통합 근거](evidence/r210-move-temp-local-20261017.json)에 명령·소스 해시·결과를 기록했다. 이 64개 실행을 895개 전체 실행으로 합산하거나 대체하지 않는다.

이후 GitHub가 정확한 통합 commit `082fc41ea6ae06bfaacf4684c516bc079a8fd959`에서 **895개 전체 Rust 시험을 실행해 893 통과·0 실패·2 제외**, 254.45초로 완료했다. 별도 권한의 소유권 복원 단계도 두 번 각각 1/1로 통과했다. [GitHub 원본 로그와 단계 상태](evidence/r210-github-initial-ci-20261017.json)를 보존했다. 후속 스타일 commit의 Rust 소스는 같지만, 처음 workflow는 그 후 일반 빌드 중 동시성 정책으로 취소됐다. 따라서 전체 Rust 실행의 성공과 전체 CI workflow의 성공을 구분한다.

앞서 완료한 핵심 CI는 `a8b078db6e759ececc0b9447a93417c37555302e`의 [39046838217](https://github.com/SeungHyeonBaek/shNAS/actions/runs/39046838217)이며 **전체 workflow 성공**이다. 이 실행의 전체 Rust 시험은 **893 통과·0 실패·2 제외, 207.61초**였다. 별도의 privileged 소유권 복원 단계도 두 시험을 각각 1/1로 통과했다. 이 두 복원 시험은 일반 suite의 제외 항목과 다른 시험이다. `#[ignore]`된 항목은 실제 FFmpeg 변환과 Landlock 커널 검증이며, 해당 환경의 별도 근거로 확인한다. 일반 빌드·HTTP·웹 계약·공식 CLI 71개와 실제 서버/CLI 연동을 포함한 후속 단계도 성공했다. [정확한 commit·단계·원본 로그 근거](evidence/r210-github-success-a8b078d-20261017.json)를 보존하며, 이 결과의 범위에 뒤의 TEMP 배치 변경은 포함하지 않는다.

그 뒤 TEMP 전용 DEFERRED 배치 변경은 로컬에서 **899개 중 897 통과·0 실패·환경 전용2개 제외**, 145.39초로 전체 실행을 마쳤다. 새 경계 시험을 포함한 stage6개가 모두 통과했고, 실행 중 98개 Rust/Cargo 입력과 시험 바이너리가 바뀌지 않았다. 컴파일은 71초로 성공했고 architecture는 426/상한431을 유지했다. [배치 변경의 전체 실행 근거](evidence/r210-catalog-batch-local-20261017.json)에 정확한 소스를 고정했다. 이 실행 직후 일반 바이너리 빌드를 멈추고 full-reconcile 전용 main cache 후보를 별도 검토했으므로, 해당 추가 후보의 시험·일반 빌드·HTTP 확인은 이 899개 결과에 포함하지 않는다.

최신 `fb749d93` 소스는 그 뒤 main cache 격리 시험을 추가해 **900개 전체 컴파일**, **관련42/42 실행**, **일반 빌드42.413초**로 검증했다. 42개는 catalog 선택40개와 실제 SQLite 연결 수명/cache 격리2개다. 일반 바이너리 SHA-256은 **`e592bcda67f9d62a5c4f191ba3074dcf035a0594392192ef4d6756b360bd59a5`**다. 같은 실행물의 실제 파일1,200개·12 workload·192/192 HTTP 요청이 모두 통과했고 원래 next/deep cursor, 정확한 catalog/sync 개수, 무변경 sync의 전수 스캔0과 cleanup을 확인했다. [최신 로컬 통합 근거](evidence/r210-catalog-cache-local-20261017.json)와 [원본 HTTP 결과](evidence/r210-catalog-cache-smoke-20261017.json)를 보존한다. 이 소스에서 로컬 전체900개를 실행했다고 표시하지 않으며, 이전899 전체 실행과 합산하지 않는다.

최종 소스의 전체 실행은 GitHub의 [핵심 CI 39050127121](https://github.com/SeungHyeonBaek/shNAS/actions/runs/39050127121)에서 완료했다. 정확한 `fb749d93f6ce810ee097488b5516aed5b04dc713`로 **900개 중 898 통과·0 실패·2 제외, 209.84초**, 별도 privileged 소유권 복원 두 시험 각각 **1/1**, 공식 CLI **71/71**을 확인했고 **전체 workflow가 성공**했다. 일반 빌드·HTTP·웹·실제 서버/CLI 연동을 포함한 후속 단계도 모두 성공했다. 제외2개는 FFmpeg와 Landlock 환경 시험이며, 별도 권한으로 다시 실행한 소유권 복원과 구분한다. [원본 단계 상태와 시험 로그](evidence/r210-github-success-fb749d9-20261017.json)에 이 결과를 고정했다.

| 검증 | 결과 | 증거 |
| --- | --- | --- |
| 직전 전체 Rust 실행 | 894개 중 892 통과·0 실패·2 제외, 마지막 HTTP/TEMP 변경 전 소스 | [전체 코어](evidence/r210-core-final-20261017.json) |
| TEMP 배치 변경의 로컬 전체 Rust 실행 | 899개 중 897 통과·0 실패·2 제외, 145.39초; 후속 main cache 변경 전 | [배치 전체 실행](evidence/r210-catalog-batch-local-20261017.json) |
| 최신 배치·main cache 소스의 컴파일·선택 시험 | 900개 컴파일, 관련42/42 실행; 같은 소스의 전체900 실행과 구분 | [최신 로컬 통합](evidence/r210-catalog-cache-local-20261017.json) |
| 같은 소스의 일반 바이너리 | 빌드 성공, 42.413초, schema83 | [최신 로컬 통합](evidence/r210-catalog-cache-local-20261017.json) |
| 최신 완료된 GitHub 핵심 CI | `fb749d93` 전체 workflow 성공 | [최종 소스의 GitHub 성공 근거](evidence/r210-github-success-fb749d9-20261017.json) |
| 같은 CI의 전체 Rust 실행 | 900개 중 898 통과·0 실패·2 제외, 209.84초 | [최종 소스의 GitHub 성공 근거](evidence/r210-github-success-fb749d9-20261017.json) |
| 같은 CI의 별도 소유권 복원 | privileged 단계에서 두 시험 각각 1/1 통과; 일반 suite의 제외 항목과 다름 | [최종 소스의 GitHub 성공 근거](evidence/r210-github-success-fb749d9-20261017.json) |
| 같은 CI의 공식 CLI | 71/71 및 실제 서버/CLI 후속 단계 통과 | [최종 소스의 GitHub 성공 근거](evidence/r210-github-success-fb749d9-20261017.json) |
| 배치 변경 전 전체 시험 컴파일·일반 빌드 | 895개 컴파일 성공, 일반 빌드 성공 | [이전 로컬 통합](evidence/r210-move-temp-local-20261017.json) |
| 배치 변경 전 관련 선택 시험 | 64/64 | [이전 로컬 통합](evidence/r210-move-temp-local-20261017.json) |
| 실제 SQLite TEMP 계측 회귀 | 3/3 | [후속 통합](evidence/r210-move-temp-local-20261017.json) |
| 최신 소스의 1,200파일 실제 HTTP·TEMP 계측 | 12 workload·192/192 요청, 규모 합격 대상 아님 | [최신 작은 HTTP 시험](evidence/r210-catalog-cache-smoke-20261017.json) |
| 이전 ARM 후보의 실제 백만 파일 두 번째 시험 | 준비 3,600.677751초 뒤 제한 실패, 반복 workload 0; 최초 10만 항목 응답 100.705984초 단일 표본 | [실패 원본](evidence/r210-catalog-million-attempt2-20261017.json) |
| 실제 서버와 공식 CLI | 22/22, CLI 24회 실행 | [동기화 HTTP](evidence/r210-sync-http-20261017.json) |
| 인증과 예약 경로 HTTP | 16/16 | [보안 HTTP](evidence/r210-security-http-20261017.json) |
| 기존 기초·검색·quota·복구·인증 privacy HTTP | 60/60 | [기존 HTTP 회귀](evidence/r210-legacy-http-20261017.json) |
| 앱 권한과 검사된 콘텐츠 공개 | 25/25 | [앱 HTTP](R210_APPS_HTTP.md) |
| 최신 정적 architecture 계약 | 통과, 직접 DB open 426/상한431 | [최신 로컬 구조 검사](evidence/r210-catalog-cache-local-20261017.json) |
| 최종 소스의 Oracle ARM 일반 실행물 | 빌드 성공, 103.173064초, 입력98개 일치·불변, schema83 | [최종 ARM 빌드](evidence/r210-arm-fb749d9-build-20261017.json) |
| 같은 ARM 실행물의 1,200파일 HTTP | 12 workload·192/192 요청, 44.624356초, 규모 합격 자격 false | [ARM 실행 근거](evidence/r210-catalog-fb749d9-arm-smoke-run-20261017.json)·[원본 결과](evidence/r210-catalog-fb749d9-arm-smoke-20261017.json) |
| 새 Dockerfile.docrender 이미지 | 빌드 성공, 111.505초, 입력7개 해시 확인 | [새 변환기 패키지](evidence/r210-renderer-package-20261017.json) |
| 새 패키지의 준비 검사 | 정상 종료0·잘못된 secret 거절 종료1, 1.468초 | [새 변환기 패키지](evidence/r210-renderer-package-20261017.json) |
| 새 패키지의 실제 합성 변환 계약 | 9/9, 3.222초 | [새 변환기 패키지](evidence/r210-renderer-package-20261017.json) |
| 실제 Landlock/seccomp와 FFmpeg | 환경 전용 시험 2/2 | [변환기·커널](evidence/r210-renderer-kernel-20261017.json) |
| Btrfs 시험 당시 ARM의 새 loop native API·작업자 | 15/15, 70.906초, 실제 EDQUOT 포함 | [해당 ARM·native·move](evidence/r210-native-move-final-20261017.json) |
| 같은 ARM의 이동 거절·취소 보호 경계 | 5개 확인, 23.58초, exit2·실제 이동 미검증 | [해당 ARM·native·move](evidence/r210-native-move-final-20261017.json) |
| Docker의 일회용 디스크 TEMP 볼륨 | 40 MiB 쓰기·후보 실행 확인, 4.194초, 소유 볼륨 제거 | [Docker TEMP 검증](evidence/r210-catalog-temp-docker-20261017.json) |
| 후속 스타일 계약·페이지·자산 | 실제 CSS 계약4/4, 회귀17/17, 페이지6/6, 자산67/67 | [스타일 통합](evidence/r210-style-integration-20261017.json) |
| Android Java 컴파일과 JVM 단위 시험 | 컴파일 성공, 15/15 | [Android](evidence/r210-android-20261017.json) |

각 행은 연결된 증거의 후보에 해당한다. 실제 동기화·보안 HTTP에는 이전 로컬 후보 `7aee75fe19cca763266be15cf03ad1834403cb1685f630f77216a295a3fb115b`를 사용했다. 최초 변환9개·커널/FFmpeg2개·Btrfs15개에는 이전 ARM 후보 `728b921e9c9801c0e5cfbd03c8d9127a84bfe4b41b5ac9dc01f9402b87534989`를 사용했으며, [이전 ARM 빌드](evidence/r210-arm-build-20261017.json)와 [변환기·커널 근거](evidence/r210-renderer-kernel-20261017.json)를 유지한다. 후속 Btrfs·이동 보호·새 변환기 패키지의 시험 당시 후보는 **`1324c9ddebabcbd123a4ebe56984e7645918e3b7b4b592e9fc5849f3d5b78067`**, source revision은 `candidate-dcdaa60e-deltaf89b7d4b`다. 해당 검사를 아래 새 ARM 실행물에서 다시 했다고 표시하지 않는다.

최종 `fb749d93` 소스의 새 ARM debug 바이너리 SHA-256은 **`4f3cf5c1e2326f1c0d8e1118d4b244c4e473fddf24d07129d5dc4cb7c02eec32`**다. Git 소스와 실제 Rust/Cargo 입력98개가 일치하고 빌드 중에도 바뀌지 않았으며, 103.173064초에 빌드를 마쳤다. runtime은 전체 `fb749d93f6ce810ee097488b5516aed5b04dc713` source revision, `r210-integration`, schema83, SQLite3.53.2를 보고했다. [빌드 근거](evidence/r210-arm-fb749d9-build-20261017.json)와 같은 바이너리의 [44.624356초 HTTP 시험](evidence/r210-catalog-fb749d9-arm-smoke-run-20261017.json)을 보존한다. 파일1,200개·12 workload·192/192 요청, catalog/sync 각각1,200개, 무변경 sync 요청의 서버 전수 스캔0, 소유 프로세스·데이터 정리를 확인했다. [원본 결과](evidence/r210-catalog-fb749d9-arm-smoke-20261017.json)의 규모·지연 기준 자격은 false이며 이전 후보의 백만 파일 실패를 대체하지 않는다. ARM debug 결과를 최적화 release 성능 합격으로 취급하지 않는다.

새 변환기 이미지 ID는 **`sha256:2aa72f071bf30e4cbc0e1d5125314163026b1f9161e7316da20d9c758a8964f2`**다. 검토한 Dockerfile·C adapter·준비 검사·LibreOfficeKit 헤더/라이선스 7개 입력의 해시를 확인해 빌드했고, 패키지 안의 바이너리가 **시험 당시 ARM `1324c9dd…`**와 일치함을 확인했다. 실제 검증은 읽기 전용 root, network none, UID/GID1000, capabilities 전체 제거, no-new-privileges, CPU2, 메모리2GiB, PID256, `nosuid,nodev,noexec` tmpfs768MiB에서 수행했다. 정상 문서·시작 preflight·연결 콘텐츠의 미접속·문자 처리·압축 호환을 포함한 9개 변환 검사가 통과했다. 이 패키지 시험은 이전의 별도 Landlock/seccomp·FFmpeg 환경 시험이나 전체 형식/한국어 품질·혼합 부하 수용 시험을 대체하지 않는다. 운영 배포는 하지 않았다.

공식 CLI의 자체 시험 71개는 별도로 통과했다. Android 시험은 JDK17·SDK36·Gradle9.5.0으로 실제 Java 컴파일과 기존 JVM 시험을 실행한 결과다. 서명된 APK나 실물 기기의 패스키·생체 인증 결과는 포함하지 않는다. Android 변경에는 같은 컴파일 작업을 수행하는 별도 GitHub workflow를 추가했다.

Btrfs 검증은 private mount namespace에 만든 새 1GiB 일반 파일의 loop 파일시스템만 사용했다. 읽기 전용 사본과 stream의 해시·mode·origin, 정책 변경과 권한 철회, 중첩 subvolume 및 손상 stream 거절, 커널 quota 초과를 확인했다. 이 결과는 ZFS, 장치 고장 시 복구, 앱 DB와 일치하는 복구 시점, 독립 백업 또는 중복 장치의 자동 복구 증거가 아니다.

최신 이동 시험은 `copy → copied`, `quiesce → frozen/failed`, 새 승인 뒤 `cancel → cancelled/succeeded`를 실제로 실행했다. Oracle 커널 `6.17.0-1019-oracle`에서 공유 dirty mmap은 거절됐지만 기존 O_TMPFILE FD 쓰기는 가능했고, quiesce 오류는 `namespace-move-existing-fd-write-not-denied`였다. 따라서 결과를 `admission_guard_verified: true`, **`move_verified: false`, `passed: false`, exit2**로 보존한다. 원본과 private 복사본의 보존·취소는 확인했으며 성공적인 참조 전환·활성화·그 후 재시작/재부팅은 이 실행에 포함되지 않는다.

Docker TEMP 검증은 NAS 데이터를 마운트하지 않은 일회용 볼륨에서 UID1000·읽기 전용 root·32 MiB tmpfs 조건으로 40 MiB를 기록하고 정확한 시험 당시 ARM `1324c9dd…` 실행을 확인한 결과다. 사용한 기존 파일시스템 이미지 태그는 `shnas-rust:all-features-20261012-r209-clean-ui`지만, 그 안의 기존 실행물이 보고한 값은 `r206-security`, schema73, source `578329b8da4112db36df8a87e9b23c23cd0d1c06`였다. 별도로 마운트한 후보만 r210/schema83을 보고했다. 이 관측 값을 태그 이름에 맞춰 바꾸지 않는다. 새 변환기 패키지는 위의 별도 이미지와 검사로 검증했으며, 이 TEMP 볼륨 시험을 Docker 백만 파일 벤치마크의 합격으로 취급하지 않는다.

첫 실제 백만 파일 시도는 10만 항목 단일 폴더의 최초 요청이 120초 한도를 넘어서 중단됐다. [첫 실패 원본](evidence/r210-catalog-million-attempt1-20261017.json)과 이후 복잡도·인덱스·TEMP 보완을 [벤치마크 기록](CATALOG_BENCHMARK.md)에 남겼다.

두 번째 시험은 기존 ARM debug 후보 **`1324c9dd…`**에서 실제 빈 파일 100만 개를 만들고 실행했다. 10만 항목 폴더의 최초 요청은 **100.705984초**에 응답했지만, 이어지는 production worker의 초기 대조·sync 준비가 **3,600.677751초** 안에 완료되지 않아 실패했다. 반복 workload는 **0개**이며 첫 페이지·후속 cursor·무변경 sync의 반복 p50/p95/p99 결과가 없다. 최초 응답은 파일 생성으로 OS cache가 가열된 단일 표본이며 cold disk나 반복 지연 합격값이 아니다. [두 번째 실패 원본](evidence/r210-catalog-million-attempt2-20261017.json)은 당시 프로세스 종료와 보존된 private 디렉터리를 그대로 기록한다. 그 디렉터리는 이후 소유 경로·프로세스 부재·mount를 확인한 뒤 제거했고 [별도 정리 근거](evidence/r210-catalog-million-attempt2-cleanup-20261017.json)에 남겼다. 최신 TEMP 배치·main cache 코드의 작은 시험이나 완료된 CI를 이 실제 규모 시험의 합격으로 대체하지 않는다.

### 남아 있는 규모·작업 진행성 경계

다음은 소스에서 확인한 미해결 조건이다. TEMP 배치·전용 cache의 통과 결과로 해결 처리하지 않으며, PERF01·PERF02·PERF03·SYNC01의 후속 검증에 포함한다.

| 경계 | 현재 동작과 영향 | 확인할 조건 |
| --- | --- | --- |
| 용량 관측과 카탈로그 작업의 순서 | [run_catalog](../rust/src/workers.rs)는 catalog 복구와 최대256개 sync 반영 뒤 `quota.observe`의 `spawn_blocking` 완료를 await한다. 긴 용량 순회가 끝나기 전에는 다음 catalog 복구·sync 묶음으로 진행하지 못한다. | 긴 quota 관측과 catalog/sync 복구가 함께 있을 때의 진행성·공정성 |
| 용량 관측의 임대 상실 | [observe_usage](../rust/src/files.rs)는 **300초** 임대로 작업을 받고 heartbeat 실패 시 `lease_lost`만 기록한다. scope와 해당 home의 vault 순회가 끝난 뒤 그 값을 확인하므로 게시할 수 없는 관측도 이미 시작한 순회를 계속할 수 있다. | 임대 상실 뒤 순회 중단 지연과 자원 회수 |
| watcher와 실제 준비 상태 | [watcher의 healthy](../rust/src/catalog_watcher.rs)는 감시 등록 상태이며 catalog의 `dirty`·`full_required`를 해소하지 않는다. [project_pending](../rust/src/sync_feed.rs)은 `full_required=0`인 namespace만 선택하고, 초기 sync 준비 완료에는 `dirty=0`, 완료된 scan, 남은 projection 없음도 요구한다. | 감시 복구 뒤 실제 catalog 정리·projection 소진·bootstrap 준비까지의 수렴 |
| 큐에서 실행한 전수 대조의 긴 게시 | [catalog.reconcile](../rust/src/catalog.rs)의 **120초** 임대는 main 트랜잭션 시작과 끝에 검사하지만 그 긴 게시 중에는 갱신하지 않는다. 남은 임대 시간을 넘으면 마지막 검사에서 rollback될 수 있다. | 큰 원자적 게시의 임대 유지·재시도와 중복 작업 비용 |

quota의 300초 임대와 catalog의 120초 임대는 다른 작업의 조건이다. `lease=None`인 초기 전수 대조에는 큐 작업의 120초 제한이 적용되지 않으며, 그 뒤 시작된 queued 대조는 따로 확인해야 한다. [실행 중 별도 관측](evidence/r210-catalog-worker-observations-20261017.json)은 main 게시 뒤에도 sync 준비가 끝나지 않은 상태와 작업 스레드의 `D / __wait_on_buffer`를 기록했다. 이 관측만으로 실제 Rust 호출 스택, 특정 파일시스템·장치 고장, CPU만의 병목 또는 단일 실패 원인을 확정하지 않는다. 단계별 진단과 남은 규모 기준은 [벤치마크 기록](CATALOG_BENCHMARK.md)에 유지한다.

INSTREAM fixture는 실제 shNAS worker의 프로토콜·게시 경로 검증이며 악성코드 탐지 엔진의 품질 시험은 아니다.

실행 증거에는 기준 소스, schema, 바이너리 SHA-256, 명령, 환경, 결과를 묶고 토큰·비밀번호·운영 경로의 파일 내용은 포함하지 않는다. CI 검사는 기준 개수를 높이거나 실패한 시험을 제거하는 방식으로 통과시키지 않는다.

### GitHub Actions 상태

최신 핵심 CI는 [2026-10-17 16:57 UTC에 수집한 `fb749d93`의 전체 성공](evidence/r210-github-success-fb749d9-20261017.json)이다. 해당 소스 전달은 [16:36 UTC의 근거](evidence/r210-catalog-batch-git-integration-20261017.json), CI 뒤 `master`의 정상 fast-forward는 [16:58 UTC의 소스 통합 근거](evidence/r210-master-source-integration-20261017.json)에 남겼다. 이전 `a8b078d`의 [성공 결과](evidence/r210-github-success-a8b078d-20261017.json)는 그 소스 범위의 역사로 보존한다.

| 범위 | 기준 | 확인 결과 |
| --- | --- | --- |
| 외관 계약 | `a8b078db6e759ececc0b9447a93417c37555302e` | [39046838239](https://github.com/SeungHyeonBaek/shNAS/actions/runs/39046838239) 성공 |
| Android 컴파일·시험 | `082fc41ea6ae06bfaacf4684c516bc079a8fd959` | [39045935370](https://github.com/SeungHyeonBaek/shNAS/actions/runs/39045935370) 성공, 실제 build 1분26초; 후속 스타일 commit의 Android tree는 동일 |
| 핵심 통합 회귀 | `a8b078db6e759ececc0b9447a93417c37555302e` | [39046838217](https://github.com/SeungHyeonBaek/shNAS/actions/runs/39046838217) 전체 성공; Rust 893 통과·환경 전용2개 제외, 별도 privileged 복원2개 통과 |
| 후속 배치·main cache의 핵심 통합 회귀 | `fb749d93f6ce810ee097488b5516aed5b04dc713` | [39050127121](https://github.com/SeungHyeonBaek/shNAS/actions/runs/39050127121) 전체 성공; Rust 898 통과·환경 전용2개 제외, 209.84초; 별도 privileged 복원2개·공식 CLI71개·후속 단계 통과 |

직전 `082fc41`의 [핵심 workflow 39045935232](https://github.com/SeungHyeonBaek/shNAS/actions/runs/39045935232)는 동시성 정책으로 취소됐다. Rust 전체 시험 단계의 893 통과·2 제외와 root-restore의 두 검사 성공은 [원본 로그](evidence/r210-github-initial-ci-20261017.json)로 확인했지만, 다음 빌드 도중 취소된 전체 workflow를 성공으로 표시하지 않는다.

## 통합 중 발견하여 보완한 경계

1. LibreOffice CLI의 IPC 요구와 엄격한 통신 차단의 충돌: LibreOfficeKit C adapter와 실제 변환 시작 검사를 사용한다.
2. 완료 bootstrap의 응답 유실과 활성 임대 상한 충돌: 완료 임대를 TTL 동안 보존하되 활성 상한에서 제외한다.
3. 업로드 완료 응답 유실 뒤 동일 경로의 새 버전: 최초 응답 receipt를 원래 게시 결과에 고정한다.
4. namespace 참조 전환 뒤 이전 root의 카탈로그·본문 결과: 같은 트랜잭션의 세대 무효화와 관측·게시의 현재 root 검사를 적용한다.
5. 풀에서 재사용하는 SQLite 연결의 임시 스캔 테이블: 여러 namespace와 중단 후 재시도에서도 이전 임시 테이블이 남지 않도록 정리 경로를 보완한다.
6. 완료 ACK 뒤 작업자나 늦은 inotify 알림이 만든 허위 revision: 실제 관측 identity와 작업 무효화 세대를 분리하고, 알림 → 관측 → 응답 기록 순서를 고정한다.
7. 압축·편집·미디어 파생 경로의 내부 파일 접근: 사용자 경로 확인을 후속 작업과 기존 grant·cache까지 적용하고 정상 사용자 파일의 양성 대조를 추가한다.
8. Btrfs filesystem UUID 조회에 subvolume 경로를 사용하는 오류: 실제 mountpoint를 사용하고 전후 mount identity와 열린 경로를 재검사한다.
9. Android의 기존 무인자 패스키 등록 호출과 새 재인증 API의 불일치: 공통 보안 설정 화면에 연결하고 실제 SDK Java 컴파일로 확인한다.
10. Btrfs 6.6.3의 quota 표 형식: 실제 `Qgroupid / Max referenced / Max exclusive / Parent / Path`와 기존 형식을 엄격하게 해석하고, 표시 경로를 identity나 quota 근거로 사용하지 않는다.
11. 큰 폴더 초기 관측의 반복 전수 집계: identity별 rename 후보를 한 번 집계하고 legacy home 조회 인덱스를 사용하며, hardlink 모호성과 ID 보존 회귀를 유지한다.
12. 전체 대조 후 풀 연결에 남는 SQLite TEMP 파일: 해당 연결만 retire하여 종료하고 실제 SQLite 수명 및 production worker의 임시 파일 해제를 확인한다.
13. 전체 대조의 TEMP SQL 반복 쓰기와 작은 main 페이지 캐시: TEMP 전용 DEFERRED 묶음과 종료되는 전수 대조 연결의 캐시 설정을 적용하고, 다른 DB writer·내구성·중단 정리와 실제 HTTP를 검증한다. 모델의 논리 I/O 감소를 백만 파일 성능 결과로 환산하지 않는다.
14. 이동 요청 재사용을 503으로 분류하는 오류: 409로 응답하며 변조·정상 접수·재사용 후의 작업/이동/증명 상태를 함께 검사한다.

## 이어서 필요한 일

현재 코드에 존재하지 않는 기능도 남아 있다. 독립 원격 복제의 계정/삭제권한 분리와 복원 UX, Windows/macOS 네이티브 파일 제공자, Android/iOS 원본 백그라운드 사진 백업, 앨범/시간선/선택 인식, 버전 복원과 접근성의 전체 사용자 흐름을 후속 구현 대상으로 유지한다.

별도의 실환경 합격 조건은 ZFS·장치 장애·키 복구, 실제 SMB 사용자별 OS ACL과 지속 연결 철회, 독립 대상의 보존 기간 중 삭제 거부, 지원 OS 설치/서명/업데이트, 한국어 정답 corpus, 대규모 혼합 부하와 DSM/TrueNAS 직접 비교다. 코드가 있거나 Linux fixture가 통과했다는 사실만으로 이 조건을 완료 처리하지 않는다.
