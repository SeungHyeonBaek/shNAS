# 업데이트와 릴리스 서버

새 버전을 설치하고, 잘못되면 이전 버전으로 돌아가는 방법입니다. 설치한 방법에 따라 두 길이 있습니다.

| 설치 방법 | 업데이트 | 되돌리는 것 |
| --- | --- | --- |
| 소스(`./install.sh`) | `scripts/update.py` 또는 웹의 버튼 | 이미지, 코드, 필요하면 데이터베이스 |
| 미리 만든 이미지 | `scripts/official_update.py` | 웹 서버 이미지 |

관련 코드:

| 파일 | 하는 일 |
| --- | --- |
| `scripts/update.py` | 소스 업데이트와 되돌리기 |
| `rust/src/system_update.rs`, `web/system-update-r249.js` | 웹 버튼과 상태 |
| `deploy/systemd/shnas-updater.service`, `deploy/systemd/shnas-updater.path`, `deploy/systemd/shnas-updater.timer` | 웹의 요청을 받아 실행 |
| `scripts/official_update.py` | 서명된 릴리스의 확인, 적용, 발행 |
| `scripts/release_admin.py` | 릴리스 서버 운영 |
| `scripts/version_check.py` | 버전 번호와 변경 목록이 맞는지 검사 |

## 버전

shNAS의 버전은 `rust/Cargo.toml`의 `version` 하나입니다. `/api/health`, `shnas version-info`, **관리 > shNAS 업데이트**가 모두 이 번호를 보여 줍니다. 정확히 어떤 코드인지는 `version-info`의 `source_revision`(커밋)으로 확인합니다. Android 앱과 동기화 프로그램은 따로 번호를 매깁니다.

- **가운데 번호**(2.3 → 2.4): 새 기능이나 데이터베이스 형식 변경. **끝 번호**: 고침만 있는 버전. **앞 번호**: 직접 해야 할 일이 있는 변경.
- 바뀐 내용은 [CHANGELOG.md](../../CHANGELOG.md)에 적습니다. 번호와 목록의 맨 위가 다르면 자동 검사가 막습니다.
- 데이터베이스 형식 46 이후면 중간 버전을 거치지 않고 최신으로 바로 올릴 수 있습니다. 새 형식의 데이터베이스는 이전 버전에서 열리지 않습니다. 되돌릴 때는 업데이트 직전의 사본을 씁니다.
- API는 `/api/v2` 하나입니다. 2.x 안에서는 있던 주소와 응답 항목을 없애지 않고 더하기만 합니다.

## 소스로 설치한 NAS

`scripts/setup.py`로 설치한 NAS는 `sudo python3 scripts/update.py`로 업데이트합니다. 순서는 다음과 같습니다.

```mermaid
flowchart TD
  A[새 코드 받기] --> B[켜진 채로 빌드]
  B --> C[서비스 멈춤]
  C --> D[데이터베이스와 .env 복사]
  D --> E[새 버전 시작]
  E --> F{180초 안에<br/>정상인가}
  F -->|예| G[끝]
  F -->|아니요| H[이전 이미지와 코드로 되돌림]
  H --> I{데이터베이스<br/>형식이 바뀌었나}
  I -->|예| J[복사본으로 되돌림]
  I -->|아니요| K[그대로 둠]
```

1. GitHub에서 새 버전을 받습니다. shNAS 파일을 직접 고쳤거나 따로 커밋했으면 덮어쓰지 않고 멈춥니다.
2. NAS가 켜진 채로 새 이미지를 만듭니다. 빌드가 실패하거나 `.env`에 새로 필요한 설정이 없으면 아무것도 바꾸지 않습니다.
3. shNAS를 멈추고 데이터베이스와 `.env`를 `/var/lib/shnas-updates/<날짜>/`에 복사합니다. 최근 3개를 남깁니다. `.env`에는 비밀번호와 키가 있어 root만 읽을 수 있습니다.
4. 새 버전을 켜고 `/api/health`와 작업 서비스를 확인합니다. 설치해 둔 호스트 서비스도 새로 맞춥니다.
5. 켜지지 않으면 이전 이미지와 코드로 되돌립니다. 새 버전이 데이터베이스 형식을 바꿨으면 복사해 둔 것으로 되돌리고, 바꾸지 않았으면 그사이 저장한 내용을 지키려고 그대로 둡니다.

교체 도중 전원이 꺼지면 다음에 켜질 때(또는 `update.py`를 다시 실행할 때) 이전 버전으로 되돌립니다. 진행 기록은 `/var/lib/shnas-updates/running.json`에 남습니다.

