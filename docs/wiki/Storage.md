# 저장소

shNAS가 디스크와 파일시스템을 다루는 방법입니다. 웹 서버는 디스크를 직접 만지지 않습니다. 디스크를 바꾸는 일은 서버에서 도는 작은 프로그램이 한 번 더 검사하고 실행합니다.

관련 코드:

| 파일 | 하는 일 |
| --- | --- |
| `rust/src/storage_backend.rs` | 파일시스템을 알아내고 쓸 수 있는 기능을 판단 |
| `rust/src/storage_pools.rs` | RAID 풀의 규칙, 용량 계산, 요청 기록 |
| `scripts/storage_pool_agent.py` | 서버에서 `mdadm`을 실행하는 에이전트 |
| `scripts/storage_pool_btrfs.py` | 자가 복구 미러(Btrfs) |
| `scripts/storage_pool_host.py` | 둘이 함께 쓰는 명령 실행과 키 파일 |
| `scripts/storage_pool_e2e.py` | 실제 배열로 하는 시험 |
| `scripts/storage_health_collector.py` | 디스크 정보를 모음 |
| `rust/src/storage_health.rs` | 모은 정보로 경고를 만듦 |
| `rust/src/storage_native.rs`, `rust/src/storage_native_jobs.rs`, `rust/src/storage_native_actions.rs` | btrfs와 ZFS의 네이티브 작업 |
| `rust/src/namespace_move.rs` | 폴더의 실제 위치 옮기기 |
| `rust/src/derivative_cache.rs` | 미리보기 보관 |
| `web/storage-pools-r266.js`, `web/storage-native.js`, `web/storage-moves.js` | 웹 화면 |

데이터 폴더 안의 구조는 [데이터 모델](Data-Model.md)에 있습니다.

## 파일시스템

어떤 리눅스 파일시스템에서도 동작합니다. 서버는 `statfs`로 종류를 알아내고, 종류에 따라 할 수 있는 일을 나눕니다.

| 파일시스템 | 네이티브 스냅샷 | reflink | 스크럽 | 보내기와 받기 | 할당량 |
| --- | --- | --- | --- | --- | --- |
| btrfs | 예 | 예 | 예 | 예 | 예 |
| ZFS | 예 | 아니요 | 예 | 예 | 예 |
| XFS | 아니요 | 예 | 아니요 | 아니요 | 아니요 |
| ext4와 그 밖 | 아니요 | 아니요 | 아니요 | 아니요 | 아니요 |

- reflink는 내용을 복사하지 않고 같은 블록을 함께 쓰는 복사입니다. [스냅샷](Snapshots.md)을 만들 때 씁니다. 안 되면 보통 복사를 합니다.
- XFS와 ext4에도 할당량 기능이 있지만 shNAS는 쓰지 않습니다. 사용자 할당량은 [파일](Files-Uploads.md)의 장부가 맡습니다.

### 기능을 판단하는 방법

파일시스템 이름만 보고 "된다"고 하지 않습니다. 기능마다 여러 단계의 답을 따로 둡니다.

| 단계 | 뜻 |
| --- | --- |
| `potential` | 이 파일시스템이 가질 수 있는 기능 |
| `implemented` | shNAS에 그 기능을 쓰는 코드가 있음 |
| `configured` | 이 폴더에 쓰도록 정책이 허락함 |
| `active`, `verified` | 실제로 켜져 있고 확인함 |

확인하지 않은 단계는 거짓으로 둡니다. 안 되는 이유는 `filesystem-unsupported`, `adapter-not-implemented`, `namespace-not-configured` 가운데 하나로 알려 줍니다.

btrfs와 ZFS 명령은 프로그램과 인자 목록이 정해진 계획(`PrivilegedPlan`)으로만 만듭니다. 셸 문자열은 만들지 않습니다. API 컨테이너에는 이 명령을 실행할 권한이 없습니다.

## RAID 풀

여러 디스크를 하나로 묶습니다. 자가 복구 미러는 Btrfs를, 나머지는 리눅스의 `mdadm`을 씁니다. 호스트 서비스 `storage-pool`을 설치해야 합니다.

