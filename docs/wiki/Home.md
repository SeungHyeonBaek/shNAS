# shNAS 위키

shNAS의 구현과 기능을 영역별로 정리한 문서입니다. 각 페이지는 실제 소스 경로를 함께 적어 두었으므로, 내용이 코드와 다르면 코드가 기준입니다.

## 시작하기

| 페이지 | 내용 |
| --- | --- |
| [아키텍처](Architecture.md) | 컨테이너 구성, 요청 흐름, 데이터 위치 |
| [설정](Configuration.md) | `NAS_*` 환경 변수와 기본값 |
| [다른 NAS와 비교](Comparison.md) | Synology, TrueNAS와 다른 점과 아직 부족한 점 |
| [개발과 테스트](Development.md) | 빌드, 테스트, CI, 기여 절차 |

## 기능

| 페이지 | 내용 |
| --- | --- |
| [인증과 보안](Auth-Security.md) | 비밀번호, TOTP, 패스키, OIDC, LDAP, 세션, 속도 제한 |
| [파일과 업로드](Files-Uploads.md) | 파일 목록·변경, 재개 가능한 업로드, 압축, 휴지통, 버전 |
| [공유와 게스트](Sharing.md) | 공유 링크, 업로드 요청, 게스트 편집, OCM 연합 |
| [보안 폴더](Vault.md) | 브라우저 종단 암호화 폴더 |
| [미디어와 문서](Media-Documents.md) | 갤러리, 썸네일, Office·HWP·PDF·텍스트 편집 |
| [검색](Search.md) | 파일 카탈로그와 전문 검색 |
| [프로토콜](Protocols.md) | WebDAV, CalDAV, CardDAV, SMB, Google 캘린더 |
| [스냅샷·백업·복구](Recovery.md) | 스냅샷, 암호화 백업, 복구 훈련 |
| [저장소](Storage.md) | 파일시스템 백엔드, RAID 풀, 디스크 상태 |
| [앱 센터와 애드온](App-Center.md) | 공식 카탈로그, 로컬 애드온, 백신 |
| [알림](Notifications.md) | 웹 푸시, 메일, 댓글·멘션 |
| [클라이언트](Clients.md) | Android 앱, 동기화 CLI, 데스크톱 동기화 |
| [웹 UI](Web-UI.md) | 페이지 구성, 스크립트, 디자인 시스템 |

## 운영

| 페이지 | 내용 |
| --- | --- |
| [업데이트와 릴리스 서버](Updates.md) | shnas.cloud 서명 업데이트, 적용·롤백 |
| [운영과 런북](Operations.md) | 작업자, 준비 상태, 관측, 런북 목록 |
| [API 참조](API.md) | 라우트 그룹 전체 목록 |
