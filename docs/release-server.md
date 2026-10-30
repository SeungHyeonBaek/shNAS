# shnas.cloud 중앙 업데이트 서버

shNAS 공식 업데이트는 `https://shnas.cloud/updates/` 한 곳에서만 나간다. 각 NAS는 `stable.json`을 받아 내장 공개키(`deploy/releases/official-ed25519.pem`)로 서명을 확인한 뒤에만 설치한다. 다른 주소, 서명이 틀린 파일, 만료된 릴리스, 지금보다 낮은 순번은 모두 거부한다.

## 구성 (Oracle 서버)

| 항목 | 위치 |
| --- | --- |
| 공개 디렉터리 | `/var/www/shnas-updates/` (`stable.json`, `rNNN.json`, `artifacts/`) |
| nginx | `/etc/nginx/conf.d/shnas-gateway.conf`의 `location ^~ /updates/` (GET·HEAD만, 목록 보기 금지) |
| 서명 개인키 | `/etc/shnas/releases/official-ed25519.key` (root 전용 0600, Git에 넣지 않음) |

개인키를 잃으면 새 릴리스를 낼 수 없다. 오프라인 백업을 한 부 따로 보관한다.

## 일상 운영

```sh
cd /home/ubuntu/shnas-r223-platform
sudo python3 scripts/release_admin.py status      # 배포 중인 버전, 만료일, 최근 업데이트 확인 수
python3 scripts/release_admin.py list             # 보관 중인 릴리스
```

## 새 릴리스 게시

1. 후보 이미지를 만들고 회귀·보안 테스트를 통과시킨다.
2. 게시한다.

```sh
sudo python3 scripts/official_update.py publish \
  --image shnas-rust:<태그> --sequence <이전+1> \
  --compatible-from <현재 운영 이미지 ID> \
  --agent scripts/app_center.py \
  --apk <apk 경로> --apk-version <버전> --apk-code <versionCode> \
  --notes <노트 파일> --key /etc/shnas/releases/official-ed25519.key \
  --output /var/www/shnas-updates
```

3. `python3 scripts/official_update.py check`로 공개 주소에서 서명이 확인되는지 본다.

## 채널과 단계적 배포

채널은 `stable`과 `beta` 두 개다. 게시할 때 `--channel beta`를 주면 `beta.json`에 쓰인다. beta를 고른 NAS는 beta와 stable 중 더 새 것을 따른다.

`--rollout <1-100>`으로 배포 비율을 정한다(기본 100). 비율은 서명된 매니페스트에 들어간다. 각 NAS는 `/var/lib/shnas-updates/install-id`의 무작위 ID와 버전으로 0–99 구간을 정하고, 구간이 비율보다 작을 때만 적용한다. 같은 NAS는 같은 버전에서 늘 같은 구간을 받는다.

```sh
sudo python3 scripts/release_admin.py rollout 50                 # stable 비율을 50%로 올림
sudo python3 scripts/release_admin.py rollout 20 --allow-shrink  # 줄이는 것은 플래그가 있어야 함
sudo python3 scripts/release_admin.py promote --rollout 10       # beta를 stable로 올리고 10%부터 시작
```

`promote`는 beta가 stable보다 새 버전일 때만 동작한다. NAS 쪽에서는 `official_update.py channel beta`로 채널을 바꾸고, 급할 때 `apply --ignore-rollout`으로 비율을 무시하고 적용할 수 있다. nginx는 기존 `/updates/` 설정 그대로 `beta.json`을 제공한다.

## 서명 갱신

서명은 최대 95일 유효하다. 만료되면 NAS들이 업데이트를 받지 않는다(이미 설치된 버전은 계속 동작). `status`에서 21일 미만이 남으면 갱신한다.

```sh
sudo python3 scripts/release_admin.py renew --days 90
```

## 문제 있는 릴리스 내리기

```sh
sudo python3 scripts/release_admin.py withdraw --to r222
```

`stable.json`이 지정한 이전 릴리스를 가리키게 된다. 아직 받지 않은 NAS는 문제 릴리스를 받지 않는다. 이미 설치한 NAS는 더 낮은 순번을 설치하지 않으므로, 고친 릴리스를 더 높은 순번으로 다시 게시한다.

## 정리

```sh
sudo python3 scripts/release_admin.py prune --keep 3        # 지울 목록만 출력
sudo python3 scripts/release_admin.py prune --keep 3 --yes  # 실제 삭제
```

최근 3개와 현재 stable·beta, 그리고 그것들이 쓰는 파일은 지우지 않는다.

## 애드온과의 관계

사용자가 만든 앱은 중앙 서버를 거치지 않는다. 각자 자기 NAS 앱센터에 매니페스트로 등록하고 그 NAS에서만 쓴다([addons.md](addons.md)).

## 업데이트 적용·롤백 실측 (m8, 2026-10-29)

테스트 머신 m8(x86_64, Docker 29.1.3 containerd 이미지 저장소)에서 `scripts/official_update.py` 원본 로직으로 시험했습니다. 출처 URL과 공개키만 시험 서버(`updates.m8.test`, 자체 CA)로 바꿨습니다.

| 시험 | 결과 |
| --- | --- |
| 서명 확인 후 업데이트 적용 (이미지 187MB 다운로드·로드 포함) | 통과, 69.1초 |
| 설치 영수증 기록, 앱센터 서비스 유지 | 통과 |
| 같은 버전 재적용, 변조된 매니페스트, 검증되지 않은 업그레이드 경로 | 모두 거부 |
| 전환 직후 실패 주입 | 이전 버전으로 자동 롤백, compose·영수증·앱센터 원복 |
| 롤백 뒤 정상 업데이트 | 통과 |

시험 중 발견한 문제: 같은 sequence로 이미지를 다시 게시하면 예전 이미지 압축 파일을 재사용해 `loaded image mismatch`로 실패했습니다. 이미지 압축 파일 이름에 이미지 ID 앞 16자리를 넣어, 다시 빌드한 이미지가 예전 파일을 재사용하지 않게 고쳤습니다.
