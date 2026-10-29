# Namespace를 하나로 제한하는 동기화 자격

개선계획 SYNC01의 자격 발급·등록 승인·철회 계약이다. 서버 feed 및 전송 프로토콜은 별도 v2 구현과 연결하며, 이 문서는 토큰 권한의 범위를 다룬다.

## v1 호환과 v2 발급

기존 `st1.<id>.<secret>` 토큰은 계속 개인 `home` 전용이다. 기존 DB 테이블의 `CHECK(scope='home')`와 v1 HMAC 입력을 유지한다. 기존 토큰을 공유 영역이나 팀으로 확대하지 않는다.

schema82의 `sync_token_scopes`는 v2 토큰마다 명시적인 namespace 하나를 저장한다. 새 토큰 형식은 `st2.<id>.<secret>`이며 HMAC은 v2 목적, scope, 토큰 ID, secret을 결합한다. `st2`를 `st1`로 바꾸거나 scope 행을 삭제·변조해도 검증에 성공하지 않는다. 토큰 원문은 발급·암호화된 등록 전달 응답에서만 반환하고 목록이나 감사 로그에는 기록하지 않는다.

| 발급 요청 | 결과 |
|---|---|
| `{v:1,name,ttl_days}` | 기존 v1 `st1` 토큰, `scope=home` |
| `{v:2,name,ttl_days,scope:"home"}` | v2 개인 영역 토큰 |
| `{v:2,name,ttl_days,scope:"shared"}` | v2 공용 영역 토큰 |
| `{v:2,name,ttl_days,scope:"team:<id>"}` | 해당 팀 한 곳의 v2 토큰 |

v2의 scope는 필수다. `home:<user>`, 여러 scope를 나열한 값, 경로가 포함된 값, 공백, 잘못된 팀 ID를 거절한다. 팀 ID는 1–64 ASCII 영숫자·`_`·`-`이다. 토큰의 수명은 1–365일, 기본 UI 값은 90일, 활성 및 전달 대기 자격을 합친 사용자당 상한은 16개다.

토큰 목록 응답은 각 항목에 실제 `scope`와 `protocol_version`을 담는다. v2 항목이 있으면 목록 응답의 `v`는 2이며, v1만 있는 목록은 1이다. 신규 웹 발급 UI는 v2와 명시적 scope를 사용하고, 기존 v1 토큰의 표시·철회와 v1 등록 승인을 계속 처리한다.

## 요청마다 현재 권한 확인

인증을 통과한 토큰은 기존처럼 `SessionUser.sid=sync-token:<id>`를 사용한다. v2의 `device_id`에는 인증 당시 scope를 함께 고정한다. 서버가 작업을 실행할 때 `sync_tokens::require_scope(config,user,scope,write)`를 호출해 다음 조건을 다시 검사한다.

- 현재 토큰 행의 소유자·폐기 여부·만료·epoch가 유효하다.
- 요청한 namespace가 토큰의 단일 scope 및 인증 때 고정한 scope와 같다.
- 사용자는 현재 활성 계정이며 비밀번호 변경 필수·guest 상태가 아니다.
- 현재 팀 사용자·그룹 grant 또는 팀 생성자 권한이 요청에 충분하다. 쓰기 요청에는 write/manage가 필요하다.

읽기 grant로 발급한 토큰이 쓰기를 할 수 있는 것은 아니다. write→read 변경, 그룹 탈퇴와 팀 grant 철회는 이후 요청과 게시 전 권한 검사에 반영한다. 서버는 권한이 없거나 다른 scope인 요청을 거절한다. 토큰으로 일반 파일 API·관리자 API·인증수단 API를 호출할 수 없도록 기존 동기화 endpoint allowlist를 유지하며, 신규 동기화 capabilities 조회만 추가한다.

재개 업로드는 호출자가 제출한 scope만 확인하지 않는다. `require_upload_scope`가 DB의 실제 업로드 세션 scope와 owner를 읽고 해당 namespace의 토큰 및 현재 쓰기 권한을 확인한다. 기존 서버 연결 이름 `require_home_upload`도 이 검사에 위임하며 st1의 home 제한은 그대로 유지한다.

계정 epoch 변경이나 인증수단 변경은 기존 동기화 자격을 무효화한다. 정상적으로 발급을 완료한 장기 토큰은 승인 당시 브라우저 세션과 별도의 자격이다. 브라우저 단일 로그아웃만으로 이미 발급된 모든 장기 토큰을 자동 삭제하지 않으며, 토큰 철회·전체 세션 epoch 변경으로 중단한다.

## 브라우저 승인 등록

기존 등록 endpoint를 유지한다.

- `POST /api/v2/sync/enroll/start`
- `GET /api/v2/sync/enroll/status?code=...`
- `POST /api/v2/sync/enroll/approve` 및 `/deny`
- `POST /api/v2/sync/enroll/poll` 및 `/ack`

v1 start는 기존 DTO를 그대로 받으며 home에 한정한다. v2 start는 `scope`가 필수다. 브라우저 status의 v2 응답은 canonical `scope`와 사람이 읽는 `scope_name`을 반환한다. 승인 화면은 기기명·코드·수명과 namespace를 함께 표시하고 `{v:2,user_code,scope}`를 보낸다. 서버 저장값과 표시된 scope가 다르면 승인하지 않는다.

승인 시 현재 활성 브라우저 세션을 확인하고, 승인된 사용자·epoch·세션 ID·버전·scope·기기명·수명·등록 만료·클라이언트 secret challenge를 HMAC seal로 결합한다. 승인 뒤 DB의 scope나 수명을 바꿔 권한을 확대할 수 없다. poll, 암호화된 토큰의 재전달, ACK 모두 이 결합과 현재 승인 세션·사용자·namespace 권한을 재검사한다.

