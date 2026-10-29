# shNAS r209 — UI 정리

기존 파일 관리 흐름과 라임 강조색을 유지하면서 버튼의 겹치는 그림자, 과도한 글자 굵기, 로그인 보조 링크의 여백을 줄였다. 탐색 메뉴와 목록 밀도 선택의 현재 상태를 명확하게 표시하며 모바일 주요 버튼은 44px 이상이다. 밝은/어두운 테마의 텍스트 대비와 reduced-motion을 유지한다. Persona4 테마는 새 스타일에서 제외한다.

변경 자산은 `web/shnas-clean-r209.css`, `web/index.html`, `web/sw.js` 세 개다. CSS의 important cascade layer가 이전 스타일의 important 규칙을 정리한다. 신규 의존성이나 백엔드/DB 변경은 없다. CSS nesting 및 cascade layers를 지원하는 현재 Chromium/WebView 계열 브라우저에서 검증했다.

## 검증

- 최종 이미지의 격리된 UI 브라우저 검사 27/27: PC, 320/390/768px, 밝은/어두운 테마, 가로 넘침, 모달/초점, S/M/L 밀도, 텍스트 대비, 버튼 크기, reduced-motion, 그리드, 설정/휴지통, 로그인 및 서비스 워커 캐시.
- r208 미디어 회귀 검사 40/40: 이미지 확대/이동/터치, 영상 컨트롤 및 닫기.
- Persona4의 PC/모바일 computed styles 및 위치는 변경 전과 동일하다.
- 검증은 임시 파일과 전용 테스트 계정을 사용했으며 실제 NAS 파일을 열거나 변경하지 않았다. 실제 모바일 기기 검증은 포함하지 않는다.

검증 화면/보고서: `/home/ubuntu/shnas-validation-r209/packaged/`, `/home/ubuntu/shnas-validation-r209/media/packaged/`.

## 배포와 복구

이미지: `shnas-rust:all-features-20261012-r209-clean-ui`.
기반: `shnas-rust:all-features-20261009-r208-media-viewer`.
서비스 워커: `shnas-shell-v209-clean-ui-20261012`.

빌드: `python3 scripts/r209_build_web.py`. 변경된 세 자산과 gzip 파일만 기존 이미지 위에 복사하고 해당 자산의 오래된 Brotli 파일을 제거한다. 배포는 Compose의 web 이미지 한 줄만 변경하고 `docker compose up -d --no-deps web`을 사용한다.

읽기 전용 운영 검증: `python3 scripts/r209_verify_live.py`. 결과는 `artifacts/r209/deployment.json`에 기록한다. 백엔드 SHA-256은 r208과 동일한 `431d9919ba4b6461556b38a30822fafe5809706a29b57049e4c08aadb35b29a4`다.

원본 Compose 및 소스 백업은 `/home/ubuntu/shnas-deploy-backups/r209-clean-ui-*`에 있다. 웹만 되돌리려면 web 이미지를 위 기반 r208로 바꾸고 같은 `docker compose up -d --no-deps web`을 실행한다.
