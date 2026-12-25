# 미리보기와 문서

파일을 내려받지 않고 썸네일과 미리보기로 보고, 문서를 브라우저에서 고치는 기능입니다. 낯선 파일을 여는 변환기는 격리한 프로세스에서 돌리고, 결과는 원본과 따로 보관합니다.

찍은 날짜별 사진과 앨범은 [사진과 앨범](Photos.md)에, 문서의 내용으로 찾는 기능은 [검색](Search.md)에 있습니다.

## 관련 코드

| 파일 | 하는 일 |
| --- | --- |
| `rust/src/media.rs` | 사진과 동영상 확인, 썸네일 만들기 |
| `rust/src/documents.rs` | 파일 목록 썸네일, 문서 미리보기, 압축 파일 |
| `rust/src/docrender.rs` | 문서 변환 서비스 (`docrender` 컨테이너) |
| `rust/src/render_process.rs` | 변환기 실행과 한도 |
| `rust/src/renderer_sandbox.rs` | 변환기가 볼 수 있는 파일과 쓸 수 있는 기능 막기 |
| `rust/src/derivative_cache.rs` | 게스트와 공유 링크용 미리보기 캐시 |
| `rust/src/editors.rs` | Office, 한글, 텍스트 편집 |
| `rust/src/office_sessions.rs` | 열려 있는 Office 문서와 저장할 파일 |
| `rust/src/pdf_tools.rs` | PDF 도구 |

## 어디에서 만드나

```mermaid
flowchart LR
  B[브라우저] --> W[web]
  W -- 사진, 동영상 --> F[ffmpeg<br/>격리한 프로세스]
  M[media-worker] -- 갤러리 썸네일 --> F
  W -- 문서, RAW, 압축 --> D[docrender<br/>LibreOffice 등]
  W -- PDF 도구 --> P[pdf-engine]
  B -- 편집 화면 --> O[office<br/>OnlyOffice]
  O -- 저장 결과 알림 --> W
```

`docrender`, `pdf-engine`, `office`에는 사용자의 폴더를 연결하지 않습니다. 필요한 파일의 내용만 요청에 담아 보냅니다.

## 썸네일

긴 변이 320픽셀인 JPEG입니다. 파일 목록, 갤러리, 사진 화면, 지도, 장소가 모두 `GET /api/v2/files/thumbnail` 하나를 씁니다.

| 만드는 곳 | 대상 | 보관할 때의 이름 |
| --- | --- | --- |
| `web` | 사진(jpg, png, webp, heic, gif, avif, bmp, tiff, dng), 동영상(mp4, mov, m4v, 3gp, webm, mkv, avi) | 경로, 크기, 수정 시각 |
| `docrender` | 문서, PDF, 텍스트, 카메라의 원본 사진, 그 밖의 그림. 문서 미리보기를 설치했을 때만 | 내용의 해시 |

`docrender`가 있으면 tiff와 dng도 거기서 만듭니다. 더 많은 종류를 읽기 때문입니다. 사진과 문서는 256MB, 동영상은 8GB까지입니다.

1. 만들어 둔 것이 그 공간의 `.thumbs/`에 있으면 바로 보냅니다. 변환 자리를 기다리지 않으므로 서버가 바빠도 빠릅니다. 브라우저도 일주일 동안 보관합니다.
2. 없으면 변환 자리를 1초까지 기다렸다가 만듭니다. 자리가 없으면 503입니다.
3. 파일이 바뀌면 이름과 주소가 달라지므로 낡은 그림이 나오지 않습니다.

게스트에게는 백신 검사를 마친 사본으로 만든 그림만 보냅니다. 보관하는 곳도 다릅니다.

### 화면에서 부르는 방법

`web/thumbnails-r303.js`가 모든 화면의 그림을 맡습니다.

- 화면 근처에 온 것만 한 번에 6개까지 부릅니다. 방금 스크롤해서 온 곳이 먼저입니다. 부르기 전에 지나간 것은 뺍니다.
- 사진을 크게 연 동안에는 부르지 않습니다. 연결을 그 사진이 다 씁니다.
- 서버가 바쁘면 0.8초, 2.5초, 7초, 15초, 그다음은 30초마다, 모두 12번까지 다시 부릅니다. 화면에서 멀어지면 멈춥니다. 지원하지 않거나 망가진 파일이면 다시 부르지 않습니다.
- 그림을 만들 수 없는 파일은 1MB 이하일 때만 원본을 보여 줍니다. 서버가 바쁘다고 원본을 통째로 받지는 않습니다.

