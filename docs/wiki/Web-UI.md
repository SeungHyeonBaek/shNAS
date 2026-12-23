# 웹 UI

웹 UI는 빌드 단계 없이 `web/`의 정적 파일로 제공합니다. 진입점은 `web/index.html`이고, 여기서 불러오는 스크립트만 실제로 쓰입니다. 파일 이름의 `rNNN`은 해당 스크립트가 처음 들어간 릴리스입니다.

## 페이지

파일, 앱 센터, 캘린더, 연락처, 설정, 관리, 휴지통이 한 화면 안의 페이지로 전환됩니다. 공유 페이지(`/s/`)와 Office·HWP·텍스트 편집기는 별도 HTML입니다.

## 주요 스크립트

| 파일 | 역할 |
| --- | --- |
| `app-ui-r217.js` | 앱 본체. API 호출, 화면 구성, 보안 폴더 암호화, 다국어 문자열 |
| `shnas.css` | 디자인 시스템. 웹 UI와 편집기 페이지의 유일한 스타일시트 |
| `ui-design-r220.js` | 빠른 실행(Ctrl+K)과 섹션 이동 |
| `app-center-r217.js` | 앱 센터 화면. 스타일은 `shnas.css`의 App Center 섹션 |
| `ui-overlays-r221.js` | 툴팁·팝오버 위치 계산(화면 밖으로 나가거나 글자를 가리지 않게) |
| `transfer-upload-r216.js`, `transfer-download-r216.js` | 전송 대기열 |
| `media-*`, `shnas-image-viewer*`, `shnas-player*` | 미디어 보기·재생 |
| `sw.js` | 서비스 워커. 앱 셸 캐시와 보안 폴더 스트리밍 |

## 필요할 때만 불러오는 화면

첫 화면에 없는 기능은 따로 떼어, 그 화면을 열 때 `loadUIFeature('이름')`으로 불러옵니다.

| 이름 | 파일 | 불러오는 때 |
| --- | --- | --- |
| `gallery` | `gallery-r215.js` | 갤러리 보기 |
| `media` | `media-experience-r215.js` | 동영상·음악 재생 |
| `actions` | `file-actions-r215.js` | 이동·복사·삭제 확인 |
| `admin` | `admin-panels-r215.js` | 관리 페이지 |
| `pools` | `storage-pools-r266.js` | 관리 페이지의 저장소 풀 |
| `pim` | `pim-r266.js` | 캘린더, 주소록 |
| `vault` | `vault-r276.js` | 보안 폴더를 열거나 만들 때. 경로 판별, 잠금, 열쇠는 `app-ui`에 있음 |

기능을 새로 떼어 낼 때는 다음 순서로 합니다.

1. 함수와 문구를 새 파일로 옮기고 `(()=>{ … window.ShNAS이름=Object.freeze({…}) })()`로 감쌉니다. `index.html`이 `data-i18n`으로 먼저 보여 주는 문구는 `strings-ko-r276.js`와 `strings-en-r276.js`에 둡니다.
2. `loadUIFeature`의 `files`와 `ready`, `web/sw.js`의 `OPTIONAL_UI`에 등록합니다.
3. `node scripts/web_names_test.js`로 두고 온 이름이 없는지 확인합니다. 화면 파일이 쓰는 이름 중 선언되지 않은 것이 있으면 실패합니다.
4. `scripts/on_demand_pages_browser.py`에 그 화면을 여는 단계를 추가합니다.

공통 문구는 `strings-ko-r276.js`와 `strings-en-r276.js`에 한 줄씩, 같은 순서로 넣습니다. 열 때 불러오는 화면의 문구는 그 화면 파일에 둡니다. 브라우저는 쓰는 언어의 파일만 먼저 받습니다. 언어를 추가하려면 `strings-xx-r276.js`를 만들고 `locale-r276.js`의 `STRING_FILES`, `sw.js`에 한 줄씩 추가합니다. `node scripts/web_texts_test.js`가 한쪽에만 있는 문구, 없는 문구를 부르는 코드, 아무도 쓰지 않는 문구를 막습니다.

HTML 문자열에는 `style="…"`를 쓰지 않습니다. 보안 정책(CSP)이 막아서 화면에 반영되지 않습니다. 클래스를 쓰거나 요소를 만든 뒤 `element.style`로 지정합니다.

