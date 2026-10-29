# 알림

관련 모듈: `webpush.rs`, `smtp.rs`, `comments.rs`.

웹 푸시는 RFC 8291(메시지 암호화)과 RFC 8292(VAPID)를 직접 구현합니다. 서버 VAPID 키는 P-256 개인키로 저장합니다.

메일은 `smtp.rs`가 보냅니다. 관리자 설정의 알림 경로(`control.rs`)에 따라 작업자(`workers.rs`)가 경고 메일을 보냅니다.

파일 댓글과 멘션은 `/api/v2/comments`, `/api/v2/mentions`에서 다룹니다. 멘션을 받으면 알림이 가고 `mentions/read`로 읽음 처리합니다. 설계는 [SHNAS_FILE_COMMENTS.md](../SHNAS_FILE_COMMENTS.md)에 있습니다.