`POST /api/v2/media/derivatives`는 같은 그림을 `media-worker`에서 만드는 예전 길입니다. 화면은 이제 쓰지 않습니다. 작업 대기열은 [백그라운드 작업](Background-Jobs.md)에 있습니다.

### 만드는 방법

- HEIC와 HEIF는 `heif-convert`로 JPEG로 바꾼 뒤 `ffmpeg`로 줄입니다. 나머지는 `ffmpeg`만 씁니다.
- 동영상은 1초 지점의 장면을 씁니다. 안 되면 첫 장면을 씁니다.
- 사진은 임시 폴더에 복사본을 만들어 읽기 전용으로 줍니다. 하드 링크는 쓰지 않습니다. 변환기가 원본에 손댈 수 있기 때문입니다.
- 동영상은 복사하지 않습니다. 서버가 읽기 전용으로 연 파일을 `ffmpeg`의 표준 입력으로 넘깁니다. 필요한 부분만 읽으므로 큰 영화도 금방 됩니다. 변환기는 샌드박스 안에 있어서 그 파일을 쓰기로 다시 열거나 권한, 시각, 속성을 바꾸지 못합니다. 읽기 전용으로 연 파일도 바꿀 수 있는 `ioctl` 요청은 터미널과 파이프에 쓰는 7가지만 남기고 막습니다. 만드는 동안 파일이 바뀌면 결과를 버립니다.
- 그림을 만들 수 없던 파일은 10분 동안 다시 시도하지 않습니다. 시간이 모자랐거나 변환기가 강제로 끝났으면 1분입니다. 파일이 바뀌면 바로 다시 합니다.
- `ffmpeg`는 받은 파일만 열 수 있습니다. 네트워크 주소나 다른 파일을 가리키는 재생 목록은 열지 않습니다.
- 결과가 JPEG인지 확인한 뒤 이름을 바꿔 한 번에 넣습니다.

### 받는 형식

사진과 동영상으로 다루는 확장자는 14개입니다. jpg, jpeg, png, webp, heic, heif, dng, mp4, mov, m4v, 3gp, 3gpp, webm, mkv입니다. 확장자만 믿지 않고 파일의 첫 부분을 봅니다.

| 오류 | 뜻 |
| --- | --- |
| `unsupported-media` | 받지 않는 형식 |
| `invalid-media` | 내용이 확장자와 다름 |
| `polyglot-media` | 그림이면서 ZIP이나 HTML로도 읽히는 파일 |
| `media-source-changed` | 만드는 사이에 원본이 바뀜 |

## 동영상

동영상은 다른 형식으로 바꾸지 않습니다. 원본을 필요한 부분만 나눠 보냅니다(`GET /api/v2/files/preview`, Range). 그래서 재생할 수 있는지는 브라우저가 정합니다. 브라우저가 모르는 코덱은 재생되지 않으므로 내려받아 다른 플레이어로 봅니다.

재생하지 못하면 이유를 화면에 말하고 내려받기와 다시 시도를 보여 줍니다(`web/video-reasons-r307.js`). 그때만 `GET /api/v2/files/video-info`로 무엇이 들어 있는지 묻습니다. 서버는 격리된 `ffprobe`로 파일의 앞부분만 읽고, 재생할 수 있는지는 브라우저의 `canPlayType`으로 정합니다. 화면은 나오는데 소리 형식을 몰라 조용한 영상도 알려 줍니다.

- 재생 화면은 직접 만든 플레이어입니다(`web/shnas-player-r215.js`). 브라우저마다 기본 단추가 다르고 전체 화면 동작이 겹치기 때문입니다.
- 동영상과 이름이 같은 자막(`srt`, `smi`, `vtt`)이 옆에 있으면 저절로 나옵니다. `영화.ko.srt`처럼 언어를 적은 것도 찾고, 화면의 언어와 같은 것을 먼저 고릅니다. 한 `smi`에 여러 언어가 있어도 같습니다. `영화.2.srt`처럼 언어가 아닌 말이 붙으면 목록에만 넣습니다. 끄면 다음 영상에서도 꺼져 있습니다. `GET /api/v2/files/subtitles`는 이름만 알려 주고, 읽고 해석하는 일은 브라우저가 합니다(`web/media-experience-r215.js`). UTF-8이 아니면 예전 한국어 인코딩(CP949)으로 읽습니다. 글자만 쓰고 HTML은 버립니다. 게스트와 보안 폴더에서는 찾지 않습니다.
- 내 기기의 자막 파일도 골라 붙일 수 있습니다. 4MiB까지이고 서버로 보내지 않습니다.
- 보안 폴더의 동영상은 서비스 워커가 조각마다 풀어서 재생합니다. [보안 폴더](Vault.md)를 보세요.

