# 개인정보처리방침 / Privacy Policy

[한국어](#한국어) · [English](#english)

## 한국어

시행일: 2026년 12월 22일

shNAS는 각자 자신의 서버에 설치해 쓰는 오픈소스 NAS입니다. 각 shNAS 서버는 그 서버를 설치한 사람(운영자)이 관리합니다. Google 계정 연결은 선택 사항이며, 연결로 얻은 데이터는 운영자의 서버와 Google 사이에서만 오갑니다. shNAS 프로젝트 개발자에게는 전송되지 않습니다.

### Google 데이터를 쓰는 곳

| 기능 | 접근하는 데이터 | 목적 |
| --- | --- | --- |
| Google Drive 백업 | shNAS 화면에서 연결하면 shNAS가 직접 만든 파일에만 접근할 수 있습니다. 운영자가 서버의 rclone 설정으로 직접 연결하면 Google이 Drive 전체 권한을 부여할 수 있지만, shNAS는 백업 폴더 안의 파일에만 씁니다. | 백업 저장, 확인, 복원, 오래된 백업 정리 |
| Google 캘린더 동기화 | 캘린더 목록과 일정 | shNAS 캘린더와 일정을 양방향으로 동기화 |

### 보관과 보호

- 백업 내용은 Google Drive로 보내기 전에 운영자의 서버에서 암호화합니다.
- 캘린더 로그인 토큰은 암호화해 운영자의 서버에 저장합니다.
- 백업용 로그인 토큰은 운영자의 서버에서 권한이 제한된 설정 파일에 저장합니다.
- Google 데이터를 판매하거나 광고, 인공지능 모델 학습에 쓰지 않으며 제3자에게 제공하지 않습니다.

shNAS가 Google API에서 받은 정보를 사용하고 이전하는 방식은 제한적 사용 요건을 포함한 [Google API 서비스 사용자 데이터 정책](https://developers.google.com/terms/api-services-user-data-policy)을 따릅니다.

### 연결 해제와 삭제

- 캘린더 연결을 해제하면 저장된 토큰과 동기화된 Google 캘린더가 shNAS에서 삭제됩니다. Google에 있는 원본 일정은 그대로 남습니다.
- Drive 백업은 예약을 지우고 Drive에서 백업 폴더를 삭제하면 됩니다.
- [Google 계정의 연결 관리](https://myaccount.google.com/connections)에서 언제든 접근 권한을 취소할 수 있습니다.

### 문의

이용 중인 서버의 데이터는 그 서버의 운영자에게 문의하세요. 이 문서에 관한 문의는 [GitHub Issues](https://github.com/SeungHyeonBaek/shNAS/issues)에 남겨 주세요.

## English

Effective December 22, 2026

shNAS is an open-source NAS that people install on their own servers. Each shNAS server is run by the person who installed it (the operator). Connecting a Google account is optional. Data obtained through that connection moves only between the operator's server and Google. It is not sent to the shNAS project developers.

### Where Google data is used

| Feature | Data accessed | Purpose |
| --- | --- | --- |
| Google Drive backup | When connected from the shNAS screen, only files that shNAS itself created. If the operator connects Drive through the server's own rclone configuration, Google may grant access to the whole Drive, but shNAS uses it only for files in the backup folder. | Store, verify, restore and clean up backups |
| Google Calendar sync | Calendar list and events | Two-way sync with shNAS calendars |

### Storage and protection

- Backup contents are encrypted on the operator's server before they are sent to Google Drive.
- Calendar sign-in tokens are stored encrypted on the operator's server.
- The backup sign-in token is stored in a configuration file with restricted permissions on the operator's server.
- Google data is not sold, used for advertising, used to train AI models, or provided to third parties.

shNAS's use and transfer of information received from Google APIs adheres to the [Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy), including the Limited Use requirements.

### Disconnecting and deleting

- Disconnecting a calendar deletes the stored tokens and the synced Google calendars from shNAS. The original events stay in Google.
- To stop Drive backups, delete the schedule and then delete the backup folder in Drive.
- You can revoke access at any time in your [Google Account connections](https://myaccount.google.com/connections).

### Contact

For data on a server you use, contact that server's operator. For questions about this document, open a [GitHub issue](https://github.com/SeungHyeonBaek/shNAS/issues).
