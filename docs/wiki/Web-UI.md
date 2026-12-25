# 웹 화면

웹 화면은 빌드 과정 없이 `web/`의 파일을 그대로 내보냅니다. 프레임워크도, 번들러도, 패키지 설치도 없습니다. 파일을 고치고 새로 고치면 바로 보입니다.

이 문서는 화면이 어떤 순서로 뜨는지, 어디를 고쳐야 하는지, 고친 뒤 무엇을 확인하는지 설명합니다.

## 관련 코드

| 파일 | 하는 일 |
| --- | --- |
| `web/index.html` | 화면의 뼈대. 여기 적힌 스크립트만 처음에 불러옴 |
| `web/app-ui-r217.js` | 앱 본체. 상태, API 호출, 파일 목록, 뷰어, 업로드, 페이지 전환 |
| `web/settings-r296.js` | 설정 화면. 프로필, 연결한 컴퓨터, 내 팀 폴더와 그룹, 스냅샷, 알림 |
| `web/security-r296.js` | 2단계 인증, 복구 코드, 로그인한 기기, 중요한 작업 전 비밀번호 확인(`requestStepUp`) |
| `web/admin-forms-r296.js` | 관리 화면의 입력 창과 작은 부품. 목록은 `admin-panels-r215.js`가 그림 |
| `web/shnas.css` | 유일한 스타일시트 |
| `web/locale-r276.js` | 언어 고르기, 문구 찾기 |
| `web/sw.js` | 서비스 워커. 화면 파일 보관, 보안 폴더 재생, 알림 |
| `web/ui-design-r220.js` | 빠른 실행(Ctrl+K), 섹션으로 이동 |
| `web/ui-details-r215.js` | 설정과 관리 화면의 탭과 검색 |
| `web/start-guard-r272.js` | 덜 불러온 화면을 다시 불러오기 |
| `rust/src/server.rs` | 정적 파일 내보내기, 캐시 헤더 |
| `rust/src/auth.rs` | 보안 헤더(CSP) |

파일 이름의 `rNNN`은 그 파일이 처음 들어간 릴리스입니다. 내용을 고쳐도 이름은 바꾸지 않습니다. 새 버전인지는 주소 뒤의 `?v=`로 구분합니다.

## 화면이 뜨는 순서

```mermaid
flowchart TD
  A[index.html] --> B[shnas.css와 첫 스크립트]
  B --> C[locale-r276.js<br/>쓰는 언어의 문구만]
  C --> D[app-ui-r217.js]
  D --> E[사진, 저장소 등 나머지]
  E --> F[defer 스크립트<br/>앱 센터, 빠른 실행]
  F --> G{로그인했나}
  G -- 아니요 --> H[로그인 화면]
  G -- 예 --> I[주소에 적힌 페이지]
  I --> J[필요할 때<br/>loadUIFeature]
```

스크립트는 모듈이 아니라 보통 `<script>`입니다. 모든 파일이 하나의 전역 범위를 함께 쓰므로 순서가 중요합니다. 앞의 파일이 만든 이름을 뒤의 파일이 씁니다. `app-ui`가 쓰는 이름은 그보다 먼저 불러오는 파일에 있어야 합니다. 단, 함수 안에서 나중에 쓰는 이름은 뒤에 있어도 됩니다.

휴대폰이 Wi-Fi에서 모바일 데이터로 바뀌면 파일 일부를 받지 못할 수 있습니다. `web/start-guard-r272.js`가 이를 알아채 한 번 자동으로 다시 불러옵니다. 그래도 안 되면 "다시 불러오기" 단추를 보여 줍니다.

Office, 한글, 텍스트 편집기는 별도 HTML입니다. 공유 링크 페이지(`/s/`)도 따로입니다. [미리보기와 문서](Media-Documents.md)와 [공유와 게스트](Sharing.md)를 보세요.

### 답을 미리 묻기

스크립트를 다 받은 뒤에 서버에 물으면 그만큼 늦습니다. 그래서 지난번에 로그인한 브라우저에서는 `web/start-guard-r272.js`가 스크립트를 받는 동안 네 가지를 먼저 묻습니다. 계정, 폴더 목록, 마지막으로 본 파일 목록, 보안 폴더 요약입니다.

