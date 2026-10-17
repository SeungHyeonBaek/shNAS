# 현재 권한과 사용자 파일 경로의 공통 경계

개선계획 AUTH01의 서버 코드 계약과 검증 범위를 기록한다. 웹 파일 API, WebDAV, 동기화 자격과 검색은 현재 사용자 상태 및 namespace 권한을 같은 기준으로 판단해야 한다. 이 문서에서 namespace는 개인 `home`, 공용 `shared`, 특정 팀의 `team:<id>`를 뜻한다.

## 현재 권한의 판단

`auth::scope_root_checked`는 전달받은 `SessionUser`의 문자열만 신뢰하지 않는다. 같은 DB 연결에서 사용자가 활성 상태인지, 비밀번호 변경이 필수인지, session epoch가 일치하는지, 현재 guest 여부가 일치하는지 확인한다. guest는 DB의 `guest_access=1`일 때 `shared`에만 접근한다. 테스트용 Config에서 guest를 일괄 활성화하지 않는다.

| 영역 | 읽기 허용 | 쓰기 허용 |
|---|---|---|
| `home` | 현재 사용자의 개인 영역 | 현재 사용자의 개인 영역 |
| `shared` | 현재 활성 계정, 또는 명시적으로 허용된 guest | namespace 허용 뒤 기존 파일 소유권 정책을 추가 적용 |
| `team:<id>` | 팀 생성자, 현재 사용자·그룹의 read/write/manage grant | 팀 생성자, 현재 사용자·그룹의 write/manage grant |
| `home:<다른 사용자 ID>` | 현재 DB의 관리자 역할 필요 | 현재 DB의 관리자 역할 필요 |

팀에서는 관리자라는 이유만으로 생성자·grant 검사를 생략하지 않는다. 그룹 탈퇴, grant 삭제와 write→read 변경은 이후 경계 검사에 반영된다. `scope_write_root`와 `mutations::require_scope_write`는 같은 함수를 쓰기 모드로 호출한다. 기존 `home:<id>` 관리자 별칭은 동기화 토큰으로 발급할 수 없다.

이 함수는 로그인 세션을 생성하거나 인증 강도를 승격하지 않는다. 원본 세션·동기화 토큰·DAV 앱 자격의 유효성은 각 인증 계층에서 확인하고, 공통 함수는 현재 principal과 권한을 다시 검사한다. 공개 링크·티켓처럼 세션을 직접 쓰지 않는 위임 접근도 같은 현재 계정 기준을 사용할 수 있다.

## 사용자 경로와 내부 저장 경로

`paths::user_path`는 기존 안전 경로 정규화에 사용자용 namespace 예약 규칙을 추가한다. HTTP 입력을 해석한 경로와 정규화한 실제 조상 경로를 모두 확인하므로 URL 인코딩이나 namespace 내부의 심볼릭 링크 별칭으로 내부 트리를 직접 열 수 없다.

namespace의 첫 경로 요소에서 다음 이름을 예약한다.

- `.trash`, `.versions`, `.uploads`
- `.thumbs`, `.previews`
- `.shnas-sync-state`, `.zfs`

`.env`, `.gitignore`와 일반 dot 파일을 일괄 차단하지 않는다. 웹·DAV 사용자 경로에서 `project/.uploads`처럼 namespace 루트 아래의 일반 사용자 폴더 이름도 허용한다. 내부 임시 파일의 기존 형식인 `.<이름>.<32자리 hex>.part`, 같은 형식의 `.copy`, `.dav-<22자리 base64url>`은 위치에 관계없이 예약한다.

파일 목록과 전송 대상을 찾을 때 `user_path`를 사용한다. 사용자 변경 명령의 입력 경로도 같은 함수를 통과한다. 휴지통과 버전의 전용 API는 소유한 DB 행과 opaque ID로 내부 저장소를 찾는 기존 경로를 유지한다. 복원 대상에는 `user_path`를 적용하고, capture/restore/purge 함수에서 현재 쓰기 권한을 검사한다. 소유한 과거 버전이 있어도 팀 쓰기 권한을 잃은 사용자가 파일을 다시 게시할 수 없다.

문서·미리보기·압축 파일도 같은 사용자 경로 경계를 통과한다. 압축 목록과 member 읽기, 선택 파일의 ZIP 묶음, 압축 해제에서 내부 경로를 직접 지정할 수 없다. 폴더를 재귀적으로 묶을 때도 같은 예약 규칙으로 관리 파일을 제외하며 `.env`나 `project/.uploads`의 일반 사용자 파일은 포함한다. 유효한 ZIP이라는 이유로 내부 업로드 바이트가 다시 공개되는 우회를 막기 위한 검사다.

