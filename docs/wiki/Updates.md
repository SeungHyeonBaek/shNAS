# 업데이트와 릴리스 서버

## 버전

shNAS의 버전은 `rust/Cargo.toml`의 `version` 하나입니다. `/api/health`, `shnas version-info`, **관리 > shNAS 업데이트**가 모두 이 번호를 보여 줍니다. 정확히 어떤 코드인지는 `version-info`의 `source_revision`(커밋)으로 확인합니다. Android 앱과 동기화 프로그램은 따로 번호를 매깁니다.

- **가운데 번호**(2.3 → 2.4): 새 기능이나 데이터베이스 형식 변경. **끝 번호**: 고침만 있는 버전. **앞 번호**: 직접 해야 할 일이 있는 변경.
- 바뀐 내용은 [CHANGELOG.md](../../CHANGELOG.md)에 적습니다. 번호와 목록의 맨 위가 다르면 자동 검사가 막습니다.
- 데이터베이스 형식 46 이후면 중간 버전을 거치지 않고 최신으로 바로 올릴 수 있습니다. 새 형식의 데이터베이스는 이전 버전에서 열리지 않습니다. 되돌릴 때는 업데이트 직전의 사본을 씁니다.
- API는 `/api/v2` 하나입니다. 2.x 안에서는 있던 주소와 응답 항목을 없애지 않고 더하기만 합니다.

## 소스로 설치한 NAS

`scripts/setup.py`로 설치한 NAS는 `sudo python3 scripts/update.py`로 업데이트합니다. 순서는 다음과 같습니다.

1. GitHub에서 새 버전을 받습니다. shNAS 파일을 직접 고쳤거나 따로 커밋했으면 덮어쓰지 않고 멈춥니다.
2. NAS가 켜진 채로 새 이미지를 만듭니다. 빌드가 실패하거나 `.env`에 새로 필요한 설정이 없으면 아무것도 바꾸지 않습니다.
3. shNAS를 멈추고 데이터베이스와 `.env`를 `/var/lib/shnas-updates/<날짜>/`에 복사합니다. 최근 3개를 남깁니다. `.env`에는 비밀번호와 키가 있어 root만 읽을 수 있습니다.
4. 새 버전을 켜고 `/api/health`와 작업 서비스를 확인합니다. 설치해 둔 호스트 서비스도 새로 맞춥니다.
5. 켜지지 않으면 이전 이미지와 코드로 되돌립니다. 새 버전이 데이터베이스 형식을 바꿨으면 복사해 둔 것으로 되돌리고, 바꾸지 않았으면 그사이 저장한 내용을 지키려고 그대로 둡니다.

교체 도중 전원이 꺼지면 다음에 켜질 때(또는 `update.py`를 다시 실행할 때) 이전 버전으로 되돌립니다. 진행 기록은 `/var/lib/shnas-updates/running.json`에 남습니다.

### 웹에서 버튼으로

`sudo python3 scripts/install_host_services.py`를 실행해 두면(또는 `--only updater`) **관리 > shNAS 업데이트**에서 새 버전을 확인하고 설치할 수 있습니다. 하루 두 번 GitHub에 새 버전이 있는지 확인하며, 설치는 관리자가 버튼을 누를 때만 합니다.

- 웹 서버는 데이터 폴더의 `.updater/inbox`에 요청만 남깁니다. 실제 작업은 호스트의 `shnas-updater.service`가 합니다.
- 요청에는 "다시 확인" 또는 "화면에서 본 버전 설치"만 담을 수 있습니다. 출처, 명령, 다른 버전은 지정할 수 없고 그 외의 요청은 버립니다.
- 업데이트 서비스는 설치 폴더의 코드를 root로 실행합니다. 설치 폴더는 믿을 수 있는 계정만 쓸 수 있게 두세요.

최근 2분 안에 올리던 파일이 있으면 시작하지 않습니다. `--force`로 진행하면 업로드는 다시 켜진 뒤 이어집니다. 빈 공간이 8GiB 이상 필요합니다.

아래는 미리 만든 이미지로 설치한 NAS의 공식 업데이트입니다.

## 공식 릴리스

shNAS 자체 업데이트는 shnas.cloud를 중앙 서버로 씁니다. 애드온은 각 NAS에만 있고 중앙 서버를 거치지 않습니다.

## 서버

| 항목 | 위치 |
| --- | --- |
| 공개 파일 | `https://shnas.cloud/updates/` (`stable.json`, `beta.json`, `rNNN.json`, `artifacts/`) |
| 서명 키 | 서버의 `/etc/shnas/releases/official-ed25519.key`(root, 0600) |
| 공개키 | `deploy/releases/official-ed25519.pem` |

nginx는 `/updates/`에 GET과 HEAD만 허용합니다. 매니페스트는 Ed25519로 서명하며 만료일이 있습니다. 운영 도구는 `scripts/release_admin.py`이고 `status`, `list`, `renew`, `withdraw`, `rollout`, `promote`, `prune` 명령이 있습니다.

## 채널과 단계적 배포

채널은 `stable`과 `beta`입니다. NAS는 `official_update.py channel [stable|beta]`로 채널을 고르고, 기본값은 stable입니다. beta를 고르면 beta와 stable 중 더 새 버전을 따릅니다. 매니페스트에는 서명된 배포 비율(`rollout`, 1–100)이 있고, 각 NAS는 자기 무작위 설치 ID로 대상인지 판단합니다. 대상이 아니면 `check`가 `offered: false`를 보여 주고 `apply`는 거부합니다(`--ignore-rollout`으로 무시 가능).

## NAS 쪽 적용

`scripts/official_update.py`가 확인·다운로드·적용을 합니다. 출처는 `https://shnas.cloud`로 고정되어 있고, 적용 전에 다음을 확인합니다.

- 매니페스트 서명과 만료
- `compatible_from`이 현재 이미지와 맞는지
- 백엔드 바이너리 해시
- 진행 중인 업로드와 작업이 없는지
- 남은 공간 3GiB 이상

적용 후 상태 확인에 실패하면 이전 이미지로 자동 되돌립니다. 적용 기록(영수증)이 남아 같은 릴리스를 다시 적용하지 않습니다.
