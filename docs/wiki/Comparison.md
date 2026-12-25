# 다른 NAS와 비교

2026년 12월에 Synology DSM 7.4 사양 문서와 TrueNAS 25.10 문서를 읽고 정리했습니다. 문서에서 확인하지 못한 것은 "확인 못 함"이라고 적었고, 없다는 뜻이 아닙니다. shNAS 칸은 이 저장소의 코드와 시험을 기준으로 합니다. 세 제품을 같은 기기에서 돌려 속도를 재지는 않았습니다.

## 어떤 사람에게 맞는가

- **shNAS**: 이미 있는 리눅스 PC나 서버를 그대로 쓰면서 파일, 사진, 문서 편집, 공유, 백업을 한 화면에서 쓰고 싶은 개인과 소규모 팀.
- **Synology**: 전용 기기를 사고, 여러 해 검증된 제품과 고객 지원, iPhone 앱이 필요한 사람.
- **TrueNAS**: ZFS로 큰 디스크 묶음을 직접 관리하거나 가상 머신과 서버에 블록 저장소를 주는 사람.

## 설치와 기기

| | shNAS | Synology DSM 7.4 | TrueNAS 25.10 |
| --- | --- | --- | --- |
| 필요한 기기 | 64비트 x86 또는 ARM 리눅스, 설치할 때 메모리 3GB. 기본 기능만 켜면 약 100MB 사용 | 기능마다 지원 모델이 다름 | x86-64, 메모리 8GB 이상, 부팅용 디스크 [T1] |
| 설치 방식 | 쓰던 리눅스에 명령 하나 | 확인 못 함 | 전용 운영체제로 설치 [T2] |
| 라이선스 | MIT, 모든 코드 공개 | 확인 못 함 | 미들웨어 저장소는 LGPL-3.0 [T3] |
| 업데이트가 실패하면 | 이전 버전과 DB로 자동 복귀 | 확인 못 함 | 이전 부팅 환경을 골라 재시작 [T4] |

## 파일을 여는 방법

| | shNAS | Synology DSM 7.4 | TrueNAS 25.10 |
| --- | --- | --- | --- |
| 웹에서 파일 관리와 공유 링크 | 있음. 비밀번호, 기한, 횟수 제한. 관리자가 규칙을 정함 | 있음. 비밀번호와 기한 [S1] | 확인 못 함. Nextcloud 같은 앱으로 가능 [T5] |
| SMB(네트워크 드라이브) | 있음. 서명 필수, 암호화 지원 | 있음. 서명과 암호화는 고급 설정 [S2] | 있음 [T6] |
| WebDAV | 있음 | 있음 [S3] | 앱으로 가능 [T5] |
| 다른 NAS의 사용자와 공유 | 있음. Open Cloud Mesh, shNAS끼리만 시험함 | 확인 못 함 | 확인 못 함 |
| NFS | 있음. NFSv3, 공유 폴더와 팀 폴더 | 있음 [S2] | 있음 [T6] |
| **iSCSI 같은 블록 저장소** | **없음** | 확인 못 함 | 있음 [T6] |
| SFTP | 있음. 비밀번호와 SSH 키 | 있음 [S2] | 확인 못 함 |
| rsync 받기 | 있음. SSH로만 | 있음 [S2] | 확인 못 함 |
| **FTP 서버** | **없음** | 있음 [S2] | 있음 |
| DLNA(TV로 재생) | 있음. 형식 변환 없음 | 있음 [S4] | 확인 못 함 |

## 사진, 문서, 일정

| | shNAS | Synology DSM 7.4 | TrueNAS 25.10 |
| --- | --- | --- | --- |
| 찍은 날짜별 사진 | 있음 | 있음 [S5] | Immich 같은 앱으로 가능 [T5] |
| 앨범 | 있음. 공유 폴더의 앨범은 함께 채움 | 있음. 조건으로 자동 분류하는 앨범도 있음 [S5] | 앱에 따라 다름 |
| 찍은 장소로 보기 | 도시별, 지도. 외부 지도 서비스를 쓰지 않는 대신 거리와 건물은 없음 | 지도로 있음 [S5] | 앱에 따라 다름 |
| **얼굴 인식** | **없음** | 있음. 일부 모델 [S5] | 앱에 따라 다름 |
| 휴대폰 사진 자동 백업 | Android | iOS, Android [S5] | 앱에 따라 다름 |
| 브라우저에서 Office 편집 | OnlyOffice로 원본 docx, xlsx, pptx를 바로 편집 | 있음. 가져오기와 내보내기 [S6] | Collabora 같은 앱으로 가능 [T5] |
| 한글(HWP, HWPX) 편집 | 있음 | 문서에 없음 [S6] | 확인 못 함 |
| 캘린더, 주소록(CalDAV, CardDAV) | 있음 | 있음 [S7] | 앱에 따라 다름 |
| **iPhone 앱** | **없음**. 홈 화면에 추가하는 웹 앱만 | 있음 | 확인 못 함 |

## 보안