지금 쓰는 이미지에는 빌드하기 전에 `:before-update` 태그를 붙입니다. 되돌릴 때 다시 빌드하지 않고 바로 켜기 위해서입니다. 데이터베이스는 SQLite의 백업 기능으로 복사하고 온전한지 검사합니다.

| 옵션 | 뜻 |
| --- | --- |
| `--check` | 새 버전이 있는지만 봄. 아무것도 바꾸지 않음 |
| `--force` | 올리는 중인 파일이 있어도 진행 |

### 멈추는 이유

| 코드 | 뜻과 해결 |
| --- | --- |
| `local-changes` | shNAS 파일을 직접 고침. `git status`로 확인하고 되돌리거나 따로 보관 |
| `no-branch` | 브랜치가 아닌 커밋을 보고 있음. 원래 브랜치로 돌아감 |
| `offline` | GitHub에 연결하지 못함 |
| `prebuilt` | 소스로 설치한 NAS가 아님 |
| `no-space` | 빈 공간이 8GiB나 데이터베이스 크기의 두 배보다 적음 |
| `uploads-active` | 최근 2분 안에 올리던 파일이 있음 |
| `plan-changed` | 화면에서 본 버전과 지금의 새 버전이 다름. 다시 확인 |
| `build-failed` | 빌드 실패. 아무것도 바뀌지 않음 |
| `rolled-back` | 새 버전이 켜지지 않아 되돌림 |
| `busy` | 다른 업데이트가 실행 중 |

### 직접 되돌리기

자동으로 되돌아가지 않는 문제를 나중에 발견했을 때 쓰는 자료는 `/var/lib/shnas-updates/<날짜>/`에 있습니다. 데이터베이스를 옛 사본으로 바꾸면 업데이트한 뒤에 생긴 계정, 공유, 설정의 변경이 사라집니다. 파일은 데이터 폴더에 그대로 있습니다.

### 웹에서 버튼으로

`sudo python3 scripts/install_host_services.py`를 실행해 두면(또는 `--only updater`) **관리 > shNAS 업데이트**에서 새 버전을 확인하고 설치할 수 있습니다. 하루 두 번 GitHub에 새 버전이 있는지 확인하며, 설치는 관리자가 버튼을 누를 때만 합니다.

- 웹 서버는 데이터 폴더의 `.updater/inbox`에 요청만 남깁니다. 실제 작업은 호스트의 `shnas-updater.service`가 합니다.
- 요청에는 "다시 확인" 또는 "화면에서 본 버전 설치"만 담을 수 있습니다. 출처, 명령, 다른 버전은 지정할 수 없고 그 외의 요청은 버립니다.
- 업데이트 서비스는 설치 폴더의 코드를 root로 실행합니다. 설치 폴더는 믿을 수 있는 계정만 쓸 수 있게 두세요.

파일은 데이터 폴더의 `.updater/`에 있습니다.

| 파일 | 쓰는 쪽 | 내용 |
| --- | --- | --- |
| `status.json` | 호스트 서비스 | 지금 버전, 새 버전, 진행 상태 |
| `inbox/request.json` | 웹 서버 | 요청 하나. 4096바이트까지 |

`.updater`는 root의 것이라 웹 서버가 상태를 꾸며 쓸 수 없습니다. 웹 서버는 `inbox`에만 쓸 수 있습니다. 요청은 감사 로그에 `system.update.requested`로 남습니다. API는 `/api/v2/admin/system-update`이며, 서비스를 설치하지 않았으면 `update-not-installed`를 돌려줍니다.

`shnas-updater.path`가 요청을 바로 알아채고, `shnas-updater.timer`가 켠 뒤 1분과 그 뒤 12시간마다 새 버전을 확인합니다. 설치에는 3시간까지 기다립니다.

최근 2분 안에 올리던 파일이 있으면 시작하지 않습니다. `--force`로 진행하면 업로드는 다시 켜진 뒤 이어집니다. 빈 공간이 8GiB 이상 필요합니다.

## 공식 릴리스

미리 만든 이미지로 설치한 NAS의 업데이트입니다. shNAS 자체 업데이트는 shnas.cloud를 중앙 서버로 씁니다. 애드온은 각 NAS에만 있고 중앙 서버를 거치지 않습니다.

### 릴리스 서버

| 항목 | 위치 |
| --- | --- |
| 공개 파일 | `https://shnas.cloud/updates/` (`stable.json`, `beta.json`, `rNNN.json`, `artifacts/`) |
| 서명 키 | 서버의 `/etc/shnas/releases/official-ed25519.key`(root, 0600) |
| 공개키 | `deploy/releases/official-ed25519.pem` |

