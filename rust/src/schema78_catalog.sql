-- Expand first. Pre-upgrade extracted text is deliberately not version-trusted.
ALTER TABLE file_catalog ADD COLUMN file_id TEXT NOT NULL DEFAULT '';
ALTER TABLE file_catalog ADD COLUMN content_version INTEGER NOT NULL DEFAULT 1 CHECK(content_version>0);
ALTER TABLE file_catalog ADD COLUMN content_pending INTEGER NOT NULL DEFAULT 0 CHECK(content_pending IN (0,1));
ALTER TABLE file_catalog ADD COLUMN search_text_state TEXT NOT NULL DEFAULT 'unread' CHECK(search_text_state IN ('unread','empty','ready','error'));
ALTER TABLE file_catalog ADD COLUMN observed_seq INTEGER NOT NULL DEFAULT 0;
UPDATE file_catalog SET file_id=lower(hex(randomblob(16))),search_text='',search_text_state='unread';
CREATE INDEX file_catalog_file_id_idx ON file_catalog(namespace,file_id,deleted,path);
ALTER TABLE fulltext_documents ADD COLUMN content_version INTEGER NOT NULL DEFAULT 0;
ALTER TABLE catalog_state ADD COLUMN change_seq INTEGER NOT NULL DEFAULT 0;
ALTER TABLE catalog_state ADD COLUMN watch_state TEXT NOT NULL DEFAULT 'unknown' CHECK(watch_state IN ('unknown','healthy','degraded'));
ALTER TABLE catalog_state ADD COLUMN watch_updated INTEGER NOT NULL DEFAULT 0;
ALTER TABLE catalog_state ADD COLUMN watch_error TEXT NOT NULL DEFAULT '';
ALTER TABLE catalog_state ADD COLUMN applied_seq INTEGER NOT NULL DEFAULT 0;
ALTER TABLE catalog_state ADD COLUMN full_required INTEGER NOT NULL DEFAULT 1 CHECK(full_required IN (0,1));
ALTER TABLE catalog_directories ADD COLUMN observed_seq INTEGER NOT NULL DEFAULT 0;
ALTER TABLE catalog_directories ADD COLUMN device INTEGER NOT NULL DEFAULT 0;
ALTER TABLE catalog_directories ADD COLUMN inode INTEGER NOT NULL DEFAULT 0;
ALTER TABLE catalog_directories ADD COLUMN ctime_ns INTEGER NOT NULL DEFAULT 0;
CREATE TABLE catalog_dirty_directories(
 namespace TEXT NOT NULL,path TEXT NOT NULL,sequence INTEGER NOT NULL,
 recursive INTEGER NOT NULL DEFAULT 0 CHECK(recursive IN (0,1)),
 PRIMARY KEY(namespace,path)
);
CREATE INDEX catalog_dirty_sequence_idx ON catalog_dirty_directories(namespace,sequence,path);
CREATE TABLE catalog_consumers(namespace TEXT NOT NULL,consumer TEXT NOT NULL,checkpoint INTEGER NOT NULL DEFAULT 0,updated INTEGER NOT NULL,PRIMARY KEY(namespace,consumer));
ALTER TABLE core_events ADD COLUMN operation_id TEXT NOT NULL DEFAULT '';
ALTER TABLE core_events ADD COLUMN old_content_version INTEGER;
ALTER TABLE core_events ADD COLUMN content_version INTEGER;
ALTER TABLE core_events ADD COLUMN actor_id TEXT NOT NULL DEFAULT '';
ALTER TABLE core_events ADD COLUMN permission_epoch INTEGER NOT NULL DEFAULT 0;
CREATE UNIQUE INDEX core_events_operation_idx ON core_events(namespace,operation_id) WHERE operation_id<>'';
CREATE INDEX file_metadata_recent_idx ON file_metadata(owner_id,scope,accessed DESC,path);
CREATE INDEX file_metadata_favorite_idx ON file_metadata(owner_id,scope,path) WHERE favorite=1;
CREATE TABLE quota_shadow(
 namespace TEXT NOT NULL,kind TEXT NOT NULL,root_device INTEGER NOT NULL DEFAULT 0,root_inode INTEGER NOT NULL DEFAULT 0,
 used_bytes INTEGER NOT NULL DEFAULT 0 CHECK(used_bytes>=0),observed_seq INTEGER NOT NULL DEFAULT 0,
 state TEXT NOT NULL DEFAULT 'unknown' CHECK(state IN ('unknown','fresh','dirty','error')),
 policy_version INTEGER NOT NULL DEFAULT 1,checked_at INTEGER NOT NULL DEFAULT 0,attempted_at INTEGER NOT NULL DEFAULT 0,error_code TEXT NOT NULL DEFAULT '',
 PRIMARY KEY(namespace,kind)
);
-- There is intentionally no admission-authority flag: these rows are display
-- snapshots until an independently verified kernel quota controls every writer.
DELETE FROM catalog_terms;
UPDATE catalog_state SET dirty=1,full_required=1;
UPDATE catalog_directories SET last_scan=0;