- `request()`가 같은 주소를 GET으로 물으면 미리 받은 답을 한 번만 씁니다. 8초가 지난 답은 버립니다.
- 물을 수 있는 주소는 정해져 있습니다. 브라우저에 남기는 것은 주소뿐이고, 답은 남기지 않습니다.
- 로그인 화면이 나오면 기록을 지웁니다. 게스트에게는 쓰지 않습니다.

### 관리 도구는 파일 다음에

저장소, 백업 위치, 앱 센터처럼 첫 화면에 필요 없는 스크립트 13개는 파일이 보인 다음에 받습니다. 설정과 관리 화면의 코드(`settings-r296.js`, `security-r296.js`, `admin-forms-r296.js`)도 여기에 있습니다. 목록은 `app-ui`의 `TOOL_FILES`입니다. 설정이나 관리 화면을 먼저 열면 바로 받습니다. 이 도구를 쓰는 코드는 `withTools()`로 기다립니다. 설정과 관리 화면은 자기 코드 3개(`PAGE_FILES`)만 기다리므로 다른 도구를 못 받아도 열립니다.

느린 휴대폰을 흉내 낸 조건에서 파일이 보일 때까지 약 0.86초에서 0.63초가 됐습니다.

## 필요할 때만 불러오기

처음부터 쓰지 않는 기능은 따로 떼어, 그 화면을 열 때 `loadUIFeature('이름')`으로 불러옵니다.

| 이름 | 파일 | 불러오는 때 |
| --- | --- | --- |
| `gallery` | `web/gallery-r215.js` | 갤러리 보기 |
| `media` | `web/media-experience-r215.js` | 동영상과 음악 재생 |
| `reasons` | `web/video-reasons-r307.js` | 재생하지 못하는 이유 |
| `actions` | `web/file-actions-r215.js` | 이동, 복사, 삭제 확인, 진행과 멈추기 |
| `admin` | `web/admin-panels-r215.js` | 관리 페이지 |
| `pools` | `web/storage-pools-r266.js` | 관리 페이지의 저장소 풀 |
| `kit` | `web/recovery-kit-r268.js` | 복구 파일 만들기 |
| `pim` | `web/pim-r266.js` | 캘린더, 주소록 |
| `vault` | `web/vault-r276.js` | 보안 폴더를 열거나 만들 때 |
| `pdf` | `web/pdf-tools-r296.js` | 파일 메뉴의 PDF 도구 |

`loadUIFeature`는 같은 파일을 한 번만 받고, 20초 안에 오지 않으면 실패로 봅니다. 실패하면 기록을 지우므로 다시 누르면 다시 시도합니다. 받은 뒤 `window.ShNAS…`가 실제로 있는지 확인합니다.

보안 폴더를 이렇게 떼었을 때 `app-ui`가 801KB에서 426KB로 줄었습니다. 첫 화면은 느린 휴대폰을 흉내 낸 조건에서 1.94초에서 1.64초가 됐습니다.

### 기능을 새로 떼는 순서

1. 함수와 그 화면의 문구를 새 파일로 옮기고 `(()=>{ … window.ShNAS이름=Object.freeze({…}) })()`로 감쌉니다. 밖에서 쓰는 함수만 내보냅니다.
2. `web/app-ui-r217.js`의 `loadUIFeature`에서 `files`와 `ready`에 등록합니다.
3. `web/sw.js`의 `OPTIONAL_UI`에 같은 주소를 넣습니다.
4. `node scripts/web_names_test.js`로 두고 온 이름이 없는지 봅니다.
5. `scripts/on_demand_pages_browser.py`에 그 화면을 여는 단계를 추가합니다.

보안 폴더의 경로 판별, 잠금, 열쇠는 `vault-r276.js`가 아니라 `app-ui`에 있습니다. 파일 목록과 페이지 전환이 이 상태를 항상 알아야 하기 때문입니다.

## 상태와 API 호출

상태는 `web/app-ui-r217.js`의 변수에 있습니다. 상태 관리 라이브러리는 없습니다.

| 변수 | 내용 |
| --- | --- |
| `me` | 로그인한 사람 |
| `capabilities` | 서버에서 켜져 있는 기능 |
| `currentPage` | 지금 페이지 |
| `scope`, `path` | 공간과 폴더 |
| `items`, `selected` | 목록과 고른 항목 |
| `sessionGeneration` | 로그인할 때마다 바뀌는 번호 |

