# 파일과 업로드

관련 모듈: `files.rs`, `mutations.rs`, `uploads.rs`, `archive_jobs.rs`, `transfer_http.rs`, `buffer_pool.rs`, `content_identity.rs`, `lifecycle.rs`.

## 파일 작업

`/api/v2/files/list`가 폴더 목록을 돌려주고, 이름 바꾸기·이동·복사·삭제 같은 변경은 `/api/v2/files/{action}`과 `mutations.rs`에서 처리합니다. 변경은 할당량과 이름 충돌을 먼저 검사합니다.

다운로드는 RFC 9110 Range 요청을 지원하므로 동영상 탐색과 이어받기가 됩니다(`transfer_http.rs`). 브라우저가 쿠키 없이 받아야 하는 경우에는 짧게 유효한 `download-ticket`을 발급합니다. 일반 계정은 인증된 `/api/v2/files/download`로 바로 받고, 게스트는 v2 서명 티켓(`/d/d2.…`)을 씁니다. 다운로드마다 "최근 파일"용 접근 시간을 기록하지만 이 커밋은 디스크 동기화를 기다리지 않으므로(`files::touch_metadata`) 작은 파일을 많이 받아도 HDD 지연이 쌓이지 않습니다. 여러 파일 ZIP은 `archive_jobs.rs`가 데이터 디스크에 미리 만든 뒤 `/d/a1.…` 주소로 내려주며, 이미 압축된 미디어는 무압축(stored), 나머지는 deflate 3단계로 묶습니다.

## 재개 가능한 업로드

큰 파일은 `/api/v2/uploads/resumable`로 조각 단위 업로드를 합니다.

| 항목 | 값 |
| --- | --- |
| 조각 크기 | 4MiB–32MiB |
| 유휴 만료 | 30분 |
| 쓰기 버퍼 | 512KiB |

업로드를 시작할 때 할당량을 예약하고, 완료하면 임시 파일을 원자적으로 대상 위치에 게시합니다. 같은 이름이 있으면 `/api/v2/uploads/conflicts`로 충돌을 보고하고 사용자가 덮어쓰기·이름 변경·건너뛰기를 고릅니다. 작은 파일은 `/api/v2/files/upload`로 한 번에 올립니다. 웹 UI는 8MiB 이하 일반 파일(보안 폴더·게스트·Shared·미디어 색인 대상 제외)을 이 경로로 보냅니다. 요청에 `idempotency_key`(128자 이하)를 붙이면 서버가 사용자 ID와 키의 해시를 카탈로그 작업 ID로 기록하고, 같은 키로 다시 오면 처음 올린 항목을 그대로 돌려줍니다. 크기가 다르면 `idempotency-conflict`(409)입니다. 두 요청이 동시에 끝나면 늦게 커밋한 쪽이 자기 사본을 지우고 먼저 올라간 항목을 돌려줍니다. 세션 경로보다 왕복이 네 번에서 한 번으로, 파일당 디스크 동기화가 9번에서 약 3번으로 줄어 m8 HDD에서 4KiB 업로드가 1 동시 34→78 files/s, 8 동시 30→122 files/s가 됐습니다([비교 실측](../benchmarks/m8-truenas-2026-10-31.md)). `upload-token`은 업로드 전용 도메인(`NAS_UPLOAD_PUBLIC_BASE`)으로 보낼 때 씁니다.

## 압축

`/api/v2/files/archive`와 `archive-jobs`는 서버에서 압축 파일을 만들고, 브라우저는 결과만 받습니다. 작업 영수증은 메모리에만 있고 세션에 묶이며 취소와 자동 만료가 됩니다. `archive-list`, `archive-member`, `extract`로 압축 파일 내용을 보고 풀 수 있습니다.

## 휴지통과 버전

삭제한 파일은 휴지통으로 가고 `NAS_TRASH_TTL_DAYS`(기본 30일) 뒤 지워집니다. 덮어쓴 파일은 버전으로 남으며 `NAS_VERSION_KEEP`개, `NAS_VERSION_TTL_DAYS`일까지 보존합니다. API는 `/api/v2/trash`, `/api/v2/versions`입니다. 정리는 `lifecycle.rs`가 맡습니다.

## 할당량

사용자별 할당량과 전체 한도(`NAS_TOTAL_QUOTA_BYTES`)가 있습니다. `/api/v2/storage`가 사용량을 보여 줍니다.