| 레벨 | 최소 디스크 | 견디는 고장 | 쓸 수 있는 크기 |
| --- | --- | --- | --- |
| `healing` 자가 복구 미러 | 2 | 1 | 약 절반. 크기가 달라도 됨 |
| `raid0` | 2 | 0 | 전부 더한 크기 |
| `linear` | 2 | 0 | 전부 더한 크기 |
| `raid1` | 2 | 디스크 수 - 1 | 가장 작은 디스크 하나 |
| `raid5` | 3 | 1 | 가장 작은 디스크 × (수 - 1) |
| `raid6` | 4 | 2 | 가장 작은 디스크 × (수 - 2) |
| `raid10` | 4(짝수) | 1 | 가장 작은 디스크 × 수 / 2 |

화면은 자가 복구 미러를 권합니다. 서버에 `btrfs-progs`가 없으면 디스크 2개면 `raid1`, 3~4개면 `raid5`, 5개 이상이면 `raid6`을 권합니다. 크기는 파일시스템이 쓰는 몫을 빼기 전의 값입니다. 풀 이름은 영문 소문자와 숫자, `_`, `-`로 32자까지입니다. 파일시스템은 `ext4`, `xfs`, `btrfs` 가운데 고릅니다.

### 자가 복구 미러

파일 내용과 구조를 서로 다른 디스크에 두 벌씩 두고, 블록마다 체크섬을 저장합니다. 디스크가 오류를 알리지 않은 채 내용이 바뀌어도 체크섬이 맞지 않으므로 알아챕니다. 그러면 온전한 쪽을 돌려주고 망가진 쪽을 다시 씁니다. `mdadm` 미러는 두 디스크가 서로 다르다는 것만 알 수 있고, 어느 쪽이 맞는지는 모릅니다.

| 하는 일 | 방법 |
| --- | --- |
| 정기 검사 | 30일마다 새벽 1~4시에 시작해 디스크를 하나씩 끝까지 읽고 고침 |
| 크기가 다른 디스크 | 파일을 나눠 두므로 큰 디스크도 씀. 가장 큰 디스크가 나머지의 합보다 크면 넘는 만큼은 못 씀 |
| 디스크를 하나씩 더하기 | 크기에 상관없이 됨. 있던 파일을 뒤에서 다시 나눔 |
| 고장 난 디스크 바꾸기 | 새 디스크를 더하면 빠진 자리를 채움. 원래 디스크보다 작으면 안 됨 |
| 비워 두는 공간 | 디스크마다 4GB(16GB보다 작으면 4분의 1). 풀이 가득 차도 디스크를 바꿀 수 있게 함 |
| 디스크가 빠진 채로 쓴 파일 | 디스크가 다시 갖춰지면 두 벌로 만듦 |

화면의 풀 카드는 지금까지 고친 블록과 고치지 못한 블록의 수를 보여 줍니다. 고친 수가 계속 늘어나는 디스크는 바꾸세요. 디스크를 바꾸거나 파일을 다시 나누는 일이 실패해도 카드에 나옵니다. 자세한 기록은 `journalctl -u shnas-pool-replace-<풀 이름>`에 있습니다.

Btrfs는 남은 디스크에 새 블록을 둘 자리가 있어야 고장 난 디스크를 바꿀 수 있습니다. 풀이 가득 차 있으면 그 자리가 없으므로, 평소에는 디스크 끝을 조금 비워 두고 바꾸는 동안에만 씁니다.

풀을 데이터베이스에 적을 때는 `raid1` 레벨에 `engine`을 `btrfs`로 둡니다. 장치는 `/dev/disk/by-uuid/<UUID>`입니다. 암호화하면 디스크마다 LUKS2를 따로 얹고 같은 키로 엽니다.

> **주의:** 디스크 두 개가 한꺼번에 고장 나면 파일을 잃습니다. 디스크가 많고 고장 두 개까지 견뎌야 하면 `raid6`을 고르세요.

### 요청과 실행을 나눈 구조