| | shNAS | Synology DSM 7.4 | TrueNAS 25.10 |
| --- | --- | --- | --- |
| 2단계 인증 | TOTP, 패스키 | TOTP, 승인 로그인, 보안 키 [S8] | TOTP [T7] |
| 외부 계정 | OIDC, LDAP | OIDC, SAML, LDAP, AD [S8] | AD, LDAP [T8] |
| 서버도 못 읽는 폴더 | 있음(브라우저에서 암호화) | 문서에 없음. 폴더 암호화는 있음 [S9] | 데이터세트 암호화 [T9] |
| 디스크 암호화 | RAID 풀마다 AES-XTS(LUKS2). 키는 복구 파일에 보관. 시스템 디스크는 운영체제에서 | 공유 폴더별 AES-256 [S9] | AES-256-GCM [T9] |
| 지울 수 없는 스냅샷 | 있음(기한 잠금) | 일부 모델 [S10] | 삭제 방지 표시 [T10] |
| 백신 | ClamAV. 검사 안 된 파일은 밖으로 주지 않음 | ClamAV [S11] | 확인 못 함 |

## 백업

| | shNAS | Synology DSM 7.4 | TrueNAS 25.10 |
| --- | --- | --- | --- |
| 보낼 곳 | 다른 디스크, 다른 shNAS, SFTP, WebDAV, S3 호환, Google Drive 등 | 외장 디스크, 다른 Synology, rsync, C2, S3, Azure 등 [S12] | ZFS 복제, rsync, 여러 클라우드 [T11] |
| 보내기 전에 암호화 | 항상 | 선택 [S12] | 선택 [T11] |
| 새 기기에 되살리기 | 아무 리눅스에서나 복구 파일 하나로 | 시스템 전체는 같거나 더 새로운 모델에 [S12] | 설정 파일로 부팅 디스크 재구성 [T1] |

## 저장 장치

shNAS의 자가 복구 미러는 모든 파일을 두 디스크에 두고, 매달 검사해 망가진 쪽을 스스로 고칩니다. 크기가 다른 디스크를 섞고 하나씩 늘릴 수 있습니다. 디스크 두 개의 고장까지 견디려면 mdadm의 RAID 6을 쓰는데, **이때는 어느 쪽이 망가졌는지 가려 고치는 기능이 없습니다.** 그 둘을 함께 하는 ZFS의 RAID-Z2가 필요하거나 많은 디스크를 묶는 것이 가장 중요하다면 TrueNAS가 낫습니다.

## 아직 부족한 것

1. iPhone 앱, 사진의 얼굴 인식
2. FTP 서버, iSCSI, TV에 맞춘 동영상 변환
3. 다른 제품만큼 많은 사람이 오래 쓴 기록. 외부 보안 감사도 받지 않았습니다.

## 출처

- S1 [Synology Drive](https://www.synology.com/en-us/dsm/7.4/software_spec/synology_drive), S2 [파일 서비스](https://www.synology.com/en-us/dsm/7.4/software_spec/file_services_protocols), S3 [WebDAV](https://www.synology.com/en-us/dsm/7.4/software_spec/webdav), S4 [Media Server](https://www.synology.com/en-us/dsm/7.4/software_spec/media_server)
- S5 [Synology Photos](https://www.synology.com/en-us/dsm/7.4/software_spec/synology_photos), S6 [Office](https://www.synology.com/en-us/dsm/7.4/software_spec/office), S7 [Calendar](https://www.synology.com/en-us/dsm/7.4/software_spec/calendar)와 [Contacts](https://www.synology.com/en-us/dsm/7.4/software_spec/contacts)
- S8 [로그인 보호](https://www.synology.com/en-us/dsm/7.4/software_spec/signin_protection)와 [SSO Server](https://www.synology.com/en-us/dsm/7.4/software_spec/sso_server), S9 [공유 폴더](https://www.synology.com/en-us/dsm/7.4/software_spec/shared_folders), S10 [Snapshot Replication](https://www.synology.com/en-us/dsm/7.4/software_spec/snapshot_replication), S11 [Antivirus Essential](https://www.synology.com/en-us/dsm/7.4/software_spec/antivirus_essential), S12 [Hyper Backup](https://www.synology.com/en-us/dsm/7.4/software_spec/hyper_backup)
- T1 [하드웨어 안내](https://www.truenas.com/docs/scale/25.10/gettingstarted/scalehardwareguide/), T2 [설치](https://www.truenas.com/docs/scale/25.10/gettingstarted/install/installingscale/), T3 [truenas/middleware](https://github.com/truenas/middleware), T4 [부팅 환경](https://www.truenas.com/docs/scale/25.10/scaletutorials/systemsettings/managebootenvironscale/)
- T5 [앱 목록](https://apps.truenas.com/), T6 [공유](https://www.truenas.com/docs/scale/25.10/scaletutorials/shares/), T7 [2단계 인증](https://www.truenas.com/docs/scale/25.10/scaletutorials/systemsettings/advanced/manageglobal2fascale/), T8 [디렉터리 서비스](https://www.truenas.com/docs/scale/25.10/scaletutorials/credentials/directoryservices/)
- T9 [암호화](https://www.truenas.com/docs/scale/25.10/scaletutorials/datasets/encryptionscale/), T10 [스냅샷](https://www.truenas.com/docs/scale/25.10/scaletutorials/datasets/managesnapshotsscale/), T11 [데이터 보호](https://www.truenas.com/docs/scale/25.10/scaletutorials/dataprotection/)와 [Cloud Sync](https://www.truenas.com/docs/scale/25.10/scaletutorials/dataprotection/cloudsynctasks/)