텍스트·한글·Office 세션의 최초 입력뿐 아니라 서명된 편집 grant로 내용을 읽고 저장하는 후속 요청도 현재 namespace와 사용자 경로를 다시 검사한다. 이미 발급한 grant가 내부 경로 접근 권한을 만들어 주지 않는다. 내부 staging과 불변 공개 artifact는 각 전용 식별자·권한 검사 경로를 유지한다.

미디어 index는 파일 형식 검사와 해시 읽기 전에 사용자 경로를 검사한다. 미디어 파생 작업의 입력은 큐 등록 시와 실제 worker 실행 시 확인하며, NAS 루트 상대 경로로 저장된 기존 payload도 현재 허용된 namespace 상대 경로로 다시 해석한다. 완료된 파생 파일의 조회도 현재 namespace 권한과 원본 경로를 확인한다. index나 cached artifact가 과거 권한을 유지하는 별도 공개 경로가 되지 않도록 하는 계약이다.

파일시스템 전체를 사용자 권한의 커널 객체로 바꾼 것은 아니다. 웹 프로세스 밖의 모든 writer까지 동일하게 제어하려면 아래 SMB 사용자 매핑과 파일시스템 권한 모델이 추가로 필요하다.

## WebDAV 동작

DAV 사용자 복원은 DB의 실제 session epoch를 사용한다. 인증 캐시에 보관한 비밀번호 검증 결과는 현재 기본 비밀번호·활성 앱 비밀번호·epoch의 HMAC 지문과 함께 관리한다. DB 변경을 확인한 뒤 옛 앱 비밀번호나 이전 비밀번호의 캐시 항목을 다시 사용하지 않는다. 앱 비밀번호를 철회하면 기존 캐시 TTL이 끝날 때까지 기다리지 않고 다음 인증을 거절한다.

DAV 경로와 PROPFIND는 웹과 같은 예약 목록을 적용한다. HEAD, Range, 조건부 GET은 공통 `http_file` 응답 경로를 사용한다. 일반 전체 파일 GET의 기존 내부 프록시 전송은 유지한다.

PUT은 namespace의 `.uploads` 안에 임시 파일을 저장한다. request body를 받는 동안 grant가 바뀔 수 있으므로 게시 직전에 현재 쓰기 권한과 사용자 경로를 다시 확인한다. 업로드 task가 취소되거나 body 수신이 실패하면 RAII 정리 객체가 임시 파일과 quota 예약을 해제한다. 기존 파일을 덮어쓰기 전에 취소되면 기존 바이트를 보존한다.

현재 기본 비밀번호로 DAV에 로그인하는 기존 정책은 별도 결정 없이 제거하지 않았다. HTTP MFA와 동등한 인증 강도를 모든 DAV 클라이언트에 제공한다고 표현하지 않는다. MFA 계정의 DAV 앱 비밀번호 전용 정책, 관리자의 자격 만료 기준, 오래된 클라이언트 전환은 후속 호환성 결정에 포함한다.

## Samba의 실제 현재 경계

현재 Compose는 SMB의 `shared` export 하나에 별도 `shnasadmin` 계정을 허용하고, 파일 I/O를 `shnasfs`/`shnas`의 공통 UID/GID로 수행한다. 이번 소스 변경은 NAS 전체 루트를 컨테이너에 제공하던 mount를 `${NAS_DATA_ROOT}/shared:/shares/shared`로 줄인다. 개인 홈, 팀 트리와 NAS 시스템 상태는 이 mount에 포함하지 않는다.

