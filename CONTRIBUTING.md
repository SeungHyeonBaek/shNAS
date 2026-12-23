# shNAS에 기여하기

**한국어** · [English](CONTRIBUTING.en.md)

## 시작

1. 이슈를 먼저 확인하거나 만들어 무엇을 바꿀지 적습니다. 작은 버그 수정은 바로 PR을 보내도 됩니다.
2. `master`에서 기능 브랜치를 만듭니다.
3. 변경과 관련된 테스트를 실행합니다. 명령은 [README.md](README.md#개발)에 있습니다.
4. PR에 해결한 문제, 바꾼 범위, 실행한 검증을 적습니다. 자동 테스트와 직접 확인한 내용을 구분해 주세요.

## 코드 규칙

- 백엔드는 `rust/src`의 기존 모듈 구조를 따릅니다. 새 HTTP 기능은 인증(`auth`)과 경로 검사(`paths::safe_path`)를 반드시 거칩니다.
- 커밋하기 전에 `cargo fmt --manifest-path rust/Cargo.toml`을 실행합니다. CI가 정렬되지 않은 코드를 막습니다.
- 데이터베이스 스키마를 바꾸면 마이그레이션과 테스트를 함께 추가합니다.
- 웹 UI는 기존 디자인 토큰과 컴포넌트 규칙을 사용합니다. 새 색·반경·그림자를 임의로 만들지 않습니다.
- JS·CSS 파일을 바꾸면 `node scripts/asset_version_guard.js --base origin/master --bump YYYYMMDD-rNNN-주제`로 `?v=` 값, `web/sw.js` 캐시 이름, 릴리스 meta를 함께 올립니다. CI가 토큰을 올리지 않은 변경과 없는 파일을 가리키는 URL을 막습니다.
- 비밀값, 실제 사용자 데이터, 개인 주소는 커밋하지 않습니다. 설정 예시는 `.env.example`에만 둡니다.
- 빌드 산출물, 스크린샷, 검증 로그는 커밋하지 않습니다.

## 앱 추가

- 내 NAS에서만 쓸 앱은 [로컬 애드온](docs/addons.md)으로 만듭니다. PR이 필요 없습니다.
- 모든 사용자가 쓸 공식 앱은 같은 형식으로 `deploy/app-center/catalog.json`에 추가하는 PR을 보냅니다. 이미지 다이제스트를 arm64·amd64 모두 고정하고, root가 아닌 사용자로 실행되는지 확인해 주세요.

## 보안 문제

보안 취약점은 공개 이슈로 올리지 말고 [SECURITY.md](SECURITY.md)의 방법으로 알려 주세요.