## 문서 미리보기

| 파일 | 보여 주는 방법 |
| --- | --- |
| PDF | 브라우저 안의 pdf.js |
| docx, xlsx, pptx, odt 등 | `docrender`가 PDF로 바꿈 |
| hwp, hwpx | 브라우저 안의 rhwp (`web/hwp-preview.js`) |
| HEIC, HEIF | 서버가 직접 JPEG로 바꿈. 너비 2048픽셀까지 |
| RAW, PSD, TIFF 등 | `docrender`가 JPEG로 바꿈. 긴 변 1600픽셀 |
| 텍스트, 코드 | 그대로. 화면에서는 512KiB까지 |
| zip, 7z, rar, tar, iso 등 | 안의 목록과 파일 하나씩 |

바꾼 결과는 그 공간의 `.previews/`에 둡니다. 이름이 내용의 SHA-256이라서 파일 이름을 바꿔도 다시 만들지 않습니다.

### docrender

`docrender`는 문서를 바꾸는 별도 서비스입니다. LibreOffice, ImageMagick, bsdtar, OCR이 들어 있습니다. 파일을 받아 결과만 돌려주고 아무것도 저장하지 않습니다. `NAS_DOCRENDER_SECRET`이 맞는 요청만 받습니다.

| 경로 | 결과 |
| --- | --- |
| `/render/pdf`, `/render/pptx` | 문서를 PDF나 PPTX로 |
| `/render/image`, `/render/thumbnail` | 그림 |
| `/render/archive`, `/render/member` | 압축 파일의 목록, 그 안의 파일 하나 |
| `/render/text` | 검색에 쓸 글자. OCR 포함 |

한 번에 두 개를 변환하고, 검색용 글자 뽑기는 따로 두 개를 합니다. 색인을 만드는 동안에도 미리보기가 밀리지 않습니다. 자리가 없으면 503 `render-busy`로 답합니다. 매크로와 외부 링크는 설정으로 꺼 두었습니다.

### 압축 파일

`GET /api/v2/files/archive-list`는 목록을, `archive-member`는 파일 하나를 줍니다. zip 계열은 서버가 직접 읽고, 나머지는 `docrender`가 읽습니다. 압축 파일 안의 압축 파일은 열지 않습니다.

| 한도 | 값 |
| --- | --- |
| 목록의 항목 | 20,000개 |
| 파일 하나 | 2GiB |
| 전체 풀기 | 20GiB |

## 변환기 격리

그림과 문서를 읽는 프로그램은 크고, 잘못 만든 파일에 약합니다. 그래서 변환기가 뚫려도 할 수 있는 일이 적게 만들었습니다.

- **보이는 파일:** Landlock으로 넘겨받은 입력과 시스템 라이브러리만 읽고, 작업 폴더에만 씁니다.
- **할 수 있는 일:** seccomp으로 네트워크, `ptrace`, `mount`, `io_uring` 등을 막습니다.
- **환경 변수:** 모두 비웁니다. 비밀 키가 전달되지 않습니다.
- **멈추기:** 변환기마다 프로세스 그룹을 따로 만듭니다. 시간이 넘으면 자식까지 한꺼번에 끝냅니다.

커널이 이 기능을 지원하지 않으면 격리 없이 돌리지 않고 `render-sandbox-unavailable`로 실패합니다. x86_64와 aarch64에서만 됩니다.

| 한도 | 기본 | 설정 |
| --- | --- | --- |
| 메모리 | 2,048MiB | `NAS_RENDER_MEMORY_MB` |
| 만드는 파일 | 1GiB | `NAS_RENDER_FILE_MAX_BYTES` |
| 프로세스와 스레드 (변환 하나) | 256개 | `NAS_RENDER_PROCESSES` |
| 스레드 | 2개 | `NAS_RENDER_THREADS` |
| 미디어 변환 시간 | 120초 | `NAS_MEDIA_TIMEOUT` |
| 문서 변환 시간 | 120초 | `NAS_DOCRENDER_TIMEOUT` |
| 썸네일을 만들 그림 | 64MiB | `THUMB_MAX_IMAGE` (`rust/src/documents.rs`) |
| 썸네일을 만들 동영상 | 8GiB | `THUMB_MAX_VIDEO` |
| 미리 볼 문서 | 256MiB | `DOC_MAX` |

## 게스트와 공유 링크의 미리보기