nginx는 `/updates/`에 GET과 HEAD만 허용합니다. 매니페스트는 Ed25519로 서명하며 만료일이 있습니다.

### 서명된 매니페스트

파일은 `signed`(내용을 base64로 감싼 값)와 `signature`(서명, 16진수) 두 항목입니다. 서명은 감싸기 전의 바이트에 대해 합니다. JSON을 다시 정리해도 서명이 어긋나지 않습니다. 확인은 저장소에 들어 있는 공개키와 `openssl`로 합니다.

| 항목 | 뜻 |
| --- | --- |
| `format` | 1 |
| `channel`, `rollout` | 채널과 배포 비율(1~100) |
| `sequence`, `version` | 늘어나기만 하는 번호와 `rNNN` |
| `published`, `expires` | 발행일과 만료일. 발행할 때 90일 뒤로 정함 |
| `notes` | 바뀐 내용 |
| `server` | 프로세서 종류, 이미지 ID와 태그, 바탕이 될 수 있는 이미지, 백엔드 해시, `migration` |
| `artifacts` | 받을 파일의 주소, 크기, SHA-256. 하나에 512MiB까지 |

만료일이 있는 이유는 오래된 매니페스트를 계속 보여 주며 새 버전을 숨기는 일을 막기 위해서입니다. 매니페스트는 65,536바이트까지 읽습니다.

### 릴리스 운영

`scripts/release_admin.py`를 릴리스 서버에서 root로 실행합니다.

| 명령 | 하는 일 |
| --- | --- |
| `status`, `list` | 지금 상태와 발행한 목록 |
| `renew` | 만료일을 1~95일 뒤로 늘림 |
| `withdraw --to` | `stable`을 이전 버전으로 돌림 |
| `rollout` | 배포 비율을 바꿈. 줄이려면 `--allow-shrink` |
| `promote` | beta를 stable로 올림. 처음 비율은 10% |
| `prune` | 오래된 파일 지우기. 기본은 3개를 남기고, `--yes`가 있어야 실제로 지움 |

`withdraw`는 아직 설치하지 않은 NAS에만 효과가 있습니다. 이미 설치한 NAS는 더 낮은 `sequence`로 내려가지 않습니다.

### 채널과 단계적 배포

채널은 `stable`과 `beta`입니다. NAS는 `official_update.py channel [stable|beta]`로 채널을 고르고, 기본값은 stable입니다. beta를 고르면 beta와 stable 중 더 새 버전을 따릅니다. 매니페스트에는 서명된 배포 비율(`rollout`, 1–100)이 있고, 각 NAS는 자기 무작위 설치 ID로 대상인지 판단합니다. 대상이 아니면 `check`가 `offered: false`를 보여 주고 `apply`는 거부합니다(`--ignore-rollout`으로 무시 가능).

### NAS 쪽 적용

`scripts/official_update.py`가 확인·다운로드·적용을 합니다. 출처는 `https://shnas.cloud`로 고정되어 있고 다른 주소로 넘기는 응답은 따르지 않습니다. 적용 전에 다음을 확인합니다.

- 매니페스트 서명과 만료
- `compatible_from`이 현재 이미지와 맞는지
- 백엔드 바이너리 해시
- 진행 중인 업로드와 작업이 없는지
- 남은 공간 3GiB 이상
- 내려받은 파일의 크기와 SHA-256
- `migration`이 `none`인지

적용 후 상태 확인에 실패하면 이전 이미지로 자동 되돌립니다. 적용 전후에 컨테이너의 환경 변수, 사용자, 연결한 폴더, 포트를 비교해서 달라져도 되돌립니다. 적용 기록(영수증)이 남아 같은 릴리스를 다시 적용하지 않습니다.

백엔드 바이너리와 데이터베이스 형식이 같을 때만 적용합니다. 따라서 이 방법으로 받는 것은 주로 웹 화면의 변경입니다. 서버 코드가 바뀐 버전은 소스 업데이트로 받습니다.

## 알려진 한계

- 자동으로 설치하지 않습니다. 새 버전이 있다고 알려 주기만 합니다.
- 소스 업데이트는 빌드 시간만큼 걸립니다. 빌드하는 동안에는 켜져 있고, 교체하는 동안만 멈춥니다.
- 데이터베이스 형식이 바뀐 뒤에는 이미지만 옛것으로 바꿔서 돌아갈 수 없습니다. 업데이트 직전의 사본이 필요합니다.
- 공식 릴리스는 `compose.yaml`의 `web` 이미지를 바꿉니다. 다른 컨테이너의 이미지는 그대로입니다.
