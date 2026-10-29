# shNAS 개선 구현 기록

기준 계획: `shNAS_improvement_plan_2026-10-17.docx`, 2026-10-17, 23개 개발 과제.

이 문서는 구현·시험·실제 환경 확인·배포를 구분한다. 기존 기능의 존재나 코드 컴파일만으로 계획의 수용 기준을 완료 처리하지 않는다. GitHub 반영은 소스 전달이며 운영 배포와 구분한다.

## 상태와 증거

- 구현: `대기`, `진행`, `부분`, `완료`. 완료에는 해당 과제의 API·UI·호환·실패 처리 범위가 포함된다.
- 자동 시험: `미실행`, `실패`, `일부 통과`, `통과`. 실행 명령·commit·결과 요약·로그 경로를 함께 기록한다.
- 실제 환경: `미검증`, `시험 환경 검증`, `지원 환경 검증`, `해당 없음`. 마지막 값에는 이유가 필요하다. 에뮬레이터·mock·loop 장치는 실제 OS·실물 장애 결과로 바꾸어 적지 않는다.
- 적용: `미반영`, `GitHub 반영`, `후보 배포`, `운영 반영`. 배포물의 image digest 또는 binary hash와 schema를 기록한다.
- 패키지 판정: 필요한 구현과 수용 시험을 모두 통과하면 `완료`. 일부 코드만 구현했거나 장비·인증서·계정·시험 환경이 없으면 `부분` 또는 `검증 대기`로 기록한다.

과제별 완료율은 산정하지 않는다. 다음 동작과 남은 합격 조건을 명시한다. 새 요구가 생기면 기존 완료 조건을 조용히 바꾸지 않고 결정 기록으로 범위 변경을 남긴다.

## 현재 전달과 적용 상태

2026-10-17에 검증한 소스 **`fb749d93f6ce810ee097488b5516aed5b04dc713`를 GitHub `master`에 정상 fast-forward로 반영했다.** `improve/20261017-plan`도 같은 소스를 가리켰다. 핵심 CI 전체가 성공했고 Rust는 **900개 중 898 통과·0 실패·환경 전용2개 제외**였다. 같은 소스의 새 ARM 바이너리도 빌드와 파일1,200개·192/192 HTTP를 통과했다. 원격 소스 통합 시점의 변경 파일151개와 원운영 checkout의 `73ac455b53e271475992346743c1b03e7f2542b4`·clean 상태 유지는 [master 소스 통합 근거](evidence/r210-master-source-integration-20261017.json)에 있다. 실제 시험은 일회용 후보와 데이터에서 수행했고 운영 배포는 하지 않았다. 후속 시험·실패·정리 근거는 같은 통합 브랜치의 별도 문서 변경으로 관리한다.