```mermaid
sequenceDiagram
  participant A as 관리자
  participant W as web
  participant D as SQLite
  participant G as 에이전트(root)
  participant K as 디스크
  A->>W: 풀 만들기
  W->>W: 권한, 레벨, 디스크 검사
  W->>D: 요청 기록(pending)
  G->>D: 30초마다 확인, running으로 변경
  G->>K: 디스크를 다시 검사
  G->>K: 정해진 명령 실행
  G->>D: succeeded, failed, rejected
```

- 웹 서버는 `storage_pool_intents` 테이블에 하고 싶은 일만 적습니다. 명령어를 적지 않습니다.
- 에이전트는 `shnas-storage-pool.timer`가 30초마다 켭니다. 한 번에 요청을 4개까지 처리합니다.
- 에이전트가 할 수 있는 일은 정해진 목록뿐입니다. `create`, `add-spare`, `fail-device`, `remove-device`, `scrub`, `delete`, `attach`, `detach`, `grow`입니다. 데이터베이스도 이 목록 밖의 값을 받지 않습니다.
- 에이전트는 API의 검사를 믿지 않습니다. 장치 이름, 시스템 디스크인지, 붙어 있는지, 다른 풀이 쓰는지를 다시 봅니다. 명령의 인자도 스스로 만듭니다.
- 만들다가 실패하면 배열을 멈추고 디스크의 RAID 표시를 지웁니다.

에이전트는 디스크 목록을 데이터 폴더의 `.storage-health/device-inventory.json`에 씁니다. 이 파일이 없으면 API는 `storage-pool-agent-unavailable`로, 300초보다 오래됐으면 `storage-pool-agent-stale`로 요청을 거절합니다.

### 팀 폴더로 쓰기

풀은 `/srv/shnas-pools/<이름>`에 붙습니다. "연결"을 하면 데이터 폴더의 `teams/<이름>`에도 붙습니다. 그 뒤 이 풀 위에 팀 폴더를 만들 수 있습니다.

| 상태 | 뜻 |
| --- | --- |
| `detached` | 연결하지 않음 |
| `attaching` | 요청을 처리하는 중 |
| `visible` | 컨테이너에서 보임. 팀 폴더를 만들 수 있음 |
| `awaiting-restart` | 서버에는 붙었지만 컨테이너에는 안 보임. `docker compose restart`가 필요 |
| `failed` | 붙이지 못함 |

실행 중인 컨테이너는 나중에 붙인 디스크를 보지 못할 수 있습니다. 그래서 에이전트가 `web` 컨테이너 안에서 실제로 보이는지 확인합니다. 연결할 자리는 비어 있어야 하고 심볼릭 링크면 안 됩니다. 팀 폴더가 있는 풀은 분리할 수 없습니다(`storage-pool-attach-in-use`).

### 디스크 바꾸기와 늘리기

| 하는 일 | 규칙 |
| --- | --- |
| 예비 디스크 추가 | `raid0`과 `linear`는 안 됨(`storage-pool-spare-not-redundant`) |
| 고장 처리와 빼기 | `fail-device` 뒤에 `remove-device` |
| 디스크를 더해 크기 늘리기 | `raid5`, `raid6`. 상태가 정상이고 다른 작업이 없어야 함 |
| 자가 복구 미러 | 언제든 디스크 하나부터 더할 수 있음 |
| 늘릴 수 없는 레벨 | `raid0`, `raid10`은 `storage-pool-grow-unsupported`, `raid1`은 `storage-pool-grow-no-gain` |
| 스크럽 | 배열 전체를 읽어 서로 맞는지 확인 |
| 삭제 | 풀 이름을 똑같이 입력. 디스크의 표시까지 지울지 선택 |

늘리기는 뒤에서 오래 걸리는 작업입니다. 에이전트는 주기마다 배열의 크기를 보고, 파일시스템이 64MiB 넘게 작으면 파일시스템을 늘립니다.

### 풀의 상태

| 상태 | 뜻 |
| --- | --- |
| `healthy` | 정상 |
| `rebuildable` | 디스크가 빠졌지만 예비 디스크로 다시 만들 수 있음 |
| `needs-disk` | 새 디스크를 넣어야 함 |
| `lost` | 견딜 수 있는 수보다 많이 고장 남 |