`app-ui-r214`~`r216`, `app-media-r213`, `ui-details-r214`, `media-navigation-r213`은 지웠습니다. 이 파일을 검사하던 CI 단계와 테스트는 현재 파일(`app-ui-r217.js`, `ui-details-r215.js`, `media-navigation-r215.js`)을 검사합니다.

## 디자인 (r236)

r236에서 21개로 나뉘어 서로 덮어쓰던 스타일시트를 `web/shnas.css` 하나로 합쳤습니다. 차콜 사이드바, 종이색 작업면, 라임 강조색은 그대로이고, 색·간격·반경·그림자·글자 크기는 파일 맨 위의 토큰으로만 지정합니다.

- 섹션 순서: 토큰 → 기본 요소 → 버튼·폼 → 앱 셸 → 파일 목록·격자·갤러리 → 오버레이(토스트, 메뉴, 대화상자, 빠른 실행) → 페이지별 → 편집기 페이지 → 반응형 → 미디어
- 다크 모드는 `html[data-theme=dark]`, 시스템 설정을 따를 때는 `prefers-color-scheme`, 행 높이는 `html[data-density]`로 바뀝니다.
- 1280px 이상에서는 용량 패널이 목록 옆 열로 붙고, 960px 이하에서는 사이드바가 아이콘만 남고, 768px 이하에서는 서랍 메뉴와 하단 탭으로 바뀝니다.
- 보안 갤러리의 셀 크기(240px, 휴대폰 2열)는 `vaultGalleryMetrics()`의 계산과 맞춰야 합니다.
- `scripts/style_system_check.py`가 셸의 스타일시트가 하나인지, 참조되지 않는 CSS 파일이 없는지, 필수 토큰과 다크·모션·포커스 규칙이 있는지 검사합니다.

## 빠른 실행 (Ctrl+K)

`Ctrl+K`(macOS는 `⌘K`)나 사이드바의 "빠른 실행" 버튼으로 엽니다. 검색어를 입력하면 세 종류의 결과가 나옵니다.

- **파일에서 검색:** 입력한 검색어로 보관함 검색을 바로 실행합니다. Enter를 누르면 이 항목이 실행됩니다.
- **작업:** 새 폴더, 보기 전환, 각 페이지 이동처럼 화면에 있는 버튼을 그대로 누릅니다. 권한 때문에 숨겨진 버튼은 목록에도 나오지 않습니다.
- **설정·관리 항목:** 설정과 관리 페이지에 있는 섹션 제목과 설명에서 찾습니다(최대 8개). 선택하면 해당 페이지로 이동해 섹션으로 스크롤하고 잠깐 강조합니다. 새 섹션을 추가해도 따로 등록할 필요가 없습니다.

구현은 `web/ui-design-r220.js`에 있습니다. 서버에 새 요청을 보내지 않으며, 파일 내용이나 계정 정보를 따로 색인하지 않습니다.


## 섹션 이동

`window.shnasGoToSection(selector)`(`web/ui-design-r220.js`)는 대상 heading이 속한 설정 또는 관리 페이지로 전환하고, 맞지 않는 설정 필터를 지운 뒤 heading으로 스크롤하고 포커스를 옮깁니다. 이동한 섹션에는 `.design-command-target` 강조가 잠깐 표시됩니다. 빠른 실행, 운영 경고 배너의 버튼, 보안 점검(`loadAdvisor`)의 "바로 가기" 버튼이 모두 이 함수를 씁니다. 640px 미만에서는 경고 버튼이 전체 너비, 높이 44px로 바뀝니다.

## 설정·관리 화면의 탭
탭 목록과 구역을 나누는 규칙은 `web/ui-details-r215.js`의 `categories`에 있습니다. 구역은 첫 제목으로 분류하고, 어디에도 맞지 않으면 "고급" 탭에 나옵니다. 다른 화면에서 구역으로 보낼 때는 `shnasGoToSection('#제목-id')`를 씁니다. 필요한 탭이 함께 열립니다.

`scripts/settings_pages_browser.py`가 탭, 검색, 실행 취소, 영어 화면에 남은 한국어, 두 테마에서 읽기 어려운 글자(`scripts/page_contrast.py`)를 PC와 휴대폰 크기로 확인합니다. `scripts/web_styles_test.js`는 코드가 쓰는 클래스에 스타일이 있는지 확인합니다.

