# 저장소

관련 모듈: `storage_backend.rs`, `storage_pools.rs`, `storage_health.rs`, `resource_limits.rs`. 호스트 스크립트: `scripts/storage_pool_agent.py`, `scripts/storage_health_collector.py`.

## 파일시스템 백엔드

서버는 데이터 경로의 파일시스템을 `statfs`로 알아내고 기능을 정합니다.

| 파일시스템 | 기본 스냅샷 | reflink | 체크섬·스크럽 |
| --- | --- | --- | --- |
| btrfs | 예 | 예 | 예 |
| ZFS | 예 | 예 | 예 |
| XFS | 아니요 | 예 | 아니요 |
| ext4 | 아니요 | 아니요 | 아니요 |

btrfs·zfs 명령은 미리 정해진 인자 형태만 허용하는 계획(`PrivilegedPlan`)으로 만들고, `NAS_STORAGE_PRIVILEGED_EXEC=1`이며 root인 호스트 측 프로세스만 실행합니다. API 컨테이너는 권한 없이 동작합니다.

## RAID 풀

`storage_pools.rs`는 RAID 0, 1, 5, 6, 10 구성을 검증하고 계획만 기록합니다. 블록 장치를 직접 다루는 것은 호스트의 `storage_pool_agent.py`뿐이며 mdadm을 실행합니다. `shnas-storage-pool.timer`가 주기적으로 실행합니다. 설치는 아래 "호스트 서비스 설치"를 따릅니다.

### 서버를 다시 켤 때

리눅스는 켤 때마다 배열 번호(`/dev/md0`)와 디스크 이름(`/dev/sdb`)을 새로 붙입니다. 그래서 에이전트는 디스크에 적힌 풀 이름으로 배열을 찾고, `/etc/fstab`에는 파일시스템 UUID를 적습니다. `shnas-storage-pool-boot.service`가 Docker보다 먼저 풀을 켜고 붙입니다. 디스크가 하나 빠진 배열도 켭니다.

풀이 붙지 않으면 그 자리의 빈 폴더는 쓰기가 막힙니다(`chattr +i`). 예전 버전에서 풀이 빠진 동안 시스템 디스크에 저장된 파일이 있으면 에이전트는 풀을 붙이지 않고 `pool-not-mounted`를 기록합니다. 그 파일을 다른 곳으로 옮기면 30초 안에 풀이 붙습니다. 붙은 뒤 컨테이너를 다시 시작하세요.

`scripts/storage_pool_e2e.py`가 CI에서 실제 mdadm 배열로 이 과정을 확인합니다.

### 암호화

풀을 만들 때 "디스크 암호화"를 켜면 배열 위에 LUKS2(AES-XTS 512비트)를 얹고 그 안에 파일시스템을 만듭니다. 서버에 `cryptsetup`이 있어야 합니다. 이미 만든 풀은 바꿀 수 없습니다.

- 키는 무작위 256비트이며 서버의 `/etc/shnas/pool-keys/<풀 ID>.key`(root만 읽음)에 있습니다. 켤 때 에이전트가 이 키로 풀을 엽니다.
- 복구 파일에 넣기 위해 데이터 폴더의 `.shnas-pool-keys`에도 같은 키가 있습니다. 백업에는 들어가지 않습니다.
- 풀을 만들면 보안 점검이 복구 파일을 새로 만들라고 알립니다. 새 서버에서 `setup.py --recover`를 하면 키도 돌아옵니다.
- 쓰던 디스크로 만들면 옛 내용은 새 파일로 덮일 때까지 디스크에 남습니다. 민감한 내용이 있었다면 풀을 만들기 전에 디스크를 지우세요. SSD는 `blkdiscard`, 하드디스크는 `shred -n 1 -z`를 씁니다. 두 명령은 디스크의 모든 내용을 지웁니다.
- 풀을 지우며 "디스크의 RAID 서명까지 지우기"를 고르면 키도 모두 지웁니다. 그 뒤에는 아무도 내용을 읽을 수 없습니다.

**막는 것과 못 막는 것:** 디스크를 빼 가거나 버리거나 수리를 맡긴 경우를 막습니다. 키가 시스템 디스크에 있으므로 서버를 통째로 가져간 경우는 막지 못합니다. 그 경우까지 막으려면 개인 파일은 보안 폴더에 넣거나 시스템 디스크를 운영체제에서 암호화하세요.

직접 열기: `sudo cryptsetup open /dev/md127 풀이름`을 실행하고 키 파일의 글자 64개를 비밀번호로 넣습니다.

## 디스크 상태

`shnas-storage-health.timer`가 SMART와 mdadm 상태를 모으고, `storage_health.rs`가 경고를 만듭니다. 설치는 아래 "호스트 서비스 설치"를 따릅니다.

## 호스트 서비스 설치

컨테이너는 서버의 디스크를 볼 수 없으므로 디스크 상태, RAID 풀, 운영 경고는 서버에서 도는 작은 systemd 타이머가 맡습니다. 선택 사항이며, shNAS를 한 번 켠 뒤 설치합니다.

```sh
sudo python3 scripts/install_host_services.py                        # 앱 센터까지 모두
sudo python3 scripts/install_host_services.py --only storage-health  # 디스크 상태만
sudo python3 scripts/install_host_services.py --remove               # 제거. 데이터, 풀, 앱은 그대로 둠
```

데이터 폴더와 주소는 `.env`에서 읽어 `/etc/shnas/host.env`에 적습니다. `.env`를 바꾸거나 shNAS를 업데이트한 뒤에는 다시 실행하세요. SMART 정보는 `smartmontools`, RAID 풀은 `mdadm`, 암호화한 풀은 `cryptsetup-bin`(Debian, Ubuntu) 패키지가 필요합니다.

## 네이티브 스냅샷과 이름공간 이동

`storage_native.rs`는 btrfs·zfs 스냅샷 같은 네이티브 저장소 작업을 관리자 API(`/api/v2/admin/storage/native/*`)로 받아 준비(prepare)와 작업(job) 두 단계로 실행합니다. 실제 실행은 root 권한의 호스트 작업자가 맡고, 실행 직전에 마운트된 데이터셋을 다시 확인합니다. 같은 풀 안의 스냅샷은 독립 백업이 아니므로 별도 백업이 필요합니다.

`namespace_move*.rs`는 사용자·공유 폴더의 물리 위치를 다른 디스크로 옮깁니다(`/api/v2/admin/storage/moves/*`). 이름공간 ID는 그대로 두고 검증이 끝난 새 루트로 전환하며, 커널 수준에서 원본 쓰기를 막은 뒤에만 전환합니다. 원본은 전환 후에도 남겨 두고 삭제 API는 없습니다. 두 작업 모두 재인증이 필요합니다. 웹 화면은 `storage-native.js`, `storage-moves.js`입니다.

## 미리보기 캐시

`derivative_cache.rs`는 공개 미리보기 결과물을 용량 한도 안에서 보관합니다. 읽는 쪽이 파일 설명자를 잠그므로 정리 작업이 전송 중인 파일을 먼저 지우지 않습니다. 미리보기 요청은 `scheduler::work`의 `interactive.preview` 예산을 쓰고, 요청이 취소돼도 변환이 끝날 때까지 자리를 반납하지 않습니다.