상태가 나빠지면 알림을 켠 관리자에게 `storage-pool.health` 알림을 보냅니다. 같은 상황은 한 번만 알립니다.

### 서버를 다시 켤 때

리눅스는 켤 때마다 배열 번호(`/dev/md0`)와 디스크 이름(`/dev/sdb`)을 새로 붙입니다. 그래서 에이전트는 디스크에 적힌 풀 이름으로 배열을 찾고, `/etc/fstab`에는 파일시스템 UUID를 적습니다. `shnas-storage-pool-boot.service`가 Docker보다 먼저 풀을 켜고 붙입니다. 디스크가 하나 빠진 배열도 켭니다.

풀이 붙지 않으면 그 자리의 빈 폴더는 쓰기가 막힙니다(`chattr +i`). 예전 버전에서 풀이 빠진 동안 시스템 디스크에 저장된 파일이 있으면 에이전트는 풀을 붙이지 않고 `pool-not-mounted`를 기록합니다. 그 파일을 다른 곳으로 옮기면 30초 안에 풀이 붙습니다. 붙은 뒤 컨테이너를 다시 시작하세요.

`scripts/storage_pool_e2e.py`가 CI에서 실제 배열과 Btrfs로 이 과정을 확인합니다. 자가 복구 미러는 한 디스크를 1500MB만큼 무작위 값으로 덮어쓴 뒤 파일이 그대로인지, 검사가 그것을 고치는지도 봅니다. 가득 찬 풀에서 디스크를 바꾸는 것도 확인합니다.

### 암호화

풀을 만들 때 "디스크 암호화"를 켜면 배열 위에 LUKS2(AES-XTS 512비트)를 얹고 그 안에 파일시스템을 만듭니다. 서버에 `cryptsetup`이 있어야 합니다. 이미 만든 풀은 바꿀 수 없습니다.

- 키는 무작위 256비트이며 서버의 `/etc/shnas/pool-keys/<풀 ID>.key`(root만 읽음)에 있습니다. 켤 때 에이전트가 이 키로 풀을 엽니다.
- 복구 파일에 넣기 위해 데이터 폴더의 `.shnas-pool-keys`에도 같은 키가 있습니다. 백업에는 들어가지 않습니다.
- 풀을 만들면 보안 점검이 복구 파일을 새로 만들라고 알립니다. 새 서버에서 `setup.py --recover`를 하면 키도 돌아옵니다.
- 쓰던 디스크로 만들면 옛 내용은 새 파일로 덮일 때까지 디스크에 남습니다. 민감한 내용이 있었다면 풀을 만들기 전에 디스크를 지우세요. SSD는 `blkdiscard`, 하드디스크는 `shred -n 1 -z`를 씁니다. 두 명령은 디스크의 모든 내용을 지웁니다.
- 풀을 지우며 "디스크의 RAID 서명까지 지우기"를 고르면 키도 모두 지웁니다. 그 뒤에는 아무도 내용을 읽을 수 없습니다.

**막는 것과 못 막는 것:** 디스크를 빼 가거나 버리거나 수리를 맡긴 경우를 막습니다. 키가 시스템 디스크에 있으므로 서버를 통째로 가져간 경우는 막지 못합니다. 그 경우까지 막으려면 개인 파일은 보안 폴더에 넣거나 시스템 디스크를 운영체제에서 암호화하세요.

직접 열기: `sudo cryptsetup open /dev/md127 풀이름`을 실행하고 키 파일의 글자 64개를 비밀번호로 넣습니다.

### 풀 API

모두 관리자용이며 `/api/v2/admin/storage/pools` 아래에 있습니다.

| 경로 | 하는 일 |
| --- | --- |
| (목록) `GET`, `POST` | 풀 보기, 만들기 |
| `/preview`, `/grow-preview` | 실행 전 크기와 경고 보기 |
| `/add-spare`, `/fail-device`, `/remove-device`, `/grow`, `/scrub` | 디스크 작업 |
| `/attach`, `/detach` | 팀 폴더 자리에 연결, 분리 |
| `/delete` | 풀 지우기 |

