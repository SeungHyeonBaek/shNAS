# 보안 정책

**한국어** · [English](#security-policy)

## 취약점 신고

GitHub의 **Security → Report a vulnerability**(비공개 보안 권고)로 알려 주세요. 공개 이슈에는 올리지 마세요.

재현 방법, 영향 범위, 확인한 버전을 함께 적어 주시면 빠르게 확인할 수 있습니다.

## 지원 버전

`master`의 최신 릴리스만 보안 수정을 받습니다.

## 설계상 보안 경계

- 앱 센터 앱과 로컬 애드온은 읽기 전용 루트 파일시스템, root가 아닌 사용자, 고정된 이미지 다이제스트로 실행되며 기본적으로 인터넷과 사설망 접근이 막혀 있습니다.
- 공식 업데이트는 `https://shnas.cloud/updates/`에서만 받고, 서명과 sha256이 맞지 않으면 적용하지 않습니다.
- 보안폴더 파일은 브라우저·앱에서 암호화되며 서버는 평문을 저장하지 않습니다.

---

# Security policy

## Reporting a vulnerability

Report it privately through GitHub's **Security → Report a vulnerability** (private security advisory). Please do not open a public issue.

Include the steps to reproduce, the impact and the version you tested so we can confirm it quickly.

## Supported versions

Only the latest release on `master` receives security fixes.

## Security boundaries by design

- App Center apps and local add-ons run with a read-only root filesystem, as a non-root user, from a pinned image digest, with internet and private network access blocked by default.
- Official updates are fetched only from `https://shnas.cloud/updates/` and are not applied unless the signature and sha256 match.
- Secure folder files are encrypted in the browser or app; the server never stores the plaintext.
