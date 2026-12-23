# 검색

관련 모듈: `catalog.rs`, `catalog_watcher.rs`, `fulltext.rs`, `sync_catalog.rs`.

`catalog-worker`가 파일 목록을 SQLite 카탈로그에 기록합니다. 각 항목에는 경로, 크기, 수정 시각, inode, MIME 형식이 들어가며, 파일이 바뀌면 inode와 ctime으로 감지해 다시 색인합니다. 이름 검색은 이 카탈로그로 처리하므로 디스크를 다시 훑지 않습니다.

작업자를 다시 시작하면 전체를 한 번 훑지만, 기록과 똑같은 파일은 검색 단어와 추출한 본문을 그대로 두고 바뀐 파일만 다시 처리합니다. 감시할 폴더가 시스템 한도보다 많으면 30초에서 15분까지 간격을 늘려 가며 전체 확인으로 대신합니다.

전문 검색은 SQLite FTS5로 문서 본문을 색인합니다. 텍스트 추출은 `documents.rs`가 맡습니다.

`sync_catalog.rs`는 동기화 클라이언트가 받을 변경 목록(`/api/v2/sync/changes`)을 카탈로그에서 만듭니다.

## OCR 정책과 색인 보고

`/api/v2/search/policy`는 범위(scope)별 OCR 사용 여부와 언어(`kor+eng`, `eng+kor`, `kor`, `eng`)를 조회·변경합니다. 변경할 때는 `policy_version`을 함께 보내며, 그 사이 다른 사람이 바꿨으면 `search-policy-changed`로 거부됩니다. 검색 응답의 `fulltext` 보고에는 색인 상태별 개수와 제외된 파일 목록(최대 50개, 이유 포함)이 들어가고, 웹은 이를 검색 결과 위 패널(`renderSearchReport`)로 보여 줍니다. 파일이 많으면 이 보고가 검색 자체보다 오래 걸리므로, 웹은 `report=0`으로 결과만 먼저 받고 보고는 `/api/v2/search/status`(같은 `tag`, `favorite` 조건 지원)로 따로 받습니다. `report`를 보내지 않으면 응답은 이전과 같습니다. 결과 항목에는 PDF 쪽 번호나 HWP 구역·문단 같은 원문 위치가 붙습니다.

`document_extract.rs`는 HWP/HWPX 본문을 격리된 자식 프로세스에서 추출합니다. HWPX는 ZIP 순서가 아닌 OPF spine 순서를 따릅니다.