모든 쓰기 경로(웹 업로드, 이어 올리기, WebDAV, 보안 폴더, 복사·복원)는 `mutations::check_quota`를 거칩니다. 한 번의 트랜잭션에서 다음 상한을 차례로 확인하고, 통과하면 예약을 남겨 동시에 들어온 쓰기가 같은 여유분을 두 번 쓰지 못하게 합니다.

| 상한 | 설정 위치 | 초과 시 오류 |
| --- | --- | --- |
| 디스크 여유(`NAS_MIN_FREE_BYTES`, 기본 512MiB) | 환경 변수 | `storage-space-low` |
| NAS 전체 | `NAS_TOTAL_QUOTA_BYTES` | `appliance-quota-exceeded` |
| 개인(홈 + 보안 폴더) | 관리 → 사용자 | `quota-exceeded` |
| 그룹(멤버 개인 저장소 합계) | 관리 → 그룹 → 용량 상한, `POST /api/v2/admin/groups/quota` | `group-quota-exceeded` |
| 팀 폴더 | 관리 → 폴더 → 용량 상한 | `folder-quota-exceeded` |
| Shared | 관리 → Shared 용량 | `shared-quota-exceeded` |

그룹 상한은 개인 할당량과 함께 적용됩니다. 사용자가 여러 그룹에 속하면 상한이 있는 모든 그룹을 만족해야 합니다. 0은 무제한입니다. 오류는 모두 HTTP 507로 돌아옵니다.

### 사용량 장부

개인 할당량과 NAS 전체 한도는 업로드마다 폴더 전체를 훑지 않고 장부 값을 씁니다. 개인 장부는 `user_usage` 행이고, 전체 장부는 `settings`의 `quota:appliance_ledger` 값입니다. 장부에는 마지막 전체 검사 결과에 그 뒤로 허용한 바이트를 더한 값이 들어 있습니다.

- 장부가 `NAS_QUOTA_LEDGER_TTL`초(기본 30초) 안에 만들어졌고 이번 쓰기를 더해도 상한 안이면 다시 검사하지 않고 허용합니다.
- 상한을 넘을 것 같으면 거절하기 전에 전체를 다시 검사합니다. 삭제나 실패한 업로드로 생긴 여유는 이때 바로 반영됩니다.
- 장부는 실제보다 많게만 셉니다. 할당량 검사를 거치지 않는 쓰기(SMB 등)는 길어야 TTL이 지난 뒤 다음 검사에서 반영됩니다.

m8에서 홈에 파일 2만 개가 있을 때 4KiB 업로드가 초당 5.2건에서 39.2건으로 늘었고, 빈 홈과 같은 속도입니다. 측정값은 [m8 기준 측정](../benchmarks/2026-10-m8-baseline.md)에 있습니다.

### 카탈로그 경로 인덱스

업로드나 삭제가 있으면 바뀐 경로와 그 하위 항목을 카탈로그, 검색어, 전문 검색 표에서 표시하거나 지웁니다. 정확한 경로와 하위 범위를 서로 다른 문장으로 실행해서 `(namespace,path)` 키를 바로 찾습니다. 두 조건을 OR로 묶으면 SQLite가 사용자의 모든 행을 읽었습니다. m8에서 4KiB 업로드가 초당 39건에서 73~77건으로 늘었습니다.

### 예약 커밋

할당량 예약은 `synchronous=NORMAL`로 커밋해서 디스크 동기화를 한 번 줄입니다. 예약은 아직 쓰는 중인 바이트만 지키므로, 정전으로 사라져도 업로드 자체가 함께 실패합니다. 이어지는 카탈로그 커밋은 FULL이라 앞의 예약도 함께 디스크에 남습니다. m8에서 업로드가 초당 73건에서 93~107건으로 늘었습니다.

### 카탈로그 묶음 커밋

동시에 끝난 업로드들의 카탈로그 기록은 큐에 모였다가, 커밋 잠금을 잡은 요청이 한 트랜잭션으로 함께 씁니다. 디스크 동기화 한 번을 여럿이 나눠 쓰는 방식입니다. 각 기록은 자기 savepoint 안에서 실행되므로 잘못된 요청 하나가 다른 기록을 되돌리지 않고, 모든 요청은 자기 기록이 디스크에 남은 뒤에 응답합니다. 모니터의 `db.group_commits`, `db.group_commit_items`로 묶인 정도를 봅니다. m8에서 8명 동시 업로드가 초당 102~107건에서 147~159건으로 늘었습니다.

SMB는 `shared` 공유만 내보내고, Samba가 shNAS 쿼터를 모르므로 디스크 여유 검사만 적용됩니다.