- **페이지 전환:** `setPage(이름)`이 보일 페이지를 바꾸고 데이터를 읽습니다. 권한이 없는 페이지는 열지 않습니다. 서버도 같은 권한을 다시 확인합니다.
- **주소:** `page`, `scope`, `path`를 주소에 적어 둡니다. 새로 고치거나 뒤로 가도 같은 폴더가 열립니다.
- **API 호출:** `request()`와 `json()`을 씁니다. CSRF 토큰을 붙이고, 오류 코드를 문구로 바꾸고, 로그인이 풀리면 로그인 화면을 보여 줍니다. `fetch`를 직접 부르면 이 처리가 빠집니다.
- **늦은 응답:** 응답이 오기 전에 로그아웃하거나 다른 폴더로 갈 수 있습니다. 기다린 뒤에는 `sessionGeneration`과 `scope`, `path`가 그대로인지 확인하고 그립니다.
- **연결이 끊겼을 때:** 폴더 목록 같은 읽기 응답 몇 가지를 IndexedDB에 5분 동안 둡니다. 응답 하나는 2MiB까지이고, 개인정보 보호 모드에서는 저장하지 않습니다.

## 문구와 언어

한국어는 `web/strings-ko-r276.js`, 영어는 `web/strings-en-r276.js`에 있습니다. 한 줄에 하나씩, 같은 순서로 넣습니다. 브라우저는 쓰는 언어의 파일만 받습니다.

| 쓰는 곳 | 방법 |
| --- | --- |
| HTML | `data-i18n="키"`, `data-i18n-placeholder`, `data-i18n-label`, `data-tip-key` |
| 스크립트 | `t('키', 값…)` |
| 필요할 때 불러오는 화면 | 그 파일 안에 한국어와 영어를 함께 |

서버 오류는 `error.<코드>` 키로 번역합니다. 서버에 새 오류 코드를 만들면 두 파일에도 넣습니다.

언어를 추가하는 순서는 이렇습니다.

1. `strings-xx-r276.js`를 만듭니다. 기존 파일을 복사해 번역합니다.
2. `web/locale-r276.js`의 `STRING_FILES`와 `web/sw.js`의 `SHELL`에 한 줄씩 넣습니다.
3. `node scripts/web_texts_test.js`를 돌립니다. 이 시험은 한국어와 영어를 비교하므로 새 언어도 보게 고쳐야 합니다.

필요할 때 불러오는 화면과 `L('한국어','English')`처럼 쓰는 파일은 한국어와 영어만 압니다. 다른 언어에서는 영어가 나옵니다.

## 파일 버전과 캐시

화면 파일은 `/assets/이름?v=값`으로 부릅니다. `v`가 있으면 브라우저는 1년 동안 다시 묻지 않습니다. 그래서 내용을 바꾸면 `v`도 바꿔야 합니다. 바꾸지 않으면 이미 쓰던 사람은 옛 파일을 계속 봅니다.

| 파일 | 캐시 |
| --- | --- |
| `/`와 편집기 HTML | 저장하지 않음 |
| `/assets/…?v=…` | 1년, `immutable` |
| `v` 없는 `/assets/…` | 1시간 |
| `web/sw.js` | 매번 확인 |

손으로 맞출 필요는 없습니다. 아래 명령이 바뀐 파일을 찾아 `index.html`, `sw.js`, `app-ui`의 주소를 함께 고칩니다.

```sh
node scripts/asset_version_guard.js --base origin/master --bump 20261224-r280-이름
```

`--bump` 없이 돌리면 빠진 것이 있는지만 확인합니다. CI도 같은 검사를 합니다.

이미지를 만들 때 `scripts/precompress_assets.py`가 `.gz`와 `.br`을 미리 만듭니다. 서버는 브라우저가 받을 수 있는 것을 골라 줍니다.

### 서비스 워커

`web/sw.js`가 하는 일은 네 가지입니다.

- **화면 파일 보관:** `SHELL`의 파일을 설치할 때 모두 받고, `OPTIONAL_UI`는 처음 쓸 때 받습니다. 연결이 없어도 화면이 열립니다. API 응답은 보관하지 않습니다.
- **보안 폴더 재생:** 암호화된 동영상의 필요한 조각만 받아 풀어 줍니다. [보안 폴더](Vault.md)에 있습니다.
- **알림:** 탭이 닫혀 있어도 푸시 알림을 띄웁니다. [알림](Notifications.md)에 있습니다.
- **바뀐 버전 적용:** 새 워커는 바로 바뀌지만 페이지를 새로 고치지 않습니다. 올리던 파일이 끊기지 않게 하기 위해서입니다. 다음에 화면을 열 때 새 버전이 보입니다.

