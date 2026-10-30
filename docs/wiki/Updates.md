# 업데이트와 릴리스 서버

shNAS 자체 업데이트는 shnas.cloud를 중앙 서버로 씁니다. 애드온은 각 NAS에만 있고 중앙 서버를 거치지 않습니다.

## 서버

| 항목 | 위치 |
| --- | --- |
| 공개 파일 | `https://shnas.cloud/updates/` (`stable.json`, `beta.json`, `rNNN.json`, `artifacts/`) |
| 서명 키 | 서버의 `/etc/shnas/releases/official-ed25519.key`(root, 0600) |
| 공개키 | `deploy/releases/official-ed25519.pem` |

nginx는 `/updates/`에 GET과 HEAD만 허용합니다. 매니페스트는 Ed25519로 서명하며 만료일이 있습니다. 운영 도구는 `scripts/release_admin.py`이고 `status`, `list`, `renew`, `withdraw`, `rollout`, `promote`, `prune` 명령이 있습니다.

## 채널과 단계적 배포

채널은 `stable`과 `beta`입니다. NAS는 `official_update.py channel [stable|beta]`로 채널을 고르고, 기본값은 stable입니다. beta를 고르면 beta와 stable 중 더 새 버전을 따릅니다. 매니페스트에는 서명된 배포 비율(`rollout`, 1–100)이 있고, 각 NAS는 자기 무작위 설치 ID로 대상인지 판단합니다. 대상이 아니면 `check`가 `offered: false`를 보여 주고 `apply`는 거부합니다(`--ignore-rollout`으로 무시 가능). 사용법은 [release-server.md](../release-server.md)에 있습니다.

## NAS 쪽 적용

`scripts/official_update.py`가 확인·다운로드·적용을 합니다. 출처는 `https://shnas.cloud`로 고정되어 있고, 적용 전에 다음을 확인합니다.

- 매니페스트 서명과 만료
- `compatible_from`이 현재 이미지와 맞는지
- 백엔드 바이너리 해시
- 진행 중인 업로드와 작업이 없는지
- 남은 공간 3GiB 이상

적용 후 상태 확인에 실패하면 이전 이미지로 자동 되돌립니다. 적용 기록(영수증)이 남아 같은 릴리스를 다시 적용하지 않습니다. 호스트 절차는 [PHASE8_HOST_UPDATE_RUNBOOK.md](../PHASE8_HOST_UPDATE_RUNBOOK.md), 릴리스 절차는 [PHASE8_RELEASE_RUNBOOK.md](../PHASE8_RELEASE_RUNBOOK.md)에 있습니다.