23개 과제 전체는 완료로 판정하지 않는다. 이전 ARM 후보의 두 번째 백만 파일 시험은 준비 단계의 1시간 제한을 넘겨 실패했고 반복 workload는 0개다. 최신 변경의 실제 규모 성능 합격은 확인하지 않았다. 첫 148개 파일의 [082fc41ea6ae06bfaacf4684c516bc079a8fd959](https://github.com/SeungHyeonBaek/shNAS/commit/082fc41ea6ae06bfaacf4684c516bc079a8fd959) 통합, 후속 스타일, TEMP 배치·cache 변경과 시험의 범위를 아래에 구분한다. 새 문서 변환 패키지는 SEC05에 적힌 이전 ARM 후보에서 검증한 결과다.

후속 스타일 계약 보완 3개 파일은 [a8b078db6e759ececc0b9447a93417c37555302e](https://github.com/SeungHyeonBaek/shNAS/commit/a8b078db6e759ececc0b9447a93417c37555302e)로 같은 브랜치에 추가 반영했으며 Rust 소스는 동일하다. 정확한 적용 파일과 후보 시험은 [스타일 통합 근거](evidence/r210-style-integration-20261017.json)에 있다.

그 뒤 TEMP 배치와 full-reconcile 전용 main cache의 Rust4개 파일은 [fb749d93f6ce810ee097488b5516aed5b04dc713](https://github.com/SeungHyeonBaek/shNAS/commit/fb749d93f6ce810ee097488b5516aed5b04dc713)로 반영했다. [전후 해시·원격 branch 반영 근거](evidence/r210-catalog-batch-git-integration-20261017.json)의 네 입력은 로컬 검증 소스와 일치한다. 기존 Oracle 백만 파일 실행의 후보와 운영 서비스는 이 전달로 바꾸지 않았다.

## 전체 작업 목록

다음 표는 2026-10-17 통합 작업의 현재 상태다. `부분`은 아래에 적힌 실제 구현이 있다는 뜻이며, 과제 전체의 수용 기준을 통과했다는 뜻은 아니다. 최신 통합 결과와 정확한 시험 환경은 [R210_INTEGRATION.md](R210_INTEGRATION.md)에 기록한다.

| ID | 과제 | 구현한 범위 | 남은 핵심 합격 조건 | 현재 판정 |
| --- | --- | --- | --- | --- |
| FND01 | 측정 기준과 구현 상태 확정 | 실제 소스·schema·이미지 기준, 재현 가능한 시험과 상태 기록 | 동일 장비 반복 부하·경쟁 제품 비교 T14 | 부분 |
| SEC01 | 인증수단 변경 재인증 | 세션·목적·대상·인증 세대에 결합한 일회용 재인증, MFA·패스키·앱 자격 API/UI | 신뢰한 IdP의 외부 재인증, 지원 OS의 패스키 실기 T01 | 부분 |
| SEC04 | 인증 시작 요청 수용량 제한 | 계정/IP/전역 시작 예산, 유한 challenge·기록, 실제 HTTP 제한 | 혼합 NAT·다중 인스턴스·RSS 부하 기준 T04 | 부분 |
| SEC02 | 파일 버전에 결합한 백신 판정 | 세대·lease·digest·검사 사본, 늦은 완료와 재등록 fencing | 실제 검사 엔진·서명 갱신과 혼합 writer 부하 T02 | 부분 |
| SEC03 | 외부 공유와 업로드 검사 정책 | 격리 유입, 고정 검사 사본 공개, d2 ticket·공유 철회 | 실제 nginx/검사기 장애·기존 공유 전환 전체 T03 | 부분 |
| SEC05 | 변환기 실행과 접근 범위 통일 | 공통 제한기, Landlock/seccomp, LibreOfficeKit C 변환기·시작 검사, 새 ARM 패키지 변환9개·준비 검사, 이전 커널/FFmpeg2개 통과 | 혼합 작업 부하·지원 환경별 변환 품질과 취소 자원 T05 | 부분 |
| SRCH01 | 검색 필터와 본문 버전 정확성 | ACL·태그·즐겨찾기 선필터, 순위 병합, 본문 세대·늦은 게시 거절 | 외부 writer 대규모 수렴 시간과 한글 relevance T08 | 부분 |
| PERF04 | 조건부 전송과 재개 정합성 | 열린 FD 기준 GET/HEAD/Range·사전조건, 고정 공개 바이트 | 실제 nginx와 DAV 전체 전송 경로 T03 | 부분 |
| STOR01 | 실제 기능과 보장 수준 표시 | API·UI의 지원/설정/활성/검증 분리, 대상 identity·유효기간 | 설치 환경별 실제 도구·권한·기능 확인 T10 | 부분 |
| PERF01 | 변경 로그와 증분 카탈로그 | 경로 관측·폴더 세대·root fence, rename 집계·인덱스, TEMP SQL 묶음·전용 연결 cache·해제, 실제 계측과1,200파일 HTTP | 단일 폴더 10만 항목·실제 100만 파일 재측정, 대형 게시 임대·quota 순회에 막히는 복구·watcher 뒤 실제 수렴 T06 | 부분 |
| AUTH01 | 프로토콜 권한 계약과 철회 | 웹/DAV/sync 현재 권한·epoch 재검사, SMB 공유 루트 축소·예약 경로 차단 | SMB 사용자별 OS ACL, 실제 지속 연결 철회 T07/T09 | 부분 |
| PERF02 | 용량 원장과 쓰기 예약 | 업로드 예약·복구, 현재 root 기준 사용량·quota, 네이티브 quota 연결 | 모든 외부 writer의 커널 강제·shadow 대조·임대 상실 뒤 순회 중단 T07 | 부분 |
| PERF03 | 작업 알림과 공통 자원 예산 | 내구 큐 알림·fallback, 프로세스 간 예산 admission·잠금, 파생 캐시 | 시작 p95 1초·긴 quota 순회와 catalog/sync의 공정성·실제 총 RSS 강제 T05/T14 | 부분 |
| SYNC01 | 팀 변경 피드와 증분 동기화 | home/shared/team v2 피드·자격·CLI, bootstrap lease, 멱등 receipt·이전 inode 보존, 실제 서버/CLI22개 통과 | 대규모 catalog 복구 뒤 projection·bootstrap 준비, OS watcher·다중 writer·지원 OS 실기 T09 | 부분 |
| STOR02 | 첫 네이티브 저장소 통합 | ZFS/Btrfs 구조화 adapter·root 정책·작업·snapshot/clone/quota/send/receive, 시험 당시 ARM의 새 loop Btrfs15개 통과 | ZFS·손상 장치·전원 차단·키 복구·앱 복구 시점 T10 | 부분 |
| STOR03 | 풀 구성과 데이터 이동 | 같은 FS/풀 이동 API/UI·내구 job, 실제 private 복사·커널 미지원 거절·새 승인 취소의 보호 경계5개 확인 | 현재 Oracle 커널은 이동 불가; 지원 커널의 실제 전환·재부팅·다른 풀 암호화·SMB remap T10 | 부분 |
| STOR04 | 독립 복제와 보존 보호 | 로컬 native stream primitive와 보장 한계 표시 | 독립 대상·계정/삭제권한 분리·원본 없는 복원 T10 | 대기 |
| CLNT01 | Windows와 macOS 정식 클라이언트 | 공통 정식 CLI v2·계정 binding·충돌/삭제 복구·Linux 시험 | Cloud Files/File Provider, 설치·서명·업데이트·실기 T11 | 부분 |
| MOB01 | 모바일 사진 백업 완성 | 기존 Android의 재인증·패스키 bridge 호환 보완, 실제 Java 컴파일·JVM15개와 CI 연결 | Android/iOS 원본 백그라운드 업로더·1만 corpus T12 | 대기 |
| PHOTO01 | 사진 탐색과 선택적 인식 | 기존 미디어 조회의 현재 권한·root 계약 보완 | 앨범/시간선/공유 권한·인식 동의/삭제 전체 T12 | 대기 |
| SRCH02 | 한국어 문서 추출과 OCR | HWP5/HWPX 추출, 선택 OCR, 페이지/구역 출처와 세대·ACL fence | 한글 정답 corpus recall@20·실제 OCR 품질 T08 | 부분 |
| UX01 | 공유와 복원 중심 사용자 흐름 | 재인증·동기화 상태·검색 출처·native/move 관리 UI | 버전 복원 핵심 흐름·키보드/스크린리더·사용성 T13 | 부분 |
| QA01 | 통합 검증과 경쟁 제품 비교 | core·정식 CLI·HTTP·UI·커널/native fixture와 CI 연결 | 교차 기능 최종 gate·실제 OS·공정한 경쟁 비교 T01–T14 | 부분 |

STOR02의 native quota 하위 기능은 PERF02 전환의 선행 조건이 될 수 있다. 전체 저장소 작업이 끝날 때까지 관련 없는 데이터 기반 개발을 중단하지 않는다. 독립 P0 수정은 통합 릴리스와 별도로 검증·반영할 수 있다.

## 수용 시험 목록

| 시험 | 반드시 확인할 동작 |
| --- | --- |
| T01 | MFA 교체·pending 조회에 세션·목적·주체 결합, 기존 인증수단 유지, 만료·재사용·경합·복구·SSO 경로 |
| T02 | 검사 도중 동일 inode·크기 수정, 재등록, 이전 작업 완료, 중단·재시도에서 버전별 판정 보존 |
| T03 | GET·HEAD·Range·offload의 공개 판정 일치, 조건부 전송, 다운로드 횟수·lease 정산 |
| T04 | 인증 시작 폭주 중 challenge·기록 메모리 상한 및 정상 사용자 로그인 |
| T05 | 변환기 무한 실행·하위 프로세스·외부 참조 제한, 취소·종료 후 자원 반환 |
| T06 | 다른 폴더 변경 시 cursor 유지, watcher 유실·역순·overflow·재시작 후 수렴, 정상 전체 scan 제거 |
| T07 | 병렬 업로드·덮어쓰기·취소·만료·복원·외부 writer의 quota·권한과 중단 정산 |
| T08 | 제한 밖 favorite·tag 후보, 정확/부분 파일명 병합, 본문 변경·ACL·OCR 삭제·vault 잠금 |
| T09 | home/team offline 충돌·rename·삭제·권한 철회·cursor 만료·중단 재개 |
| T10 | capability 정직성, native snapshot과 DB 복구 시점, 풀 이동, 독립 복원·키·보존 경계 |
| T11 | Windows/macOS 파일 제공자, 설치·서명·업데이트·실패 복구를 지원 OS에서 실행 |
| T12 | 모바일 원본 수신·검증, 중단·재개·중복·Live Photo·영상, 인식 opt-out과 파생 정보 삭제 |
| T13 | 공유·복원 핵심 업무 완료, 키보드·스크린리더·확대·좁은 화면 |
| T14 | 같은 조건의 반복 성능·자원 측정, warm/cold 분리, 경쟁 제품의 장비·정책 차이 명시 |

## 작업 기록 형식

아래 항목을 진행한 과제마다 추가한다. 상위 과제가 부분이면 실제 완료된 하위 범위의 이름과 증거를 적는다.

```text
### ID 과제명
기준 commit:
구현: 대기 / 진행 / 부분 / 완료
변경 범위:
호환 API·schema·구형 worker·구형 client:
자동 시험: 상태, 명령, 실행 commit, 통과/실패, 재현과 로그
실제 환경: 상태, OS·장비·FS·프로토콜·설정, 확인한 범위
GitHub: commit URL, PR 또는 branch, CI 실행 URL와 결과
적용: 상태, 배포물 hash·schema, 배포한 범위와 확인
아직 남은 수용 기준:
다음 동작:
판정: 부분 / 검증 대기 / 완료
```

## 실제 환경이 필요한 작업

| 범위 | 필요한 증거 | 현재 미확인 사항 |
| --- | --- | --- |
| FND01, QA01 | 기준 장비·데이터셋 반복 측정, 공식 지원 DSM 장비와 지원 TrueNAS 환경 | 가용 장비·동일 조건 비교 가능 범위 |
| AUTH01, PERF02 | 실제 SMB/DAV/sync writer, OS ACL과 커널 quota, 지속 연결 철회 | 현재 노출 프로토콜·SMB 설정·quota 강제 경로 |
| SEC03, PERF04 | 실제 nginx offload와 앱 스트리밍, 고정 버전 공개 | 외부 writer와 offload 사이 버전 고정 수단 |
| STOR02, STOR03 | 여분 ZFS 풀, 재부팅·장애·복구, 파일·ACL·키·앱 상태 | 여분 장비·가상 디스크의 검증 한계 |
| STOR04 | 독립 원격 대상과 분리된 삭제 권한, 원본 없이 복원 | 대상·자격증명·보존 정책 선택 |
| CLNT01 | Windows와 macOS 지원 장치, 실제 서명·notarization·업데이트 | CI·인증서·Apple Silicon/Intel 지원 범위 |
| MOB01, PHOTO01 | 실제 Android·iOS, OS 백그라운드 제약, 원본 사진 corpus | 최신 앱·소스·서명 접근·iOS 구현 상태 |
| SRCH02 | 한글 정답 corpus와 안전한 HWP/HWPX/OCR 실행 | 추출기·모델 라이선스와 품질 기준 |
| UX01 | 실제 스크린리더와 키보드로 핵심 흐름 | 접근성 시험 장치와 사용자 평가 범위 |

장비가 없으면 가능한 코드·mock·격리 통합 시험까지 진행하고 필요한 실제 환경 시험을 검증 대기로 남긴다. 실제 사용자 파일, 비밀번호, MFA, 저장 풀을 회귀 시험 fixture로 사용하지 않는다.

## 릴리스 게이트

- G0: FND01 기준선과 실제 지원 범위. 계측·corpus의 잔여는 계속 추적한다.
- G1: SEC01–05, SRCH01, PERF04, STOR01 보안·정확성 시험.
- G2: PERF01–03, AUTH01, SYNC01 증분 처리·quota·팀 동기화와 측정 목표.
- G3: STOR02–04 저장소·이동·독립 복원·보존·키 복구.
- G4: CLNT01, MOB01, PHOTO01, SRCH02, UX01 실제 OS·모바일·한글 corpus.
- G5: QA01 통합 회귀와 조건을 공개한 경쟁 비교.

실패한 필수 시험, 설명되지 않은 데이터 손실·권한 누출·quota 초과 승인, 미검증 복구가 남은 기능을 정식 지원으로 표시하지 않는다. 전체 제품의 경쟁 우위는 각 기능의 직접 비교 결과가 있을 때만 기록한다.

## 변경과 증거 보존

소스, 테스트 fixture, 재현 가능한 명령, 비밀을 제거한 결과 요약을 Git에 남긴다. 실제 사용자 데이터, 비밀번호·토큰·서명 키, 운영 DB와 상세 런타임 dump는 커밋하지 않는다. 서버에서 실행한 시험과 GitHub Actions 결과를 구분한다. 배포 기록은 정확한 tested binary 또는 image digest를 참조한다.

DB 전환은 확장·backfill·shadow 비교·범위별 전환·호환 종료의 순서를 기록한다. 이전 worker가 새 세대를 잘못 완료하는 버전 혼재를 허용하지 않는다. 보안 경계를 다시 여는 구버전 rollback, 파일시스템 확장의 일반적인 역변환, 원본 삭제를 안전한 기본 복구로 취급하지 않는다.

## 기존 문서 해석

- `R206_SECURITY_HARDENING.md`, `R207_UPLOAD_HARDENING.md`의 숫자와 운영 결과는 해당 릴리스의 과거 증거다. 새 commit 검증을 대신하지 않는다.
- r207의 격리 HTTP 시험은 정확한 최적화 바이너리를 사용했다. 테스트의 offload 설정과 운영 설정 차이를 명시한 방식은 후속 기록에도 유지한다.
- `SHNAS_SYNC_DESKTOP_APP.md`는 후반 r171 정정으로 schema60 페어링 미배포 주장을 취소했다. 앞부분의 과거 배포 차단 문구를 현재 상태로 재사용하지 않는다. OS 설치·서명·업데이트는 최신 산출물로 다시 확인한다.
- `SHNAS_CURRENT_HANDOFF.md`에는 서로 다른 릴리스의 배포 방식과 오래된 상태가 함께 있다. 현재 `AGENTS.md`, 현재 런타임, 적용하려는 변경과 기존 사용자 지시를 먼저 대조한다.
- 기존 unsigned Android 후보는 운영 서명을 확인해야 정식 산출물로 표시할 수 있다. 서명 키를 새로 만들거나 교체해 기존 사용자 업데이트 경로를 깨뜨리지 않는다.

## 이번 작업 기록

### FND01 — 시작 기준과 기존 변경 통합

구현 기준은 `05a9d8f3f1c3bdc543b47b56fb22c1b02441a822`, schema73이다. 사용자가 2026-10-17에 기존 변경 전체 통합을 승인했다. r209 화면 변경 9개 파일과 버전 종속 CI 검사 수정, 동일 Rust 바이너리를 가진 Compose 이미지 통일을 통합했다.

- GitHub 반영: [2a46976](https://github.com/SeungHyeonBaek/shNAS/commit/2a469768ca410c4bc735da115511a6d0d5f78d66), `master`.
- 자동 시험: shell 자산 59/59, architecture 28/28, JavaScript/Python 구문 검사, `git diff --check` 통과.
- 바이너리 검증: r209 및 r207 이미지의 `/usr/local/bin/shnas` SHA-256이 `431d9919ba4b6461556b38a30822fafe5809706a29b57049e4c08aadb35b29a4`로 같았다.
- 기존 4개 로컬 커밋도 함께 origin/master에 반영했다. 운영 서비스 재시작이나 데이터 마이그레이션은 이 커밋에 포함하지 않았다.
- 새 구현과 회귀 시험은 분리된 작업본과 disposable 데이터로 진행한다. GitHub CI는 서버의 로컬 시험과 구분해 기록한다.
- 판정: FND01 부분. 반복 성능 baseline 및 실제 클라이언트/저장소별 지원 확인은 후속 작업이다.

### SEC01, SEC04 — 구현 범위 통합, 실제 환경 잔여

세션·목적·대상·인증수단 세대에 결합된 일회용 재인증, 등록 pending의 세션 결합, 인증 시작 예산과 challenge 상한을 구현했다. schema74는 기존 pending을 폐기하고 새 증명 테이블을 확장한다. 웹·Android 호출과 실제 HTTP 회귀를 연결했으며 지원 OS의 패스키·신뢰한 IdP의 외부 재인증·부하 수용 기준은 남아 있다. 정확한 통합 시험 결과는 [r210 기록](R210_INTEGRATION.md)을 따른다.

### SEC02, SEC03 — 버전별 검사와 공개 경계 통합

검사 큐 세대·lease fencing, private 검사 사본과 고정 descriptor 공개를 구현했다. schema75는 이전 clean을 strict 공개 근거로 재사용하지 않는다. mutable 원본 제거 대신 감염 증거 사본을 보존하는 정책으로 경합에 의한 다른 파일 삭제를 방지한다. 실제 worker와 격리된 INSTREAM 프로토콜 fixture로 공개 흐름을 검증하며, mock의 성공을 실제 악성코드 탐지 품질로 표시하지 않는다. 압축·편집·미디어 후속 요청도 현재 scope와 예약 경로 규칙을 재검사한다.

### SEC05, PERF04 — 제한 실행기와 파일 전송 판정 통합

공통 파서 실행 제한과 descriptor 기반 HTTP 조건·Range 판정을 구현했다. 변환 서비스는 LibreOfficeKit C adapter와 같은 sandbox의 시작 검사를 사용한다. Oracle ARM의 실제 Landlock/seccomp·FFmpeg·문서 변환 결과는 [r210 기록](R210_INTEGRATION.md)에 바이너리 해시와 함께 남긴다. 조건부 요청은 동일 앱 판정기를 사용하며 실제 nginx를 포함한 모든 경로의 수용 기준은 별도로 남아 있다.

새 `Dockerfile.docrender` 패키지는 검토한 입력 7개의 해시를 확인해 111.505초에 빌드했다. 이미지 ID는 `sha256:2aa72f071bf30e4cbc0e1d5125314163026b1f9161e7316da20d9c758a8964f2`이며, 포함된 ARM 후보 SHA-256은 `1324c9ddebabcbd123a4ebe56984e7645918e3b7b4b592e9fc5849f3d5b78067`이다. 패키지 준비 검사의 정상 종료0·잘못된 secret 거절 종료1을 1.468초에 확인했고, 실제 합성 문서 변환 계약 9/9는 3.222초에 통과했다. 읽기 전용 root·network none·UID1000·capabilities 제거·CPU2·메모리2GiB·tmpfs768MiB 조건과 전체 결과는 [새 패키지 근거](evidence/r210-renderer-package-20261017.json)에 있다. 이는 이전 OS sandbox/FFmpeg 시험과 별개이며 전체 문서 품질·혼합 부하·운영 적용을 완료한 결과로 바꾸지 않는다.

### PERF01, SYNC01 — 실제 규모 실패 보존과 카탈로그/TEMP 보완

첫 실제 백만 파일 시도는 10만 항목 단일 폴더의 최초 요청이 120초를 넘어서 중단됐다. [실패 근거](evidence/r210-catalog-million-attempt1-20261017.json)를 보존했다. 매 변경 행마다 전체 rename 후보를 세던 경로를 한 번의 identity별 집계로 바꾸고, 기존 home ID 조회 인덱스를 사용하며, 전체 대조 뒤 SQLite 연결을 종료해 TEMP 파일을 해제한다. 유일한 rename과 모호한 hardlink의 ID 계약은 회귀 시험으로 유지한다.

두 번째 실제 시험도 **실패**로 보존한다. ARM debug 후보 `1324c9ddebabcbd123a4ebe56984e7645918e3b7b4b592e9fc5849f3d5b78067`에서 파일100만 개를 만들었으며, 10만 항목 단일 폴더의 최초 응답은 **100.705984초**의 한 표본이다. 이후 production worker의 초기 대조·전체 sync 준비는 **3,600.677751초** 안에 끝나지 않아 제한으로 중단됐고 반복 workload는 **0개**다. 따라서 실제 규모의 첫 페이지·후속 cursor·무변경 sync p50/p95/p99나 지연 합격 결과가 없다. [실패 원본](evidence/r210-catalog-million-attempt2-20261017.json)은 실행한 이전 후보의 결과이며 아래 최신 TEMP 배치·main cache 변경을 포함하지 않는다. 원본의 private 디렉터리 보존 상태를 수정하지 않고, 소유 프로세스 부재를 확인한 뒤 수행한 제거는 [후속 정리 근거](evidence/r210-catalog-million-attempt2-cleanup-20261017.json)로 분리했다.

새 계측은 소유한 서버/작업자의 SQLite 임시 FD만 관측하며, 삭제됐지만 열린 파일·중복 FD·PID 재사용을 처리한다. apparent/allocated bytes, 현재값·관측 최대값, 상한·표본 누락·계측 비용을 분리한다. 실제 SQLite 계측 3/3과 새 후보의 1,200파일·12 workload·192/192 HTTP 요청이 통과했다. 준비 중 worker의 실제 TEMP spill과 구간 종료 후 현재 사용량0을 관측했으며, 작은 시험의 규모·latency 합격 자격은 false다. [실행 근거](evidence/r210-catalog-temp-smoke-20261017.json)와 [측정 한계](CATALOG_BENCHMARK.md)를 함께 따른다.

별도의 [Docker TEMP 볼륨 시험](evidence/r210-catalog-temp-docker-20261017.json)은 NAS 데이터 없이 UID1000·읽기 전용 root·32MiB tmpfs 조건의 새 디스크 볼륨에 40MiB를 기록했고 4.194초에 완료했다. 기존 이미지 태그는 `shnas-rust:all-features-20261012-r209-clean-ui`지만 그 실행물의 실제 보고 값은 `r206-security`/schema73/source `578329b8da4112db36df8a87e9b23c23cd0d1c06`이었다. 별도로 고정한 새 ARM 후보만 r210/schema83을 보고했고 소유 볼륨은 제거했다. 이 볼륨 확인과 별도 변환기 패키지 시험을 Docker 백만 파일 실행으로 표시하지 않는다. 실제 규모의 후속 반복 측정과 혼합 부하·경쟁 비교는 계속 남아 있다.

### STOR01, STOR02, STOR03 — 실제 Btrfs와 이동 거절·취소

이 native·이동 시험 당시 Oracle 후보는 `r210-integration`/schema83/source `candidate-dcdaa60e-deltaf89b7d4b`, SHA-256 `1324c9ddebabcbd123a4ebe56984e7645918e3b7b4b592e9fc5849f3d5b78067`이다. Linux `6.17.0-1019-oracle`, aarch64, btrfs-progs6.6.3에서 새 1GiB 일반 파일과 private mount namespace만 사용했다. [정확한 빌드·실행 근거](evidence/r210-native-move-final-20261017.json)에 운영 미적용과 정리 결과를 포함했다. 이 결과를 아래의 후속 `fb749d93` ARM 빌드에서 다시 실행한 native 시험으로 표시하지 않는다.

- STOR02 하위 시험: native API/작업자 15/15 통과, 70.906초, 종료0. snapshot·clone/restore-clone·send/receive의 해시/mode/읽기 전용 상태, 현재 관리자 철회, root 정책 변경, 중첩 subvolume와 손상 stream 거절, 실제 kernel EDQUOT를 확인했다. quota 속성 설정 응답의 `write_limit_tested: false`를 실제 독립 쓰기 시험과 구분한다.
- STOR03 하위 시험: 보호 경계5개 확인, 23.58초. 실제 copy는 private 상태로 성공했고 이후 원본 쓰기는 보존됐다. `ro=true`에서 dirty 공유 mmap은 거절됐지만 기존 FD는 쓰기가 가능했다. `quiesce`는 `namespace-move-existing-fd-write-not-denied`로 실패해 `frozen`에 남았고, 새 승인으로 실행한 `cancel`은 `cancelled`로 성공하며 원본과 복사본을 보존했다.
- STOR03 판정: **`admission_guard_verified: true`, `move_verified: false`, `passed: false`, 종료2**. 현재 Oracle 커널에서 실제 이동을 지원 완료로 표시하지 않는다. 성공적인 commit/activation과 그 후 재시작·재부팅, ZFS, 다른 풀·암호화·SMB remap은 이 실행에서 검증하지 않았다.
- 다음 수용 기준: 지원 커널/backend의 실제 전체 이동·중단 복구, ZFS와 장치 장애·전원 차단·키 복구, 앱 DB 시점과 독립 백업. 세 과제의 전체 판정은 모두 부분이다.

### QA01 — 최신 통합 시험의 소스별 범위

직전 전체 Rust 실행은 **894개 중 892 통과·0 실패·환경 전용 2개 제외**였다. 소스 불변과 후보 `b3baa8d4675cd17bca635ca6d1792f474a86ea15327d3eb36b587d77a511c0de`의 해시는 [전체 코어 근거](evidence/r210-core-final-20261017.json)에 있다. 이 실행은 마지막 이동 HTTP409·SQLite TEMP 수명 보완 전 소스다.

배치 변경 전 후속 로컬 소스는 **895개 전체 시험 컴파일과 일반 빌드 성공**, 관련 실행 **64/64 통과**다. 64개는 catalog36·namespace_move27·SQLite TEMP 수명1이며, 변조된 준비 객체·정상 접수·재사용의 HTTP 응답과 내구 작업/이동/증명 상태도 확인했다. 해당 일반 후보는 `004e16f2d9ec87608fbb15dfd190d9393dafec478d1ba470483e33264987fe9c`다. architecture 검사도 통과했고 직접 DB open은 **426/상한431**로 기존 상한을 유지했다. 이 [이전 로컬 선택 시험](evidence/r210-move-temp-local-20261017.json)과 아래 GitHub의 전체 실행은 별도 근거로 기록한다.

그 뒤 GitHub의 정확한 `082fc41ea6ae06bfaacf4684c516bc079a8fd959` Rust 전체 단계는 **895개 중 893 통과·0 실패·2 제외**, 254.45초로 완료됐다. 별도 권한의 소유권 복원도 두 번 각각 1/1로 통과했다. [원본 로그와 CI 단계 상태](evidence/r210-github-initial-ci-20261017.json)에 이 완료된 실행을 보존한다. 후속 스타일 commit의 Rust 소스는 동일하다. 이 결과는 실제 전체 Rust 실행이며, 이후 일반 빌드 중 취소된 workflow 전체의 성공을 뜻하지 않는다.

후속 스타일 검증은 실제 CSS22개에 대한 계약4/4·계약 회귀17/17·페이지 처리6/6·자산67/67로 통과했다. [외관 CI 39046838239](https://github.com/SeungHyeonBaek/shNAS/actions/runs/39046838239)는 `a8b078d`에서 성공했고, [Android CI 39045935370](https://github.com/SeungHyeonBaek/shNAS/actions/runs/39045935370)는 `082fc41`에서 실제 build 1분26초로 성공했다. 후속 스타일 commit에서도 Android tree는 동일하다.

앞선 [핵심 CI 39046838217](https://github.com/SeungHyeonBaek/shNAS/actions/runs/39046838217)는 정확한 `a8b078db6e759ececc0b9447a93417c37555302e`에서 **전체 workflow 성공**이다. 전체 Rust 시험은 **893 통과·0 실패·2 제외, 207.61초**였으며, 별도 privileged 소유권 복원 단계도 두 시험을 각각 1/1로 통과했다. 복원 두 시험은 일반 suite의 제외 항목과 다르다. 제외된 항목은 실제 FFmpeg 변환과 Landlock 커널 검증이며 해당 환경의 별도 실행 근거를 유지한다. 일반 빌드·HTTP·웹 계약·공식 CLI 71개·실제 서버/CLI 연동을 포함한 후속 단계도 성공했다. [원본 단계와 로그 근거](evidence/r210-github-success-a8b078d-20261017.json)에 성공 범위를 고정했다. 이전 `082fc41`의 취소된 workflow와 결과를 합산하지 않으며, 이후 TEMP 배치 변경은 이 CI의 검증 대상이 아니다.

추가 TEMP 전용 DEFERRED 배치의 로컬 전체 실행은 **899개 중 897 통과·0 실패·환경 전용2개 제외**, 145.39초다. 실제 디스크 TEMP와 동시 main writer·IMMEDIATE 거절 대조, SQL 단위 회전, 오류/중단 정리, 변경 세대·서명된 root 전환 뒤 게시 거절을 포함한 stage6개가 통과했다. 98개 Rust/Cargo 입력과 시험 바이너리의 불변, 컴파일71초, architecture426/431을 [전체 실행 근거](evidence/r210-catalog-batch-local-20261017.json)에 기록했다. 일반 빌드 직전 추가 main cache 후보 검토로 인계했으므로 뒤의 cache 변경이나 HTTP 결과를 이 전체 실행에 포함하지 않는다.

최신 `fb749d93`의 TEMP 배치·main cache 후보는 **900개 전체 컴파일 성공**, **관련42/42 통과**, **일반 빌드42.413초**다. catalog 선택40개와 실제 SQLite 수명/cache 격리2개로 추가 위험을 확인했다. 같은 일반 실행물 **`e592bcda67f9d62a5c4f191ba3074dcf035a0594392192ef4d6756b360bd59a5`**로 수행한 파일1,200개·12 workload·192/192 HTTP도 모두 통과했다. catalog/sync 각1,200개, 재시작 뒤 원래 cursor 유지, 무변경 sync 전수 스캔0, 소유 프로세스·데이터 정리를 확인했다. [최신 로컬 통합 근거](evidence/r210-catalog-cache-local-20261017.json)와 [원본 작은 HTTP 시험](evidence/r210-catalog-cache-smoke-20261017.json)에 기록했으며, 실제 규모·지연 목표 자격은 false로 유지한다. 같은 소스의 전체900개 실행은 로컬에서 수행했다고 표시하지 않는다.

최종 소스의 전체 실행은 [핵심 CI 39050127121](https://github.com/SeungHyeonBaek/shNAS/actions/runs/39050127121)에서 완료했다. 정확한 `fb749d93f6ce810ee097488b5516aed5b04dc713`에서 **900개 중 898 통과·0 실패·환경 전용2개 제외, 209.84초**, 별도 privileged 소유권 복원 두 시험 각각 **1/1**, 공식 CLI **71/71**과 나머지 후속 단계가 통과해 **전체 workflow가 성공**했다. 제외 항목은 FFmpeg와 Landlock이며 소유권 복원 두 시험과 다르다. [원본 단계 상태와 로그](evidence/r210-github-success-fb749d9-20261017.json)로 확인하며 앞선899 로컬 실행과 합산하지 않는다.

같은 Git 소스와 Rust/Cargo 입력98개가 일치하고 빌드 중 바뀌지 않은 새 Oracle ARM debug 후보는 **`4f3cf5c1e2326f1c0d8e1118d4b244c4e473fddf24d07129d5dc4cb7c02eec32`**다. [103.173064초 빌드](evidence/r210-arm-fb749d9-build-20261017.json) 뒤 runtime의 전체 `fb749d93` source revision·`r210-integration`·schema83·SQLite3.53.2를 확인했다. 동일 실행물의 [44.624356초 시험](evidence/r210-catalog-fb749d9-arm-smoke-run-20261017.json)은 실제 파일1,200개·12 workload·192/192 HTTP를 통과했고, catalog/sync 각각1,200개·무변경 sync 요청의 서버 전수 스캔0·소유 프로세스와 데이터 정리를 확인했다. [원본 결과](evidence/r210-catalog-fb749d9-arm-smoke-20261017.json)의 실제 규모·지연 목표 자격은 false다. 이 작은 ARM 검증을 이전 `1324c9dd…`의 백만 파일 준비 실패나 Btrfs·이동 시험 결과와 합치지 않는다.

TEMP 묶음은 파일 수가 아닌 최대1,024 SQL 단위로 회전하며4MiB 추정 입력과250ms는 작업 사이의 확인값이다. 16MiB main 페이지 캐시는 종료되는 전수 대조 연결에만 요청하는 값으로, 총 RSS 강제 상한이 아니다. 같은 연결의 TEMP·내구성 설정과 기존·새 일반 연결의 캐시 설정이 유지되는 것을 시험했다. 별도 SQLite 모델의 논리 I/O와 물리 쓰기·RSS는 [모델 근거](evidence/r210-main-cache-model-20261017.json)의 한계 안에서 해석하며 백만 파일 개선률로 환산하지 않는다.

PERF01에는 대형 게시와 임대 유지의 검증이 남아 있다. [큐에서 받은 full-reconcile](../rust/src/catalog.rs)은 **120초** 임대를 쓰고 최종 main 트랜잭션 끝에서 만료를 재검사하지만, 그 긴 게시 트랜잭션 안에서 임대를 갱신하지 않는다. 게시가 남은 임대 시간을 넘으면 rollback될 수 있으며 TEMP 배치·cache 수정으로 이 위험까지 해결한 것은 아니다. `lease=None`으로 시작한 초기 전수 대조에는 이 큐 임대 제한이 적용되지 않는다. 이후 queued 대조는 별도 경로로 확인해야 하며, 해당 위험을 초기 scan의 실패 원인으로 사용하지 않는다.

PERF01·PERF02·PERF03·SYNC01에는 작업 진행성의 미해결 조건도 있다. [run_catalog](../rust/src/workers.rs)는 catalog 복구와 최대256개 sync 반영 뒤 quota 관측의 `spawn_blocking` 완료를 await하므로 긴 관측이 다음 catalog 복구·sync 묶음을 막는다. [용량 관측](../rust/src/files.rs)의 임대는 catalog와 다른 **300초**다. heartbeat 실패는 `lease_lost` flag에만 기록하고 scope와 해당 home의 vault 순회가 끝난 뒤 확인하므로 게시가 불가능해진 관측도 순회를 계속할 수 있다. 관측 중 취소·임대 상실의 응답 시간과 혼합 부하 공정성은 아직 합격 처리하지 않는다.

[watcher의 healthy](../rust/src/catalog_watcher.rs)는 감시 등록 상태이며 catalog가 정리됐다는 뜻이 아니다. [sync project_pending](../rust/src/sync_feed.rs)은 `full_required=0`인 namespace만 선택한다. 초기 준비 완료에는 `dirty=0`·완료된 scan·남은 projection 없음도 필요하므로 watcher 건강 표시만으로 동기화 준비를 선언하지 않는다. [실행 중 별도 관측](evidence/r210-catalog-worker-observations-20261017.json)의 `D / __wait_on_buffer`는 실제 Rust 호출 스택이나 특정 장치·파일시스템 원인을 확정하지 않는다. 코드상 병목과 관측한 상태를 구분하고 자세한 범위·남은 규모 gate는 [벤치마크 기록](CATALOG_BENCHMARK.md)에 유지한다.

`fb749d93` 소스의 GitHub 핵심 CI 전체 성공, 로컬 선택·HTTP와 새 ARM 빌드·작은 HTTP 검증, `master` 소스 통합을 각각 기록했다. Btrfs·이동 보호와 변환기 패키지는 명시한 이전 후보의 결과다. 이전 후보의 두 번째 백만 파일 시험은 준비 제한 실패로 보존했고 최신 변경의 실제 규모 합격은 미검증이다. 후속 근거 문서를 같은 브랜치에 보존하되 모든 과제의 합격이나 DSM/TrueNAS 전체 우위, 운영 배포를 선언하지 않는다.
