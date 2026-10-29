# 검색

관련 모듈: `catalog.rs`, `catalog_watcher.rs`, `fulltext.rs`, `sync_catalog.rs`.

`catalog-worker`가 파일 목록을 SQLite 카탈로그에 기록합니다. 각 항목에는 경로, 크기, 수정 시각, inode, MIME 형식이 들어가며, 파일이 바뀌면 inode와 ctime으로 감지해 다시 색인합니다. 이름 검색은 이 카탈로그로 처리하므로 디스크를 다시 훑지 않습니다.

전문 검색은 SQLite FTS5로 문서 본문을 색인합니다. 텍스트 추출은 `documents.rs`가 맡습니다. 자세한 설계는 [SHNAS_FULLTEXT_SEARCH.md](../SHNAS_FULLTEXT_SEARCH.md)에 있습니다.

`sync_catalog.rs`는 동기화 클라이언트가 받을 변경 목록(`/api/v2/sync/changes`)을 카탈로그에서 만듭니다.

## OCR 정책과 색인 보고

`/api/v2/search/policy`는 범위(scope)별 OCR 사용 여부와 언어(`kor+eng`, `eng+kor`, `kor`, `eng`)를 조회·변경합니다. 변경할 때는 `policy_version`을 함께 보내며, 그 사이 다른 사람이 바꿨으면 `search-policy-changed`로 거부됩니다. 검색 응답의 `fulltext` 보고에는 색인 상태별 개수와 제외된 파일 목록(최대 50개, 이유 포함)이 들어가고, 웹은 이를 검색 결과 위 패널(`renderSearchReport`)로 보여 줍니다. 결과 항목에는 PDF 쪽 번호나 HWP 구역·문단 같은 원문 위치가 붙습니다.

`document_extract.rs`는 HWP/HWPX 본문을 격리된 자식 프로세스에서 추출합니다. HWPX는 ZIP 순서가 아닌 OPF spine 순서를 따릅니다.
