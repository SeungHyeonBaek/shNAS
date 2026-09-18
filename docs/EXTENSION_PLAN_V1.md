# 서명된 확장 계획 V1

## 구현 범위

`scripts/extension_plan.py`는 운영자가 미리 신뢰한 Ed25519 공개키로 매니페스트 원문 바이트를 검증한 뒤 제한된 Compose **검토 계획만 생성**한다. 다운로드, Docker 실행, 설치, 앱 등록, 코어 연결은 하지 않는다. Synology SPK 호환 도구나 완성된 마켓플레이스가 아니다. 기존 내장 앱의 endpoint 등록은 이 별도 도구에 의해 서명이 강제되는 경로가 아니다.

필요 환경은 Linux/Python3와 cryptography의 Ed25519 지원이다. 검증은 검증된 암호 라이브러리를 사용하며 새 서명 알고리즘을 만들지 않는다.

```sh
python3 scripts/extension_plan.py manifest.json \
  --signature manifest.sig \
  --trusted-key /operator-policy/publisher-public-key.raw \
  --minimum-sequence 12 --platform linux/arm64 > review-plan.json
```

공개키는 패키지와 함께 받은 파일을 그대로 신뢰하지 않는다. 운영자의 신뢰 키·폐기 목록·최소 허용 sequence 정책을 별도 경로에서 관리해야 한다. 도구는 최소 sequence를 입력받아 비교할 뿐 전역 상태에 기록하지 않는다. 서명이 유효하다는 사실은 패키지 안전성을 증명하지 않는다.

## 입력 형식

최대 64KiB UTF-8 JSON. `manifest_version`, `core_api`, `id`, `name`, `version`, `sequence`, `expires_at`, `kind`, `capabilities`, `image`, `platforms`, `resources`, `service`만 허용한다. 이미지 이름 대신 `sha256:<digest>` 또는 `repository@sha256:<digest>`를 사용한다. `expires_at`은 Unix 초이며 현재보다 미래, 최대 366일 이내다.

`resources`: `memory_mb`, `cpu_millis`, `pids`, `tmp_mb` 정수. `service`: `port`, `uid`, `gid`, `command`, `healthcheck`. 명령/상태 검사는 인자 배열이며 매니페스트의 루트·마운트·네트워크·환경변수·설치 훅 필드는 허용하지 않는다. 중복 JSON 키·NaN·과도한 깊이·심볼릭 링크/FIFO 입력·Compose의 `$` 치환 값도 거부한다.

V1은 상태를 별도 저장하지 않는 sidecar에 한정한다. 생성 계획에는 non-root, 읽기 전용 루트, 모든 capability 제거, no-new-privileges, 메모리/CPU/PID/tmpfs/로그 상한, 전용 internal 네트워크를 지정한다. 호스트 디렉터리·Docker socket·장치·볼륨 마운트를 직접 생성하지 않는다.

## 반드시 추가 검토할 경계

실제 실행 에이전트는 이미지의 자체 VOLUME 선언·진입점·환경·서명·SBOM·취약점을 검사하고 Docker 데몬 권한을 분리해야 한다. `internal` 네트워크와 non-root가 악성 커널 공격까지 방지한다고 보장하지 않는다. 코어와의 최소 네트워크 연결, 파일별 읽기 토큰, egress 정책, 서명 키 폐기·롤백 방지 저장소, 상태 있는 앱의 데이터 이전/복원은 미구현이다. 기존 사용자 데이터를 자동으로 마운트하지 않는다.

## 앱 권한 레지스트리와 연결

QA10 앱 레지스트리는 `POST /api/v2/admin/apps/plan`으로 권한 추가·제거와 endpoint/version 변경을 미리 보여준다. 반환 `plan_id`는 단순 해시 기반 동시 변경 검출 토큰이다. 관리자/CSRF 인증을 대신하지 않으며 패키지 서명과도 다르다. `apps/install`의 `expected_plan`을 제출하면 트랜잭션 안에서 다시 검증한다. 기존 API 호환을 위해 생략은 허용되므로 모든 외부 호출이 검토 화면을 거쳐야 한다는 보장은 아니다.

앱 업데이트에서 생략된 권한/설정을 유지하고, 삭제 표식을 보존해 다음 시작의 레거시 환경설정 자동 등록을 차단한다. 새 요청마다 현재 선언/허용 권한/버전을 비교하며, 이미 시작된 전송을 소급 회수하지는 않는다. 허용된 서비스 별칭의 DNS 응답까지 고정하거나 호스트 방화벽을 설치하는 것은 이번 범위 밖이다.

검증: `python3 scripts/test_extension_plan.py`, `python3 scripts/r205_apps_http.py --binary <candidate> --web web --output apps-http.json`.

공식 암호 API: https://cryptography.io/en/latest/hazmat/primitives/asymmetric/ed25519/
공식 네트워크 속성: https://docs.docker.com/reference/compose-file/networks/

기존에 발급한 문서 링크/편집 권한과 진행 중인 변환의 안전한 종료·회수 정책은 별도 검증 대상이다. 현재 차단은 다음 앱 연결 결정과 새 편집 세션 생성에 적용된다. 설치/업데이트 API는 적용 후 활성화하며 검토 대화상자에 대상과 활성화 상태를 표시한다. 앱별 자원 계획은 전체 호스트의 합산 예약 원장을 대신하지 않는다.