## 다국어

한국어와 영어 문자열은 `strings-ko-r276.js`와 `strings-en-r276.js`에 있고, 서버 오류 코드(`error.*`)마다 번역이 있습니다.
## 초기 설정 점검 (r232)

`web/setup-checklist-r232.js`는 관리자가 로그인하면 0.6초 뒤 설정 점검 창을 엽니다. 단계는 관리자 계정, 2단계 인증, 안전한 접속 주소(HTTPS), 백업 예약, 알림입니다. 저장소 풀 단계는 비어 있는 디스크가 두 개 이상이거나 풀이 이미 있을 때만 나옵니다.

- 상태는 `/api/v2/security/status`, `/api/v2/passkeys`, `/api/v2/admin/storage/pools`, `/api/v2/admin/backups`, `/api/v2/notifications/config`에서 읽습니다. 새 API나 서버 설정은 없습니다.
- 각 단계의 버튼은 `shnasGoToSection`으로 해당 섹션으로 이동한 뒤 기존 버튼(`#totpEnroll`, `#createPool`, `#createBackup`, `#notificationSettings`)을 누릅니다. 버튼이 준비될 때까지 최대 8초 기다립니다. 연 단계를 마치면 안내가 다시 열립니다. 권한 검사와 step-up 절차는 그대로 적용됩니다.
- 모든 단계가 끝났으면 자동으로 열지 않습니다. 닫으면 같은 세션 동안은 다시 열리지 않습니다. "다시 자동으로 열지 않기"를 체크하면 사용자별로 `localStorage`에 기억합니다.
- 관리자 MFA 정책 때문에 관리 API가 `admin-mfa-required`를 반환하면, 2단계 인증을 먼저 설정하라고 안내하고 관리자 단계는 잠긴 상태로 보여 줍니다.
- 관리 화면 상단의 "초기 설정 점검" 버튼으로 언제든 다시 열 수 있습니다. 스크립트에서는 `window.shnasOpenSetupChecklist()`를 호출합니다.
- 스타일은 `.design-command` 대화상자 형태를 따릅니다. 진행 막대와 완료 표시에는 라임 색을 씁니다. 560px 이하에서는 하단 시트로 열리고 버튼 높이는 44px입니다. reduced motion 설정을 존중합니다.
## 접근성 검사 (r233)

`axe-core` 4.10.2로 WCAG 2.1 A·AA 규칙을 핵심 화면에 돌립니다. 대상 화면은 로그인, 파일, 초기 설정 점검, 설정, 관리, 앱 센터, 휴지통, 캘린더, 주소록, Ctrl+K이고, 1440px와 390px 두 너비에서 검사합니다.

- 화면 밀도 메뉴의 `aria-checked`는 `[data-density]:not(html)`에만 붙입니다. `<html data-density>`에는 붙이지 않습니다.
- 캘린더는 행 요소가 없는 CSS 그리드라서 `role="group"`으로 노출합니다. 요일 머리글은 `aria-hidden`입니다. 날짜 버튼마다 날짜와 일정 개수를 이름으로 읽어 줍니다. 이 속성은 `ui-design-r220.js`에서 붙여서, 화면에 보이는 HTML은 바뀌지 않습니다.
- 스크롤되는 감사 로그와 네이티브 저장소 표는 키보드로 포커스할 수 있습니다.
- 앱 상태 표시("사용 중", "실패")는 밝은 테마와 어두운 테마 모두에서 대비 4.5:1 이상을 지킵니다.
## 레이아웃 검사 (r233)

`scripts/u3_layout_browser.py`는 로그인 화면과 핵심 화면 7개를 1440px와 390px에서 검사합니다. 다음 네 가지를 셉니다.

- 화면 밖으로 나간 컨트롤 (가로 스크롤 영역 안에 있는 것은 제외)
- 잘린 텍스트 (말줄임표나 줄 수 제한으로 의도한 것은 제외)
- 서로 겹친 컨트롤 (고정 위치 요소와 스크롤되는 내용 사이의 겹침은 제외)
- 모바일에서 32px보다 작은 터치 영역 (컨트롤과 라벨 중 큰 쪽으로 판단)

r233 기준으로 16개 화면 모두 0건입니다.
