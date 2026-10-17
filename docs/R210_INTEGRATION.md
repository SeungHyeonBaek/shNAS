# r210 성능·보안·기능 통합 기록

이 릴리스는 [23개 과제의 개선계획](IMPROVEMENT_PLAN_2026-10-17.md)을 따라 만든 서버·웹·공식 동기화 CLI·Android 인증 변경을 통합한다. 기준은 `73ac455b53e271475992346743c1b03e7f2542b4`이며 DB 목표는 schema 83이다. 과제 전체의 상태와 아직 필요한 수용 시험은 [개선 구현 기록](IMPROVEMENT_LEDGER.md)에 남긴다.

## 현재 판정

통합 검증 진행 중이다. GitHub 소스 반영, 격리된 후보 실행, 운영 서비스 적용은 각각 실제로 수행한 상태만 기록한다. 현재 문서의 시험 수치를 아직 실행하지 않은 최종 소스의 합격으로 재사용하지 않는다.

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

## DB와 호환성

schema 74–83의 확장과 무효화는 각 migration의 DDL·데이터 변경·버전 기록을 한 트랜잭션으로 적용한다. 새 빈 DB와 이전 schema에서의 마이그레이션은 회귀 시험의 일부다. 실제 운영 DB를 시험 fixture로 사용하지 않는다.

- 이전 등록 pending과 보안 증명은 새 세션/목적 계약의 근거로 재사용하지 않는다.
- 이전 AV clean은 새 고정 공개 버전의 clean 근거로 재사용하지 않는다.
- 카탈로그·본문·네임스페이스·동기화 확장과 완료 bootstrap 임대는 schema 버전에 따라 순차 전환한다.
- 공식 CLI의 v2 상태는 서버·계정·scope에 먼저 결합한다. 레거시 폴더 전환은 기존 keyring 연결을 보존하고, 상태 version marker로 구형 클라이언트의 새 실행을 거절한다. 이미 실행 중인 구형 프로세스를 marker만으로 멈추지는 못한다.
- API/worker/renderer를 전환할 때는 동일 후보의 호환 실행물을 사용해야 한다. DB만 되돌리거나 보안 수정 이전 worker를 섞는 것을 안전한 rollback으로 취급하지 않는다.

## 통합 검증

최신 보안·카탈로그·동기화 통합의 로컬 서버 `7aee75fe19cca763266be15cf03ad1834403cb1685f630f77216a295a3fb115b`는 schema83과 `r210-integration`을 보고한다. 같은 소스의 Rust 시험은 총 882개 중 **880 통과, 0 실패, 환경 전용 2개 제외**였다. [전체 코어 증거](evidence/r210-core-20261017.json)는 소스 파일별 해시와 실행 명령을 포함한다. 이후 변경이 생긴 구성 요소는 그 변경의 별도 결과와 최종 CI를 함께 확인한다.

| 검증 | 결과 | 증거 |
| --- | --- | --- |
| 실제 서버와 공식 CLI | 22/22, CLI 24회 실행 | [동기화 HTTP](evidence/r210-sync-http-20261017.json) |
| 인증과 예약 경로 HTTP | 16/16 | [보안 HTTP](evidence/r210-security-http-20261017.json) |
| 기존 기초·검색·quota·복구·인증 privacy HTTP | 60/60 | [기존 HTTP 회귀](evidence/r210-legacy-http-20261017.json) |
| 앱 권한과 검사된 콘텐츠 공개 | 25/25 | [앱 HTTP](R210_APPS_HTTP.md) |
| 정적 architecture 계약 | 28/28, 직접 DB open 423/상한431 | [구조 검사](evidence/r210-architecture-20261017.json) |
| Oracle ARM 서버와 시험 실행물 | locked build 성공, schema83 | [ARM 빌드와 소스 해시](evidence/r210-arm-build-20261017.json) |
| 실제 문서·이미지·한국어 미리보기 | 9/9 | [변환기·커널](evidence/r210-renderer-kernel-20261017.json) |
| 실제 Landlock/seccomp와 FFmpeg | 환경 전용 시험 2/2 | [변환기·커널](evidence/r210-renderer-kernel-20261017.json) |
| 새 loop Btrfs의 native API와 작업자 | 15/15, 실제 EDQUOT 포함 | [네이티브 저장소](evidence/r210-native-storage-20261017.json) |
| Android Java 컴파일과 JVM 단위 시험 | 컴파일 성공, 15/15 | [Android](evidence/r210-android-20261017.json) |

공식 CLI의 자체 시험 71개는 별도로 통과했다. Oracle ARM 서버 `728b921e9c9801c0e5cfbd03c8d9127a84bfe4b41b5ac9dc01f9402b87534989`는 위의 실제 변환기·커널·Btrfs 시험에 사용했다. 이 빌드는 debug profile이며 성능 최적화 release 빌드로 표시하지 않는다. Android 시험은 JDK17·SDK36·Gradle9.5.0으로 실제 Java 컴파일과 기존 JVM 시험을 실행한 결과다. 서명된 APK나 실물 기기의 패스키·생체 인증 결과는 포함하지 않는다. Android 변경에는 같은 컴파일 작업을 수행하는 별도 GitHub workflow를 추가했다.

Btrfs 검증은 private mount namespace에 만든 새 1GiB 일반 파일의 loop 파일시스템만 사용했다. 읽기 전용 사본과 stream의 해시·mode·origin, 정책 변경과 권한 철회, 중첩 subvolume 및 손상 stream 거절, 커널 quota 초과를 확인했다. 이 결과는 ZFS, 장치 고장 시 복구, 앱 DB와 일치하는 복구 시점, 독립 백업 또는 중복 장치의 자동 복구 증거가 아니다. Oracle 커널 `6.17.0-1019-oracle`에서 이미 열린 O_TMPFILE FD의 쓰기를 차단하지 못했으므로 namespace 이동의 쓰기 장벽 합격으로 사용하지 않는다.

실제 100만 파일 corpus 측정, 이동의 현재 커널 거절·취소 경로와 최종 GitHub CI는 각각 해당 실행 뒤 기록한다. INSTREAM fixture는 실제 shNAS worker의 프로토콜·게시 경로 검증이며 악성코드 탐지 엔진의 품질 시험은 아니다.

실행 증거에는 기준 소스, schema, 바이너리 SHA-256, 명령, 환경, 결과를 묶고 토큰·비밀번호·운영 경로의 파일 내용은 포함하지 않는다. CI 검사는 기준 개수를 높이거나 실패한 시험을 제거하는 방식으로 통과시키지 않는다.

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

## 이어서 필요한 일

현재 코드에 존재하지 않는 기능도 남아 있다. 독립 원격 복제의 계정/삭제권한 분리와 복원 UX, Windows/macOS 네이티브 파일 제공자, Android/iOS 원본 백그라운드 사진 백업, 앨범/시간선/선택 인식, 버전 복원과 접근성의 전체 사용자 흐름을 후속 구현 대상으로 유지한다.

별도의 실환경 합격 조건은 ZFS·장치 장애·키 복구, 실제 SMB 사용자별 OS ACL과 지속 연결 철회, 독립 대상의 보존 기간 중 삭제 거부, 지원 OS 설치/서명/업데이트, 한국어 정답 corpus, 대규모 혼합 부하와 DSM/TrueNAS 직접 비교다. 코드가 있거나 Linux fixture가 통과했다는 사실만으로 이 조건을 완료 처리하지 않는다.