> **주의:** 실제로 없는 파일을 `SHELL`에 적으면 설치 전체가 실패합니다. `node scripts/r205_shell_asset_test.js`가 `index.html`과 맞는지, 파일이 있는지 확인합니다.

## 보안 정책이 막는 것

서버는 모든 화면에 엄격한 CSP를 붙입니다. 스크립트와 스타일은 같은 주소의 파일만 됩니다.

| 하지 않는 것 | 대신 |
| --- | --- |
| HTML 안의 `<script>` 코드, `onclick="…"` | 파일로 빼고 `addEventListener` |
| `style="…"` | 클래스, 또는 만든 뒤 `element.style` |
| 다른 주소의 스크립트, 글꼴 | `web/vendor/`에 넣기 |
| `eval` | 쓰지 않음 |

`style="…"`는 오류 없이 무시되므로 알아채기 어렵습니다. HTML 문자열에 사용자 값을 넣을 때는 `esc()`를 거칩니다. 될 수 있으면 `textContent`를 씁니다.

한글 편집기와 미리보기만 예외입니다. WebAssembly를 쓰고 iframe 안에서 열려야 하므로 조금 넓은 정책을 따로 줍니다(`embedded_viewer_headers`).

외부 코드는 `web/vendor/`에 있습니다. pdf.js, pptx-preview, rhwp입니다.

## 디자인

스타일은 `web/shnas.css` 하나입니다. 예전에는 21개 파일이 서로 덮어써서 고치기 어려웠습니다. 색, 간격, 둥근 정도, 그림자는 파일 맨 위의 토큰으로만 정합니다.

| 토큰 | 쓰는 곳 |
| --- | --- |
| `--paper`, `--panel`, `--sunken` | 바탕과 판 |
| `--ink`, `--muted`, `--faint` | 글자 |
| `--accent`, `--accent-text` | 강조 |
| `--danger`, `--warn`, `--ok`, `--info` | 상태 |
| `--line`, `--focus` | 경계와 포커스 |
| `--r-sm`, `--r`, `--r-lg` | 둥근 정도 |
| `--row-h`, `--thumb`, `--gutter` | 간격과 크기 |

- 파일의 순서는 토큰, 기본 요소, 단추와 입력, 앱의 틀, 파일 목록, 겹치는 창, 페이지별, 보안 폴더와 뷰어, 편집기, 화면 크기별, 미디어입니다.
- 어두운 모드는 `html[data-theme=dark]`입니다. 새 색은 밝은 값과 어두운 값을 함께 정합니다.
- 줄 높이는 `html[data-density]`(`compact`, `cozy`, `roomy`)로 바뀝니다.
- `!important`는 총 260개를 넘을 수 없습니다. 새로 쓰지 않습니다.

### 움직임

| 토큰 | 쓰는 곳 |
| --- | --- |
| `--t-fast` | 누르기, 색 바뀜 |
| `--t-enter` | 나타남 |
| `--t-exit` | 사라짐. 나타날 때보다 짧습니다 |
| `--ease` | 나타날 때의 속도 변화 |

- 열릴 때 움직이는 것은 닫힐 때도 움직입니다. `<dialog>`는 CSS만으로 됩니다(`@starting-style`, `allow-discrete`). 따로 할 일이 없습니다.
- 메뉴나 알림처럼 지우는 요소는 `node.remove()` 대신 `ShNASUX.leave(node)`를 씁니다. 사라지는 동안에는 누를 수 없고 `id`도 바로 없어집니다.
- 투명도와 위치만 움직입니다. 뒤를 흐리게 하는 효과(`backdrop-filter`)는 움직이는 동안 화면 전체를 다시 그리므로 위쪽 막대에만 씁니다.
- 관리와 설정 화면을 처음 열 때는 `showTogether()`가 여러 답을 모아 한 번에 보여 줍니다. 0.5초가 지나면 온 것부터 보여 줍니다.

