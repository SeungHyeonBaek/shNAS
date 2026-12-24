CREATE TABLE trash_file_metadata_93(
  trash_id TEXT NOT NULL REFERENCES trash(id) ON DELETE CASCADE,
  owner_id TEXT NOT NULL,
  path TEXT NOT NULL,
  tags TEXT NOT NULL,
  favorite INTEGER NOT NULL,
  accessed INTEGER NOT NULL,
  PRIMARY KEY(trash_id,owner_id,path)
);
INSERT INTO trash_file_metadata_93 SELECT m.trash_id,t.owner_id,m.path,m.tags,m.favorite,m.accessed FROM trash_file_metadata m JOIN trash t ON t.id=m.trash_id;
DROP TABLE trash_file_metadata;
ALTER TABLE trash_file_metadata_93 RENAME TO trash_file_metadata;

ALTER TABLE trash_media_assets ADD COLUMN owner_id TEXT NOT NULL DEFAULT '';
ALTER TABLE trash_media_assets ADD COLUMN content_sha256 TEXT;
ALTER TABLE trash_media_assets ADD COLUMN captured_at INTEGER;
ALTER TABLE trash_media_assets ADD COLUMN mime TEXT NOT NULL DEFAULT '';
ALTER TABLE trash_media_assets ADD COLUMN dated INTEGER NOT NULL DEFAULT 0 CHECK(dated IN (0,1));
UPDATE trash_media_assets SET owner_id=COALESCE((SELECT owner_id FROM trash WHERE id=trash_id),'');

CREATE TABLE trash_shared_owners(
  trash_id TEXT NOT NULL REFERENCES trash(id) ON DELETE CASCADE,
  path TEXT NOT NULL,
  owner_id TEXT NOT NULL,
  created INTEGER NOT NULL,
  PRIMARY KEY(trash_id,path)
) WITHOUT ROWID;