`.thumbs/`와 `.previews/`는 사용자의 공간 안에 있습니다. 거기에 쓸 수 있는 사람이 그림을 바꿔 놓을 수 있으므로, 남에게 보여 줄 때는 믿지 않습니다. 게스트와 공유 링크에는 `.public-derivatives/`에 따로 만든 것을 줍니다. 이 폴더는 어떤 사용자의 공간에도, SMB에도 보이지 않습니다. 만들기 전에 백신 검사도 거칩니다.

| 설정 | 기본 |
| --- | --- |
| `NAS_PUBLIC_CACHE_BYTES` | 8GiB |
| `NAS_PUBLIC_CACHE_ENTRIES` | 20,000개 |
| `NAS_PUBLIC_CACHE_TTL_SECONDS` | 7일 |

꽉 차면 오래 쓰지 않은 것부터 지웁니다. 지금 내보내는 파일은 지우지 않습니다. 만들기 전에 최대 크기만큼 자리를 잡아 두므로 여러 요청이 겹쳐도 한도를 넘지 않습니다.

## 문서 편집

| 형식 | 편집기 | 화면 |
| --- | --- | --- |
| docx, xlsx, pptx, odt, ods, odp, csv, rtf | OnlyOffice | `web/office.html` |
| hwp, hwpx | rhwp | `web/hwp.html` |
| txt, md, json, 코드 등 | 내장 편집기 | `web/text.html` |

옛 형식인 doc, xls, ppt는 읽기만 됩니다. 새 형식으로 저장하면 고칠 수 있습니다.

### Office 문서

```mermaid
sequenceDiagram
  participant B as 브라우저
  participant W as web
  participant O as office
  B->>W: office-session
  W-->>B: 서명한 설정과 문서 키
  B->>O: 편집기 열기
  O->>W: office-content로 문서 받기
  O->>W: office-callback (저장할 것 있음)
  W->>O: 결과 받기
  W->>W: 권한 확인, 이전 버전 보관, 바꾸기
```

- **설정의 서명:** 편집기에 주는 설정은 JWT(HS256)로 서명합니다. 콜백도 서명이 맞아야 받습니다. 두 쪽이 `NAS_OFFICE_JWT_SECRET`을 함께 압니다.
- **함께 고치기:** 편집기는 문서를 키로만 압니다. 키는 공간의 주인, 경로, 내용의 해시로 만들고 `office_sessions` 표에 적어 둡니다. 그래서 중간에 저장한 뒤에 연 사람도 같은 편집에 들어가고, 이름과 내용이 같은 두 사람의 문서가 섞이지 않습니다.
- **다른 곳에서 바뀐 파일:** 저장하기 전에 파일이 마지막으로 읽거나 저장한 내용 그대로인지 봅니다. 그 사이 네트워크 드라이브나 동기화로 바뀌었으면 덮어쓰지 않고 `이름 (편집본).docx`로 옆에 저장하고 편집 화면에 알립니다. 옮기거나 지운 파일은 원래 이름으로 다시 만듭니다.
- **권한:** 읽기용과 편집용 허가를 따로 줍니다. 읽기 허가는 3,600초(`NAS_OFFICE_GRANT_TTL`), 저장 허가는 7일 동안 유효합니다. 문서를 오래 열어 두어도 닫을 때 저장됩니다. 저장할 때 로그인과 쓰기 권한이 그대로인지 다시 확인합니다.
- **결과 받기:** 콜백이 알려 준 주소가 정해 둔 `office` 서버일 때만 받습니다. 512MiB까지입니다(`NAS_OFFICE_SAVE_MAX`).

| 콜백 상태 | 뜻 | 하는 일 |
| --- | --- | --- |
| 1 | 편집 중 | 편집 상태를 이어 감 |
| 2 | 모두 닫음 | 저장 |
| 4 | 바뀐 것 없이 닫음 | 정리 |
| 6 | 편집 중에 저장 | 저장 |

편집이 되려면 `NAS_OFFICE_INTERNAL_URL`, `NAS_OFFICE_PUBLIC_URL`, `NAS_OFFICE_JWT_SECRET`, `NAS_OFFICE_CALLBACK_BASE`가 모두 있어야 합니다. 하나라도 없으면 `office-disabled`입니다. 브라우저는 편집기를 같은 주소의 `/office-server`에서 받습니다. 화면의 보안 정책이 다른 주소의 스크립트를 막기 때문입니다.

### 한글과 텍스트

