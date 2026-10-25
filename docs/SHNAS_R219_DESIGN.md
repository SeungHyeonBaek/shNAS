# shNAS r219 디자인 개선

파일 화면의 중복 도구와 서로 다른 간격·테두리·버튼 스타일을 정리했다. 기본 테마는 밝은 중성 배경과 에메랄드 강조색을 사용하며, 다크 모드에도 같은 배치와 컴포넌트 규칙을 적용한다.

- PC: 파일 검색과 계정은 상단, 보기 전환과 행 크기는 목록 상단, 주요 파일 작업은 경로 옆에 배치한다. 기존 추가 작업 메뉴를 PC에서도 사용할 수 있다.
- 모바일: 전체 폭 검색, 44px 이상의 주요 터치 영역, 두 열 파일 카드, 하단 탐색과 업로드 버튼을 유지한다.
- 로그인·앱 센터·사이드바에 같은 전용 이미지를 사용한다. 이미지 움직임은 정밀 포인터가 있고 동작 줄이기를 사용하지 않을 때만 실행하며, 반복 애니메이션은 없다.
- Ctrl/⌘+K와 사이드바의 빠른 실행으로 검색·새 폴더·보기 전환·페이지 이동을 실행한다. 원래 버튼의 동작과 권한 검사를 사용한다. Esc와 Android 뒤로가기는 실행창을 먼저 닫는다.
- 한국어·영어, 키보드 초점 복원, 동작 줄이기, Persona 테마 분리를 처리한다.

## 범위와 배포

`ui-design-r219.css`는 r218 스타일 링크를 대체하며 기존 검증된 자산은 보존한다. HTML 변경은 명시한 변환 목록으로 검증한다. 변환을 역순으로 적용한 결과가 기존 기준 HTML과 정확히 같아야 한다.

서비스 워커의 캐시 버전을 올리고 새 CSS·JS·이미지를 포함한다. 실행 중인 업로드를 검사한 후 web 컨테이너만 교체한다. 기존 r218 이미지를 기반으로 정적 자산만 추가하므로 Rust 재빌드와 데이터베이스 변경이 없다. 배포 과정에서 런타임 환경, 마운트, 읽기 전용 루트 파일시스템, 권한 정책과 백엔드 바이너리 해시를 비교한다. 실패하면 이전 이미지로 되돌린다.

## 생성 이미지

- 도구: 내장 `image_gen.imagegen`.
- 최종 자산: `web/vault-art-r219.webp`.
- 사용 위치: 로그인 아트 패널, 앱 센터 배너, 사이드바 빠른 실행 카드.
- 생성 PNG는 커밋하지 않고 최종 WebP만 포함한다. ImageMagick으로 1120×1400, quality 84 WebP로 인코딩했다.
- 프롬프트:

> Use case: stylized-concept. Asset type: original visual identity artwork for shNAS, a refined personal file cloud web app, used in a tall login artwork panel and cropped app-center banner. Create one exquisitely art-directed 3D still life: a small architectural arrangement of three frosted translucent glass file folders and a floating polished emerald glass rounded-square vault, with a few delicate ivory paper sheets and one thin satin aluminum orbital arc. Elegant gallery sculpture, physically plausible optical refraction, soft caustics and natural shadows, crafted premium industrial design. Deep forest green, clear pale mint glass, warm ivory and muted champagne metal. Background is a perfectly seamless pale warm gray-green studio environment, atmospheric and minimal. Subject centered in the lower-middle, clean spacious upper quarter for overlay text in the web app, no text inside image. Strong tactile surfaces, slightly elevated three-quarter camera, large soft light from upper left, subtle film grain. Portrait 4:5 composition, excellent silhouette even when reduced to a small crop. Sophisticated product editorial art, restrained, serene, not a busy technology collage. No people, no clouds with faces, no logos, no letters, no typography, no watermarks, no UI screenshot, no neon, no generic glowing AI brain.

## 저장공간

이 작업에 앞선 정리에서 다시 생성할 수 있는 Rust 빌드 중간물 11,413,811,200바이트(약 10.63GiB)를 회수했다. 사용자 파일·데이터베이스·백업·컨테이너 볼륨과 기존 실행 이미지는 보존했다. r219 배포에 추가한 정적 자산과 gzip 파일은 합계 261,892바이트다.

## 검증 범위

브라우저 검사는 실제 HTML/CSS/JS를 Chromium에서 실행하되 합성 데이터와 로컬 API를 사용한다. 실제 NAS 계정으로 파일 생성·삭제·업로드를 실행하지 않는다. 모바일 크기와 터치 이벤트는 에뮬레이션이며 실제 iOS/Android 기기 검수는 하지 않았다. 캡처에서 로그인·파일 목록·파일 카드·설정·앱 센터·빠른 실행창의 배치와 텍스트를 확인했다.

운영 배포 결과와 원본 테스트 로그는 `/home/ubuntu/shnas-r219-validation/`에 별도로 보관하며 Git에 포함하지 않는다.

자동 검사 결과: 전체 화면 640개, 앱 센터 210개, 미디어 136개, 스타일 검증 단위 테스트 19개, UI 계약 15개, 서비스 워커 캐시 11개 통과. JavaScript 구문 검사와 `git diff --check` 통과.

빠른 실행·이미지·테마·반응형 상호작용 최종 검사 516개 통과. 브라우저 검사 합계 1,502개에서 실패와 JavaScript 예외가 없었다.