자주 보는 오류는 다음과 같습니다.

| 코드 | 뜻 |
| --- | --- |
| `storage-pool-system-device` | 운영체제가 있는 디스크 |
| `storage-pool-device-in-use` | 이미 붙어 있는 디스크 |
| `storage-pool-device-claimed` | 다른 풀이나 요청이 쓰는 디스크 |
| `storage-pool-too-few-devices`, `storage-pool-odd-members` | 레벨에 맞지 않는 디스크 수 |
| `storage-pool-attach-occupied` | 연결할 자리에 파일이 있음 |
| `storage-pool-encryption-unavailable` | 서버에 `cryptsetup`이 없음 |

## 디스크 상태

`shnas-storage-health.timer`가 10분마다 `scripts/storage_health_collector.py`를 실행합니다. 읽기만 하며 결과를 데이터 폴더의 `.storage-health/`에 씁니다.

| 파일 | 내용 |
| --- | --- |
| `host-observation.json` | 가장 최근의 결과 |
| `history.jsonl` | 최근 1008번. 7일치 |

모으는 것은 SMART나 NVMe 정보, 배열 상태, 공간, ext4의 오류 수입니다. 읽지 못한 디스크는 정상이라고 하지 않고 "정보 없음"으로 적습니다.

`rust/src/storage_health.rs`는 이 정보로 `ok`, `warning`, `critical`, `unknown`을 정합니다.

| 살피는 것 | 기준 |
| --- | --- |
| 공간과 inode | 80%, 90%, 95% |
| 빠른 증가 | 80% 이상이면서 24시간에 5%p 이상 늘어남 |
| 읽기 전용으로 바뀜, 파일시스템 오류 | `critical` |
| 읽기 오류, 불량 섹터가 24시간 안에 늘어남 | `critical` |
| 갑자기 꺼진 횟수가 늘어남 | `warning` |
| 1800초 넘게 새 정보가 없음 | `unknown` |

