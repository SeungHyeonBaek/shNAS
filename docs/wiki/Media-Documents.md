# 미디어와 문서

관련 모듈: `media.rs`, `photo_library.rs`, `workers.rs`, `docrender.rs`, `documents.rs`, `editors.rs`, `pdf_tools.rs`, `render_process.rs`.

## 미디어

`media-worker`가 이미지와 동영상의 썸네일과 파생 파일을 WebP로 만듭니다. HEIF/HEIC 이미지와 ffmpeg 기반 동영상 프레임 추출을 지원합니다. 갤러리는 `/api/v2/media/gallery`가 날짜순으로 돌려주고, `/api/v2/media/index`가 색인 상태를 알려 줍니다. 웹에는 이미지 뷰어와 동영상 플레이어가 있으며 좌우 이동과 키보드·스와이프 조작을 지원합니다.

갤러리 보기는 목록 보기와 같은 `/api/v2/files/list`를 써서 지금 연 폴더의 하위 폴더, 사진, 동영상을 같은 순서로 보여 줍니다. 다른 폴더의 사진은 섞이지 않습니다.

메뉴의 **사진**은 지금 고른 공간(내 파일, 공유, 팀 폴더)의 모든 폴더에 있는 사진과 동영상을 찍은 날짜별로 보여 주고, 월을 골라 이동할 수 있습니다. 사진의 메뉴에 있는 "폴더 열기"로 원래 폴더로 갑니다. 서버에서는 `photo_library.rs`가 파일 카탈로그를 따라가며 색인하므로 네트워크 드라이브, WebDAV, 동기화로 넣은 사진도 나옵니다. 날짜는 이 순서로 정합니다.

1. 업로드한 기기가 알려 준 촬영 시각
2. 파일 안의 정보: 사진은 EXIF(JPEG, HEIC, PNG, WebP, DNG), 동영상은 MP4·MOV의 만든 시각
3. 파일 이름의 날짜(`KakaoTalk_20260512_153012345.jpg`, `IMG_20261223_101500.jpg`)
4. 파일을 수정한 시각

**앨범**은 한 공간 안의 사진을 모은 목록입니다. 사진을 옮기거나 복사하지 않고, 앨범을 지워도 사진은 남습니다. 내 파일의 앨범은 나만 보고, 공유와 팀 폴더의 앨범은 그 폴더를 여는 사람 모두가 봅니다. 쓰기 권한이 있으면 사진을 넣고 뺄 수 있고, 이름 변경과 삭제는 만든 사람과 관리자만 합니다(`albums.rs`, `/api/v2/albums`). 사진을 앱에서 이름을 바꾸거나 되살리면 앨범에 그대로 있지만, 네트워크 드라이브에서 옮기면 새 사진으로 보아 앨범에서 빠집니다.

사진을 바꾸거나 외부로 보내지 않습니다. `/api/v2/media/gallery`가 목록을, `/api/v2/media/months`가 월별 개수를 줍니다.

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
