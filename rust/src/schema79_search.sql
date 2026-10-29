-- SRCH02: exact-version extraction locations and explicit scope OCR consent.
-- Existing plaintext/v1 rows remain compatible until their next extraction;
-- PDF/image policy generations require the new worker before becoming ready.
ALTER TABLE fulltext_documents ADD COLUMN file_id TEXT NOT NULL DEFAULT '';
ALTER TABLE fulltext_documents ADD COLUMN policy_version INTEGER NOT NULL DEFAULT 0 CHECK(policy_version>=0);
ALTER TABLE fulltext_documents ADD COLUMN extraction_method TEXT NOT NULL DEFAULT '';
ALTER TABLE fulltext_documents ADD COLUMN language TEXT NOT NULL DEFAULT 'und';
ALTER TABLE fulltext_documents ADD COLUMN extraction_metadata TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(extraction_metadata));
UPDATE fulltext_documents SET file_id=COALESCE((SELECT file_id FROM file_catalog f WHERE f.namespace=fulltext_documents.namespace AND f.path=fulltext_documents.path),'');
CREATE INDEX fulltext_documents_policy_idx ON fulltext_documents(namespace,policy_version,status,path);

CREATE TABLE fulltext_segments(
  id INTEGER PRIMARY KEY,
  document_id INTEGER NOT NULL REFERENCES fulltext_documents(id) ON DELETE CASCADE,
  ordinal INTEGER NOT NULL CHECK(ordinal>=0 AND ordinal<4096),
  start_byte INTEGER NOT NULL CHECK(start_byte>=0),
  end_byte INTEGER NOT NULL CHECK(end_byte>start_byte),
  page INTEGER CHECK(page>0),
  section INTEGER CHECK(section>0),
  paragraph INTEGER CHECK(paragraph>0),
  page_kind TEXT CHECK(page_kind IN ('source','rendered','image')),
  method TEXT NOT NULL CHECK(method IN ('plain','hwp5','hwpx','pdf-text','ocr')),
  UNIQUE(document_id,ordinal),
  CHECK((page IS NULL AND page_kind IS NULL) OR (page IS NOT NULL AND page_kind IS NOT NULL AND section IS NULL AND paragraph IS NULL))
);
-- Contentless FTS stores term positions, not another copy of paragraph text.
-- The original text and validated byte ranges remain in fulltext_documents.
CREATE VIRTUAL TABLE fulltext_segment_fts USING fts5(body,content='',contentless_delete=1,tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER fulltext_segments_ad AFTER DELETE ON fulltext_segments BEGIN
  DELETE FROM fulltext_segment_fts WHERE rowid=old.id;
END;

CREATE TABLE fulltext_scope_policy(
  namespace TEXT PRIMARY KEY CHECK(namespace='shared' OR namespace GLOB 'home:?*' OR namespace GLOB 'team:?*'),
  ocr_enabled INTEGER NOT NULL DEFAULT 0 CHECK(ocr_enabled IN (0,1)),
  languages TEXT NOT NULL DEFAULT 'kor+eng' CHECK(languages IN ('kor','eng','kor+eng','eng+kor')),
  version INTEGER NOT NULL DEFAULT 1 CHECK(version>0),
  updated INTEGER NOT NULL,
  updated_by TEXT REFERENCES users(id) ON DELETE SET NULL
) WITHOUT ROWID;
CREATE TABLE fulltext_schedule_state(
  namespace TEXT PRIMARY KEY,
  pending INTEGER NOT NULL CHECK(pending IN (0,1)),
  updated INTEGER NOT NULL
) WITHOUT ROWID;
INSERT INTO fulltext_schedule_state(namespace,pending,updated)
SELECT namespace,1,CAST(strftime('%s','now') AS INTEGER) FROM file_catalog
WHERE namespace='shared' OR namespace GLOB 'home:?*' OR namespace GLOB 'team:?*'
GROUP BY namespace;
CREATE INDEX core_jobs_fulltext_source_idx ON core_jobs(
  json_extract(CASE WHEN json_valid(payload) THEN payload ELSE '{}' END,'$.namespace'),
  json_extract(CASE WHEN json_valid(payload) THEN payload ELSE '{}' END,'$.path'),
  json_extract(CASE WHEN json_valid(payload) THEN payload ELSE '{}' END,'$.content_version'),
  json_extract(CASE WHEN json_valid(payload) THEN payload ELSE '{}' END,'$.policy_version'),state
) WHERE kind='fulltext.extract';
CREATE TRIGGER search_policy_user_cleanup BEFORE DELETE ON users BEGIN
  DELETE FROM fulltext_scope_policy WHERE namespace='home:'||old.id;
  DELETE FROM fulltext_schedule_state WHERE namespace='home:'||old.id;
END;
CREATE TRIGGER search_policy_team_cleanup BEFORE DELETE ON team_folders BEGIN
  DELETE FROM fulltext_scope_policy WHERE namespace='team:'||old.id;
  DELETE FROM fulltext_schedule_state WHERE namespace='team:'||old.id;
END;
