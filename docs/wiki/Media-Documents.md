# 미디어와 문서

관련 모듈: `media.rs`, `workers.rs`, `docrender.rs`, `documents.rs`, `editors.rs`, `pdf_tools.rs`, `render_process.rs`.

## 미디어

`media-worker`가 이미지와 동영상의 썸네일과 파생 파일을 WebP로 만듭니다. HEIF/HEIC 이미지와 ffmpeg 기반 동영상 프레임 추출을 지원합니다. 갤러리는 `/api/v2/media/gallery`가 날짜순으로 돌려주고, `/api/v2/media/index`가 색인 상태를 알려 줍니다. 웹에는 이미지 뷰어와 동영상 플레이어가 있으며 좌우 이동과 키보드·스와이프 조작을 지원합니다.

갤러리 보기는 목록 보기와 같은 `/api/v2/files/list`를 써서 지금 연 폴더의 하위 폴더, 사진, 동영상을 같은 순서로 보여 줍니다. 다른 폴더의 사진은 섞이지 않습니다. 모든 폴더의 사진은 앱 센터의 "사진"에서만 `/api/v2/media/gallery`의 미디어 색인으로 최신순으로 보여 줍니다. 색인은 업로드할 때 만들어지므로 SMB 등으로 넣은 파일은 이 보기에 빠질 수 있습니다.

## 미리보기

`/api/v2/files/preview`와 `thumbnail`은 문서와 미디어 미리보기를 줍니다. 문서 변환은 `docrender` 컨테이너에서 하며, 변환기는 별도 프로세스 그룹에서 시간·출력 크기 제한을 받습니다.

## 편집기

| 형식 | 편집기 | 경로 |
| --- | --- | --- |
| docx, xlsx, pptx 등 | OnlyOffice(`office` 컨테이너) | `/office`, `office-session`, `office-callback` |
| HWP/HWPX | rhwp 기반 편집기 | `/hwp`, `hwp-session`, `hwp-save` |
| 텍스트 | 내장 텍스트 편집기 | `/text`, `text-session`, `text-save` |
| PDF | 병합, 분할, 회전, 압축, 워터마크 | `/api/v2/files/pdf-tool`(`pdf-engine`) |

편집 세션은 수명이 정해져 있고(`editor_ttl`), 다른 이름으로 저장과 형식 변환 저장을 지원합니다.