| 화면 너비 | 바뀌는 것 |
| --- | --- |
| 1280px 이상 | 용량 판이 목록 옆에 붙음 |
| 960px 이하 | 왼쪽 메뉴가 아이콘만 남음 |
| 768px 이하 | 서랍 메뉴와 아래쪽 탭 |

보안 폴더 갤러리의 칸 크기(240px, 좁은 화면은 2열)는 CSS만 바꾸면 안 됩니다. 보이는 칸만 그리는 계산이 `web/vault-r276.js`의 `vaultGalleryMetrics()`에 따로 있습니다.

## 접근성

- 새 단추와 목록은 키보드로도 쓸 수 있어야 합니다. 포커스 표시(`:focus-visible`)를 없애지 않습니다.
- 아이콘만 있는 단추에는 `data-tip-key`를 답니다. 말풍선과 화면 낭독기 이름이 함께 생깁니다.
- 바뀐 내용은 `role="status"`, 오류는 `role="alert"`로 알립니다. 목록 전체에는 `aria-live`를 달지 않습니다. 폴더를 열 때마다 파일 이름을 모두 읽기 때문입니다. 개수와 결과만 짧은 줄로 알립니다.
- 탭과 선택 단추는 화살표 키로 고릅니다. `web/app-ui-r217.js`의 처리기 하나가 맡고, 쓸 곳을 그 안에 적습니다. 누르는 즉시 서버에 저장하는 단추(폴더 권한)는 넣지 마세요. 키 한 번으로 권한이 바뀝니다.
- 페이지를 옮기면 제목으로 포커스를 보냅니다.
- 움직임 줄이기(`prefers-reduced-motion`)를 켠 사람에게는 움직임을 빼고 보여 줍니다.
- 휴대폰의 단추는 44px을 기준으로 합니다.
- 글자의 대비는 `scripts/page_contrast.py`가 실제 화면에서 계산합니다. 3:1보다 낮으면 실패합니다.

캘린더는 줄 요소가 없는 CSS 격자라서 표가 아니라 묶음(`role="group"`)으로 알립니다. 날짜 단추가 날짜와 일정 개수를 읽어 줍니다.

## 설정과 관리 화면

두 화면은 주제별 탭으로 나눕니다. 탭과 나누는 규칙은 `web/ui-details-r215.js`의 `categories`에 있습니다. 구역의 첫 제목을 보고 나누며, 어디에도 맞지 않으면 "고급·활동"에 나옵니다. 따라서 새 구역을 빠뜨려도 사라지지 않습니다.

다른 곳에서 특정 구역으로 보낼 때는 `window.shnasGoToSection('#제목-id')`를 씁니다. 페이지와 탭을 열고, 그 제목으로 스크롤하고, 잠깐 강조합니다. 경고 배너의 단추와 보안 점검의 "바로 가기"도 이 함수를 씁니다.

### 빠른 실행

`Ctrl+K`(Mac은 `⌘K`)로 엽니다. 결과는 세 가지입니다.

- **파일에서 검색:** 입력한 말로 파일 검색을 엽니다.
- **작업:** 화면에 있는 단추를 대신 누릅니다. 권한이 없어 숨은 단추는 나오지 않습니다.
- **설정과 관리 항목:** 구역의 제목과 설명에서 8개까지 찾습니다. 새 구역도 따로 등록하지 않아도 나옵니다.

서버에 새 요청을 보내지 않고, 파일 내용이나 계정 정보를 따로 모으지 않습니다.

### 초기 설정 점검

관리자가 로그인하면 `web/setup-checklist-r232.js`가 남은 설정을 보여 줍니다. 관리자 계정, 2단계 인증, 안전한 접속 주소, 백업 예약, 알림을 확인합니다. 백업이 있으면 복구 파일도, 디스크가 충분하면 저장소 풀도 나옵니다.

각 단추는 원래 화면으로 옮긴 뒤 원래 단추를 누릅니다. 따라서 권한과 본인 확인이 그대로 적용됩니다. 모두 끝나면 자동으로 열리지 않습니다. 관리 화면의 "초기 설정 점검"이나 `window.shnasOpenSetupChecklist()`로 다시 엽니다.

## 고친 뒤 확인하기

빠른 검사는 서버 없이 돌립니다. `acorn`이 필요한 것이 있습니다.

