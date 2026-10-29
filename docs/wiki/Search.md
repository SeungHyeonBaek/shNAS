# 검색

관련 모듈: `catalog.rs`, `catalog_watcher.rs`, `fulltext.rs`, `sync_catalog.rs`.

`catalog-worker`가 파일 목록을 SQLite 카탈로그에 기록합니다. 각 항목에는 경로, 크기, 수정 시각, inode, MIME 형식이 들어가며, 파일이 바뀌면 inode와 ctime으로 감지해 다시 색인합니다. 이름 검색은 이 카탈로그로 처리하므로 디스크를 다시 훑지 않습니다.

전문 검색은 SQLite FTS5로 문서 본문을 색인합니다. 텍스트 추출은 `documents.rs`가 맡습니다. 자세한 설계는 [SHNAS_FULLTEXT_SEARCH.md](../SHNAS_FULLTEXT_SEARCH.md)에 있습니다.

`sync_catalog.rs`는 동기화 클라이언트가 받을 변경 목록(`/api/v2/sync/changes`)을 카탈로그에서 만듭니다.
