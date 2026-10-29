# 파일과 업로드

관련 모듈: `files.rs`, `mutations.rs`, `uploads.rs`, `archive_jobs.rs`, `transfer_http.rs`, `buffer_pool.rs`, `content_identity.rs`, `lifecycle.rs`.

## 파일 작업

`/api/v2/files/list`가 폴더 목록을 돌려주고, 이름 바꾸기·이동·복사·삭제 같은 변경은 `/api/v2/files/{action}`과 `mutations.rs`에서 처리합니다. 변경은 할당량과 이름 충돌을 먼저 검사합니다.

다운로드는 RFC 9110 Range 요청을 지원하므로 동영상 탐색과 이어받기가 됩니다(`transfer_http.rs`). 브라우저가 쿠키 없이 받아야 하는 경우에는 짧게 유효한 `download-ticket`을 발급합니다. 일반 계정은 인증된 `/api/v2/files/download`로 바로 받고, 게스트는 v2 서명 티켓(`/d/d2.…`)을 씁니다. 여러 파일 ZIP은 `archive_jobs.rs`가 데이터 디스크에 미리 만든 뒤 `/d/a1.…` 주소로 내려주며, 이미 압축된 미디어는 무압축(stored), 나머지는 deflate 3단계로 묶습니다.

## 재개 가능한 업로드

큰 파일은 `/api/v2/uploads/resumable`로 조각 단위 업로드를 합니다.

| 항목 | 값 |
| --- | --- |
| 조각 크기 | 4MiB–32MiB |
| 유휴 만료 | 30분 |
| 쓰기 버퍼 | 512KiB |

업로드를 시작할 때 할당량을 예약하고, 완료하면 임시 파일을 원자적으로 대상 위치에 게시합니다. 같은 이름이 있으면 `/api/v2/uploads/conflicts`로 충돌을 보고하고 사용자가 덮어쓰기·이름 변경·건너뛰기를 고릅니다. 작은 파일은 `/api/v2/files/upload`로 한 번에 올립니다. `upload-token`은 업로드 전용 도메인(`NAS_UPLOAD_PUBLIC_BASE`)으로 보낼 때 씁니다.

## 압축

`/api/v2/files/archive`와 `archive-jobs`는 서버에서 압축 파일을 만들고, 브라우저는 결과만 받습니다. 작업 영수증은 메모리에만 있고 세션에 묶이며 취소와 자동 만료가 됩니다. `archive-list`, `archive-member`, `extract`로 압축 파일 내용을 보고 풀 수 있습니다.

## 휴지통과 버전

삭제한 파일은 휴지통으로 가고 `NAS_TRASH_TTL_DAYS`(기본 30일) 뒤 지워집니다. 덮어쓴 파일은 버전으로 남으며 `NAS_VERSION_KEEP`개, `NAS_VERSION_TTL_DAYS`일까지 보존합니다. API는 `/api/v2/trash`, `/api/v2/versions`입니다. 정리는 `lifecycle.rs`가 맡습니다.

## 할당량

사용자별 할당량과 전체 한도(`NAS_TOTAL_QUOTA_BYTES`)가 있습니다. `/api/v2/storage`가 사용량을 보여 줍니다.