기준은 [설정](Configuration.md#상태-경고의-기준)에서 바꿉니다. `shnas storage-health` 명령으로도 볼 수 있습니다. 어떤 디스크를 볼지는 `NAS_SMART_ALLOWLIST`로 제한합니다.

## 호스트 서비스 설치

컨테이너는 서버의 디스크를 볼 수 없으므로 디스크 상태, RAID 풀, 운영 경고는 서버에서 도는 작은 systemd 타이머가 맡습니다. 선택 사항이며, shNAS를 한 번 켠 뒤 설치합니다.

```sh
sudo python3 scripts/install_host_services.py                        # 앱 센터까지 모두
sudo python3 scripts/install_host_services.py --only storage-health  # 디스크 상태만
sudo python3 scripts/install_host_services.py --remove               # 제거. 데이터, 풀, 앱은 그대로 둠
```

데이터 폴더와 주소는 `.env`에서 읽어 `/etc/shnas/host.env`에 적습니다. `.env`를 바꾸거나 shNAS를 업데이트한 뒤에는 다시 실행하세요. SMART 정보는 `smartmontools`, RAID 풀은 `mdadm`, 자가 복구 미러는 `btrfs-progs`, 암호화한 풀은 `cryptsetup-bin`(Debian, Ubuntu) 패키지가 필요합니다.

## 네이티브 스냅샷과 이름공간 이동

btrfs나 ZFS를 직접 쓰는 사람을 위한 두 기능입니다. 웹 화면에서 누르는 [스냅샷](Snapshots.md)은 이것과 다르며 어느 파일시스템에서나 됩니다.

### 허락하는 방법

두 기능은 root만 고칠 수 있는 정책 파일이 있어야 동작합니다. 웹 관리자의 권한만으로는 켤 수 없습니다.

| 기능 | 정책 파일 | 작업자 명령 |
| --- | --- | --- |
| 네이티브 작업 | `/etc/shnas/native-storage.json` | `shnas storage-native worker` |
| 폴더 옮기기 | `/etc/shnas/namespace-moves.json` | `shnas namespace-move worker` |

정책은 이름공간마다 실제 경로, 데이터셋, 허락할 작업, 크기와 시간 한도를 적습니다. 256개까지 적을 수 있습니다. `validate-policy` 명령으로 검사하고 `work-once`로 한 번만 실행할 수 있습니다.

> **주의:** 두 작업자를 켜는 systemd 파일은 들어 있지 않습니다. 서버에서 root로 직접 실행하도록 구성해야 합니다.

### 네이티브 작업

`snapshot`, `clone`, `restore-clone`, `scrub`, `quota`, `send`, `receive`, `resume`을 할 수 있습니다. API는 `/api/v2/admin/storage/native` 아래에 있습니다.

1. **준비.** 서버가 할 일을 검토해 보여 줍니다. 300초 동안 유효합니다. 작업자가 최근 300초 안에 확인한 정보가 있어야 합니다.
2. **재인증.** 준비한 내용에 묶인 재인증을 받습니다. 내용이 바뀌면 쓸 수 없습니다.
3. **작업.** 줄에 넣습니다. 전체 256개, 한 사람 16개까지입니다.
4. **실행.** 작업자가 마운트된 데이터셋을 다시 확인하고 실행합니다.

자동으로 다시 시도하지 않습니다. 중간에 끊기면 `storage-interrupted-inspect-before-retry`로 남기고 사람이 보게 합니다. 이름공간 하나에 스냅샷은 1000개까지입니다.

> **주의:** 같은 풀 안의 스냅샷은 독립 백업이 아닙니다. 디스크가 고장 나면 함께 사라집니다. 별도 [백업](Backup.md)이 필요합니다.

### 폴더의 실제 위치 옮기기

`rust/src/namespace_move.rs`는 개인 공간이나 팀 폴더의 실제 위치를 바꿉니다. API는 `/api/v2/admin/storage/moves` 아래에 있습니다. 이름공간 ID는 그대로여서 공유와 동기화가 이어집니다.

```mermaid
flowchart LR
  P[정책 확인] --> C[복사]
  C --> Q[원본 쓰기 막기]
  Q --> V[내용 비교]
  V --> M[새 위치로 전환]
  M --> R[원본은 남겨 둠]
```

- btrfs나 ZFS에서만 됩니다. 원본과 새 위치는 **같은 파일시스템이나 같은 풀** 안에 있어야 합니다. 다른 디스크로는 옮기지 않습니다(`namespace-move-cross-filesystem-encryption-unverified`).
- 공유 폴더(`shared`)는 옮길 수 없습니다. 네트워크 드라이브의 연결까지 바꾸는 기능이 없기 때문입니다.
- 쓰기는 커널 수준에서 막습니다. 이미 열린 파일로도 쓸 수 없는지 확인한 뒤에만 전환합니다.
- 단계마다 검토와 재인증이 따로 필요합니다. 전환하기 전까지는 취소할 수 있습니다.
- 원본은 전환 뒤에도 남습니다. 지우는 API는 없습니다. 보존 기간의 기본값은 30일입니다.
- 한 번에 옮길 수 있는 기본 한도는 1TiB, 항목 100,000개, 3600초입니다.

## 미리보기 캐시

`rust/src/derivative_cache.rs`는 공개 미리보기 결과물을 용량 한도 안에서 보관합니다. 읽는 쪽이 파일 설명자를 잠그므로 정리 작업이 전송 중인 파일을 먼저 지우지 않습니다. 미리보기 요청은 `scheduler::work`의 `interactive.preview` 예산을 쓰고, 요청이 취소돼도 변환이 끝날 때까지 자리를 반납하지 않습니다.

## 알려진 한계

- 이미 있는 mdadm 배열을 가져와 shNAS 풀로 등록하는 기능은 없습니다.
- 풀의 레벨이나 암호화 여부는 만든 뒤에 바꿀 수 없습니다.
- `raid10`과 `raid0`은 디스크를 더해 늘릴 수 없습니다. 새 풀을 만들고 옮겨야 합니다.
- RAID는 백업이 아닙니다. 실수로 지운 파일이나 랜섬웨어는 막지 못합니다.
