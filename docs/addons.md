# 로컬 애드온 만들기

**한국어** · [English](addons.en.md)

로컬 애드온은 앱 센터에 직접 추가하는 Docker 앱입니다. 등록한 NAS에만 존재하며 shnas.cloud나 다른 NAS로 전송되지 않습니다.

## 1. 매니페스트 작성

파일 이름은 `<id>.shnas.json`을 권장합니다. 예시: [examples/addons/hello-whoami.shnas.json](examples/addons/hello-whoami.shnas.json)

| 필드 | 필수 | 규칙 |
| --- | --- | --- |
| `v` | 예 | 항상 `1` |
| `id` | 예 | 소문자로 시작, `a-z0-9-`, 2–32자. 공식 앱 id와 겹치면 안 됩니다 |
| `name` | 예 | 표시 이름, 80자 이하 |
| `version` | 예 | `1.2.3` 형식. 다시 등록할 때는 이전보다 커야 합니다 |
| `summary` | 예 | 한 줄 설명, 400자 이하 |
| `category` | 예 | `media`, `productivity`, `knowledge`, `sharing`, `developer` 중 하나 |
| `image` | 예 | `docker.io/`, `ghcr.io/`, `docker.gitea.com/` 이미지. 태그는 쓰지 않습니다 |
| `digests` | 예 | `arm64`, `amd64` 중 하나 이상의 `sha256:...` 다이제스트 |
| `port` | 예 | 컨테이너 안에서 앱이 듣는 HTTP 포트(80–65535) |
| `user` | 예 | `uid:gid`. 둘 다 1 이상(root 금지) |
| `memory_mb` | 예 | 64–4096 |
| `cpu` | 예 | 0.1–2 |
| `volumes` | 아니요 | 이름 → 컨테이너 경로. 최대 4개. `/data`, `/config`, `/app/data`, `/home/app/`, `/var/lib/`, `/var/opt/`, `/opt/data/` 아래만 허용 |
| `env` | 아니요 | 환경 변수, 최대 32개. 줄바꿈 금지 |
| `homepage`, `docs` | 아니요 | `https://` 주소 |
| `release_notes` | 아니요 | 4000자 이하 |

`privileged`, `command`, 호스트 경로 마운트, 포트 공개처럼 위 표에 없는 필드는 모두 거부됩니다.

아키텍처별 다이제스트는 다음 명령의 `manifests[].digest`에서 확인합니다.

```sh
docker manifest inspect docker.io/traefik/whoami:v1.10.3
```

## 2. 검사

```sh
python3 scripts/app_center.py --check-manifest my-app.shnas.json
```

## 3. 등록

관리자 계정으로 **앱 센터 → 애드온 가져오기**에서 파일을 고르거나 JSON을 붙여 넣습니다. 미리보기에서 바뀌는 항목을 확인한 뒤 등록합니다. 등록만으로는 설치되지 않으며, 앱 카드에서 설치를 눌러야 합니다.

## 4. 업데이트

`version`을 올리고 이미지 다이제스트를 바꾼 매니페스트를 다시 가져온 뒤, 앱 카드에서 업데이트를 누릅니다. 데이터 보존을 위해 `volumes`와 `user`는 바꿀 수 없습니다. 바꿔야 하면 새 `id`로 등록하세요.

앱 센터의 **매니페스트 내보내기**로 현재 등록된 매니페스트를 받을 수 있습니다.

## 실행 환경

애드온은 공식 앱과 같은 방식으로 실행됩니다. 읽기 전용 루트 파일시스템, 모든 권한(capability) 제거, 메모리·CPU 제한이 적용되고 인터넷은 기본으로 막혀 있습니다. 앱 화면은 shNAS 로그인을 거친 사용자만 열 수 있습니다.

한 NAS에 등록할 수 있는 애드온은 최대 20개입니다.

## 권한 확인

애드온 가져오기 미리보기와 설치·업데이트 계획 화면에는 앱이 받는 권한 목록이 표시됩니다. 같은 내용이 API 응답의 `permissions` 필드에 들어 있고, 계획 해시에 포함되므로 확인한 뒤에 권한이 바뀌면 실행이 거부됩니다.

| 항목 | 값 |
| --- | --- |
| `network` | `none`(기본) 또는 `internet`. 내부망(LAN) 주소는 항상 차단됩니다. |
| `exposure` | 호스트 포트를 열지 않고 인증 게이트웨이나 서버 내부 주소로만 접속합니다. |
| `volumes` | 앱 전용 데이터 경로와 접근 방식(rw). 다른 앱·사용자 폴더는 연결되지 않습니다. |
| `library` | 허용한 경우에만 앱 전용 미디어 폴더를 읽기 전용으로 연결합니다. |
| `rootfs`, `capabilities`, `user` | 읽기 전용 루트, 커널 권한 0개, 실행 사용자 uid:gid. |
| `env_count`, `generated_secret` | 환경 변수 개수와 초기 비밀번호 자동 생성 여부. 값은 표시하지 않습니다. |

목록의 점은 주의(주황, 인터넷 허용·쓰기 가능 루트), 안전(초록), 정보(빈 원) 순으로 구분합니다.