두 편집기는 편집을 시작할 때 허가를 받고, 저장할 때 그 허가를 냅니다. 허가에는 사용자, 경로, 파일의 수정 시각과 크기가 묶여 있습니다. 원래 파일에 저장하는 API(`text-save`, `hwp-save`)는 여는 동안 파일이 바뀌었으면 저장하지 않고 409 `editor-conflict`로 답합니다. 다른 사람이 고친 내용을 덮어쓰지 않습니다.

- **텍스트:** 4MiB까지이고(`NAS_TEXT_EDIT_MAX`) UTF-8만 받습니다.
- **한글:** 512MiB까지입니다(`NAS_HWP_SAVE_MAX`). 편집기는 브라우저 안에서 WebAssembly로 돌고, 문서를 외부로 보내지 않습니다. 글꼴도 NAS에 들어 있는 것만 씁니다. 함초롬체는 함께 배포할 수 없어 Noto로 보여 주고, 컴퓨터에 설치돼 있으면 그것을 씁니다. 화면은 저장할 때마다 위치와 이름을 묻고, 있는 파일을 덮어쓰지 않습니다.
- **다른 형식으로 저장:** 한글 문서를 docx, pdf, odt 등으로 저장하는 API가 있습니다. 변환은 OnlyOffice가 합니다.
- 허가는 3,600초 동안 유효합니다(`NAS_EDITOR_GRANT_TTL`).

### 저장할 때 공통으로 하는 일

1. 남은 용량을 확인합니다. 넘으면 507입니다.
2. 지금 파일을 이전 버전으로 보관합니다. [파일](Files-Uploads.md)의 버전 기능으로 되돌릴 수 있습니다.
3. 임시 파일에 다 쓴 뒤 이름을 바꿉니다.
4. 백신 검사와 색인을 예약하고 감사 기록을 남깁니다.

게스트는 파일마다 정한 비밀번호를 넣어야 고칠 수 있습니다. 허가는 5분입니다. 게스트가 저장한 파일은 백신 검사를 통과한 뒤에 바꿉니다. [공유와 게스트](Sharing.md)를 보세요.

## PDF 도구

`POST /api/v2/files/pdf-tool`이 `pdf-engine` 컨테이너에 일을 맡깁니다. 결과는 항상 새 파일이고 원본은 바꾸지 않습니다. 같은 이름이 있으면 409 `destination-exists`입니다.

| 묶음 | 할 수 있는 일 |
| --- | --- |
| 쪽 | 병합, 분할, 삭제, 순서 바꾸기, 회전, 자르기, 빈 쪽 제거 |
| 내용 | 압축, 복구, OCR, 쪽 번호, 워터마크, 양식 굳히기 |
| 보안 | 암호 걸기와 풀기, 글자 가리기, 숨은 내용 제거 |
| 바꾸기 | 그림에서 PDF로, 문서에서 PDF로, PDF에서 그림, Word, PowerPoint, Excel, Markdown, PDF/A로 |
| 꺼내기 | 그림 추출 |

| 한도 | 기본 | 설정 |
| --- | --- | --- |
| 동시에 하는 일 | 2개 | `NAS_PDF_ENGINE_CONCURRENCY` |
| 원본 합계 | 512MiB | `NAS_PDF_ENGINE_MAX_SOURCE` |
| 결과 | 1GiB | `NAS_PDF_ENGINE_MAX_OUTPUT` |
| 시간 | 300초 | |

병합은 파일 2~100개를 받습니다. OCR은 한국어, 영어, 일본어, 중국어 간체, 독일어, 프랑스어, 포르투갈어를 지원하고 한 번에 네 언어까지 고릅니다. 자리가 5초 안에 나지 않으면 503 `pdf-tool-busy`입니다. 게스트는 쓸 수 없습니다.

## 미디어 API

| 요청 | 하는 일 |
| --- | --- |
| `POST /api/v2/media/derivatives` | 썸네일 만들기 |
| `GET /api/v2/media/derivatives/{id}` | 진행 상태 |
| `GET /api/v2/media/derivatives/{id}/artifact` | 만든 썸네일 |
| `POST /api/v2/media/index` | 파일 하나를 사진 목록에 넣기 |
| `GET /api/v2/media/assets/{id}` | 사진 id로 원본 받기 |

## 알려진 한계

- 동영상을 다른 화질이나 형식으로 바꾸지 않습니다.
- Office 문서를 여는 동안 웹이나 네트워크 드라이브에서 같은 파일을 바꾸면 나중에 저장한 Office의 내용이 남습니다. 바뀌기 전 내용은 이전 버전에 있습니다.
- `.thumbs/`와 `.previews/`를 정기적으로 비우는 작업은 없습니다. 지워도 필요할 때 다시 만듭니다.