| 명령 | 막는 것 |
| --- | --- |
| `node scripts/web_names_test.js` | 선언하지 않은 이름 |
| `node scripts/web_texts_test.js` | 한쪽 언어에만 있는 문구, 없는 문구, 쓰지 않는 문구 |
| `node scripts/web_styles_test.js` | 스타일이 없는 클래스 |
| `python3 scripts/style_system_check.py` | 두 번째 스타일시트, 빠진 토큰, 늘어난 `!important` |
| `node scripts/asset_version_guard.js` | 바꾸지 않은 `?v=` |
| `node scripts/r205_shell_asset_test.js` | 서비스 워커와 `index.html`의 차이 |

브라우저 시험은 임시 데이터로 실제 서버를 띄우고 실제 브라우저로 누릅니다. PC와 휴대폰 크기로 봅니다.

| 시험 | 확인하는 것 |
| --- | --- |
| `scripts/start_browser.py` | 처음 묻는 순서, 관리 도구를 나중에 받기, 열고 닫을 때의 움직임 |
| `scripts/settings_pages_browser.py` | 탭, 검색, 실행 취소, 남은 한국어, 대비 |
| `scripts/on_demand_pages_browser.py` | 캘린더, 주소록, 저장소 풀 |
| `scripts/file_list_browser.py` | 긴 파일 목록. 끊긴 쪽, 전체 선택, 다시 읽기, 보던 자리 |
| `scripts/passkey_browser.py` | 패스키 등록, 로그인, 삭제. 가상 인증 장치를 씀 |
| `scripts/upload_resume_browser.py` | 끊긴 연결, 만료된 세션, 닫힌 페이지 뒤에 이어지는 업로드와 화면 유지 |
| `scripts/batch_actions_browser.py` | 많은 파일을 옮기고 복사하고 지울 때의 진행, 멈추기, 실행 취소 |
| `scripts/video_reasons_browser.py` | 재생되지 않는 동영상의 이유, 다시 시도, 소리 없는 영상 |
| `scripts/calendar_apps_browser.py` | 캘린더를 휴대폰에 연결하는 안내, 휴대폰 앱이 보내는 요청 |
| `scripts/thumbnails_browser.py` | 미리보기 그림. 한 번에 부르는 수, 바쁜 서버, 다시 볼 때 |
| `scripts/gallery_viewer_browser.py` | 갤러리와 열린 파일 |
| `scripts/photo_library_browser.py` | 사진 화면 |
| `scripts/other_nas_browser.py` | 서버 두 대로 공유, 수락, 열기, 끝내기 |
| `scripts/vault_browser.py` | 보안 폴더. 서버에 남는 것도 검사 |
| `scripts/recovery_kit_browser.py` | 복구 파일 만들기 |

```sh
cd scripts
python3 settings_pages_browser.py --binary ../rust/target/debug/shnas --web ../web --channel chrome
```

같은 시험을 iPhone과 Mac의 엔진인 WebKit과 Firefox에서도 돌립니다. `scripts/other_browsers.py`가 두 엔진이 다른 점을 대신 맞추므로 시험을 따로 쓰지 않습니다.

```sh
python3 -m playwright install --with-deps webkit firefox
python3 other_browsers.py --binary ../rust/target/debug/shnas --web ../web
```

리눅스용 WebKit으로 하는 시험이라 실제 iPhone의 Safari와 똑같지는 않습니다. 손가락 두 개로 하는 동작은 Chromium에서만 봅니다. 창을 닫을 때의 움직임은 Chromium 계열에만 있고, Safari와 Firefox에서는 바로 닫힙니다.

`--shots 폴더`를 붙이면 화면 그림을 남기는 시험도 있습니다. 전체 시험은 [개발과 시험](Development.md)에 있습니다.

## 알려진 한계

- `web/app-ui-r217.js`는 아직 약 310KB이고 4천 줄 가까이 됩니다. 파일 목록, 뷰어, 공유, 업로드가 함께 있습니다.
- 전역 범위를 함께 쓰므로 파일 사이의 의존은 이름 검사로만 확인합니다. 타입 검사는 없습니다.
- `setPage`처럼 뒤에서 다시 감싸는 함수가 있습니다. 고칠 때는 같은 이름을 모두 찾아야 합니다.
- 텍스트와 한글 편집기 화면의 문구는 한국어뿐입니다.