Samba의 `veto files`에는 위 일곱 내부 이름과 기존 시스템 DB 이름, 임시 파일 모양을 명시한다. `delete veto files=no`, `follow symlinks=no`, `wide links=no`도 명시한다. 일반 dot 파일에는 기존 hidden 표시만 적용한다. Samba 공식 설명에 따르면 veto는 해당 파일의 SMB 접근을 막고, veto된 자식의 삭제 정책은 `delete veto files`로 제어된다. [Samba smb.conf 문서](https://www.samba.org/samba/docs/current/man-html/smb.conf.5.html)

Samba의 basename wildcard는 웹의 namespace 루트 검사와 동일한 언어가 아니다. SMB는 하위 폴더의 같은 예약 이름도 숨기며, 32문자 임시 파일 마스크는 hex 여부까지 구별하지 않는다. 이 제한을 사용자별 ACL 통합으로 해석하지 않는다.

**현재 SMB는 별도 공용 영역 관리 채널이다.** shNAS 사용자·팀별 POSIX/SMB 권한의 일치는 아직 지원하지 않는다. 공통 UID로 쓰는 계정을 개별 웹 사용자로 감사 기록에 귀속할 수 없으며, app DB에만 있는 shared 파일 소유권이나 quota 예약을 Samba가 직접 평가하지 않는다.

개별 사용자 SMB를 추가할 때 필요한 구현 계약은 다음과 같다.

1. shNAS 사용자 ID와 안정적인 POSIX UID/GID 및 Samba SID의 영속 매핑. 사용자명 변경이나 재생성 시 기존 파일의 소유권이 다른 계정으로 넘어가지 않아야 한다.
2. 그룹·팀 grant를 파일시스템 ACL에 적용하는 단일 변경 경로, 변경 세대, 실패 시 되돌리기 또는 읽기 제한. 부분 적용 중 권한 확대를 허용하지 않아야 한다.
3. 토큰·계정 비활성화에 대응하는 Samba 세션·열린 파일 handle의 철회 정책과 실제 SMB 회귀 시험.
4. SMB 쓰기에도 적용되는 파일시스템 quota, 버전·검색·악성 파일 검사에 전달할 변경 감지, writer 출처와 소유자 귀속.
5. 기존 공용 파일의 소유권 이행과 잘못된 ACL 복구를 시험한 뒤 개인 홈·팀 export를 활성화.

이 변경에는 실제 SMB 재시작, 사용자 데이터 이동, 소유권 변경이 포함되지 않는다.

## 검증과 한계

검증 명령:

```bash
cargo test --manifest-path rust/Cargo.toml webdav:: -- --test-threads=1
cargo test --manifest-path rust/Cargo.toml mutations::authorization_tests -- --test-threads=1
cargo test --manifest-path rust/Cargo.toml comments::tests::comment_thread_mentions_read_state_permissions_and_rename_are_consistent -- --test-threads=1
python3 scripts/r211_smb_policy.py
python3 scripts/r210_security_http.py --binary /path/to/test/shnas --web web --output artifacts/r210-security-http.json
```

확인한 결과는 WebDAV 35/35, 수정된 comments fixture 1/1, 버전·휴지통 변경 2/2, Samba 정적 정책 11/11이다. WebDAV 시험은 namespace 내부 경로·인코딩·별칭 거절, 일반 dot 파일 허용, 그룹 grant 강등·철회, PUT 수신 중 권한 철회, PUT 취소 시 임시 파일·quota 정리, 앱 자격 철회 후 캐시 거절을 포함한다. 버전·휴지통 회귀는 grant 강등 시 기존 바이트 보존과 restore/purge/capture 거절, 예약 경로 복원 및 다른 사용자의 행 사용 거절을 확인한다.

2026-10-17의 `r210-integration`/schema83 실제 HTTP fixture는 **16/16**을 통과했다. 이 중 AUTH01 6그룹은 모든 루트 예약 이름, URL 이중 해석, 내부 폴더를 가리키는 symlink 별칭의 다운로드·압축 목록·member·묶음·추출·편집 차단, 미디어 index·작업 큐 등록 차단을 확인한다. 일반 사용자 dot 파일과 `project/.uploads`는 압축·편집·미디어에서 정상 동작하며 루트 전체 ZIP에는 관리 바이트가 포함되지 않았다. 미디어 양성 대조는 실제 PNG의 index·Range 읽기·큐 입장에 한정하고 renderer 출력 검증으로 세지 않는다. 나머지 10개는 인증수단 변경과 패스키 요청 제한 회귀다. 바이너리 SHA-256 `7aee75fe19cca763266be15cf03ad1834403cb1685f630f77216a295a3fb115b`와 전체 항목은 [r210-security-http-20261017.json](evidence/r210-security-http-20261017.json)에 있다.

Compose YAML은 파싱했다. 로컬 환경에 Docker와 `testparm`이 없어 실제 Compose 환경변수 해석 및 Samba daemon/wire 시험은 수행하지 않았다. `r211_smb_policy.py`는 소스 export·mount·veto·계정 경계의 정적 회귀이며 실제 SMB 접근 시험을 대체하지 않는다.