토큰은 전달 동안 아직 비활성 상태다. 클라이언트가 OS 자격 저장소에 보관하고 ACK를 보낸 뒤 활성화한다. ACK 전 사용자가 토큰을 명시적으로 철회하면 해당 전달 상태도 denied로 전환하고 암호화된 원문을 지운다. 늦게 도착한 ACK가 철회한 토큰을 되살리지 못한다.

schema82 이전에 이미 발급 완료된 v1 토큰은 계속 동작한다. 업그레이드 전에 승인했으나 완료하지 않은 등록은 새 승인 seal이 없으므로 다시 등록해야 한다. 등록 유효기간은 600초이며 무기한 대기 상태를 유지하지 않는다.

## 공식 CLI와 웹

공식 CLI `pair`의 기본 home 등록은 v1 자격을 유지한다. 실제 동기화에서는 이 st1 자격으로 홈 v2 feed와 전송을 사용한다. `--scope shared` 또는 `--scope team:<id>`를 지정하면 v2 등록을 사용하며 다른 scope나 낮은 버전의 응답으로 자동 전환하지 않는다. start·poll·ACK 응답의 버전과 scope가 요청과 맞는지 확인한다. OS 자격 저장소 계정은 기존 서버·로컬 폴더·scope·원격 루트 identity를 사용한다. 새 클라이언트의 로컬 identity version 2 이전은 pair UUID를 유지하므로 저장된 자격의 account를 바꾸지 않는다.

```bash
shnas-sync pair --server https://nas.example --local ./shared --scope shared
shnas-sync pair --server https://nas.example --local ./team --scope team:TEAM_ID
```

CLI는 승인할 namespace를 출력하고, 공유·팀 scope에 st1 토큰이 입력되면 새 scoped 자격을 발급하라는 오류를 낸다. 서버 endpoint와 인증서를 다른 origin으로 따라가는 redirect를 허용하지 않는 기존 보안 계약을 유지한다.

OS 자격 저장소를 사용할 수 없는 환경에서는 이미 설정한 비밀 환경변수의 이름을 `--token-env`로 전달할 수 있다. 명시적인 환경변수 자격이 있으면 공식 CLI는 먼저 OS 자격 저장소를 열지 않으므로, 저장소 오류가 이 실행을 막거나 저장된 다른 토큰이 명시한 토큰을 덮어쓰지 않는다. 지정한 변수가 없거나 비어 있으면 오류를 반환한다. 토큰 값 자체를 명령행 인자로 전달하지 않는다.

```bash
shnas-sync --server https://nas.example --local ./shared --scope shared --token-env SHNAS_SYNC_TOKEN --once
```

웹은 발급·승인 화면의 세션 세대와 modal 소유권을 확인한다. 로그아웃·계정 변경·다른 창으로 전환한 후 늦게 도착한 응답이 새 화면에 토큰을 표시하거나 다른 창을 닫지 않는다. 등록 승인 POST는 화면에 표시한 scope를 고정해 전송한다. 발급 응답을 잃었을 때 중복 발급을 자동 재시도하지 않는다.

## 검증

```bash
cargo test --manifest-path rust/Cargo.toml sync_tokens:: -- --test-threads=1
cargo test --manifest-path rust/Cargo.toml sync_enrollment:: -- --test-threads=1
cargo test --manifest-path clients/sync-cli/Cargo.toml pairing::tests -- --test-threads=1
node scripts/r210_sync_ui_test.js
```

서버 자격 6/6과 등록 6/6을 schema82 통합 시험 바이너리에서 통과했다. 포함한 주요 경계는 v1 권한 확대 거절, st2의 prefix/scope 행 변조, allowlist, 현재 grant 강등·철회, epoch 변경, 승인 namespace 불일치, 승인 후 세션 폐기, 전달 후 토큰 철회와 ACK 재활성화 방지다.

웹 정적 실행 회귀 16개는 실제 production 함수를 VM과 작은 DOM adapter에서 실행한다. 실제 브라우저나 OS 자격 저장소·WebAuthn 기기 검증을 대체하지 않는다. 공식 CLI crate는 Linux에서 잠금 파일을 유지한 별도 Cargo 빌드에 성공했고, CLI 등록 2개와 공통 클라이언트 69개를 합쳐 **71/71**을 통과했다. 공통 클라이언트 시험에는 홈·공유·팀 v2 HTTP 계약, 계정 binding, v1 임시 파일 이전, checkpoint, 업로드 재개, 다운로드 교체, 이전 inode 보존, 삭제 중단 복구와 폴더 잠금이 포함된다. 실제 keyring 서비스 세션을 열거나 브라우저 승인을 이 시험에서 수행하지 않는다. [SCOPED_SYNC_PROTOCOL.md](SCOPED_SYNC_PROTOCOL.md)에 wire 형식, 완료 기준, 실제 capabilities/완료 receipt HTTP 연결 및 남은 실서버·플랫폼 gate를 기록한다.

2026-10-17에는 실제 schema83 서버와 공식 CLI의 통합 fixture **22/22**도 통과했다. 실제 CLI 24회 실행에 home·shared·team 자격 사용, 같은 계정의 st1→st2 회전, 다른 계정으로의 재연결 거절, 팀 write→read→권한 없음 변경과 토큰 철회의 다음 요청 반영을 포함한다. 자격은 환경변수의 이름으로 전달했으며 OS 자격 저장소를 모의로 성공시키지 않았다. 실행한 두 바이너리의 해시와 전체 통과 항목은 [r210-sync-http-20261017.json](evidence/r210-sync-http-20261017.json)에 있다. 이 결과는 실제 브라우저 승인·Credential Manager·keyring 서비스의 검증과 구별한다.
