-- Expand alongside the v1 tables. Their rows remain available to an older
-- binary during a read-only rollback; new writers require this schema.
CREATE TABLE sync_namespace_objects(
 namespace TEXT NOT NULL,file_id TEXT NOT NULL,path TEXT NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>=1),size INTEGER NOT NULL CHECK(size>=0),
 mtime_ns INTEGER NOT NULL,ctime_ns INTEGER NOT NULL,device INTEGER NOT NULL,inode INTEGER NOT NULL,
 deleted INTEGER NOT NULL CHECK(deleted IN (0,1)),updated INTEGER NOT NULL,last_seq INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(namespace,file_id)
);
CREATE UNIQUE INDEX sync_namespace_active_path_idx ON sync_namespace_objects(namespace,path) WHERE deleted=0;
CREATE TABLE sync_namespace_changes(
 seq INTEGER PRIMARY KEY AUTOINCREMENT,namespace TEXT NOT NULL,file_id TEXT NOT NULL,
 kind TEXT NOT NULL CHECK(kind IN ('create','update','rename','delete')),
 path TEXT NOT NULL,old_path TEXT,revision INTEGER NOT NULL CHECK(revision>=1),
 size INTEGER NOT NULL CHECK(size>=0),mtime_ns INTEGER NOT NULL,ctime_ns INTEGER NOT NULL,created INTEGER NOT NULL
);
CREATE INDEX sync_namespace_changes_seq_idx ON sync_namespace_changes(namespace,seq);
CREATE INDEX sync_namespace_changes_file_idx ON sync_namespace_changes(namespace,file_id,seq);
CREATE TABLE sync_namespace_state(
 namespace TEXT PRIMARY KEY,epoch TEXT NOT NULL,min_cursor INTEGER NOT NULL DEFAULT 0,
 max_seq INTEGER NOT NULL DEFAULT 0,initialized INTEGER NOT NULL DEFAULT 0 CHECK(initialized IN (0,1)),
 updated INTEGER NOT NULL
);
CREATE TABLE sync_projection_dirty(
 id INTEGER PRIMARY KEY AUTOINCREMENT,namespace TEXT NOT NULL,file_id TEXT NOT NULL,
 UNIQUE(namespace,file_id)
);
CREATE TABLE sync_bootstrap_leases(
 id TEXT PRIMARY KEY,namespace TEXT NOT NULL,owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 context TEXT NOT NULL,checkpoint INTEGER NOT NULL,expires INTEGER NOT NULL,created INTEGER NOT NULL
);
CREATE INDEX sync_bootstrap_namespace_expiry_idx ON sync_bootstrap_leases(namespace,expires);
CREATE INDEX sync_bootstrap_owner_expiry_idx ON sync_bootstrap_leases(owner_id,expires);

-- Preserve the numeric cursor and stable IDs already stored by v1 home clients.
INSERT INTO sync_namespace_changes(seq,namespace,file_id,kind,path,old_path,revision,size,mtime_ns,ctime_ns,created)
 SELECT seq,'home:'||owner_id,file_id,kind,path,old_path,revision,size,mtime_ns,ctime_ns,created FROM sync_changes;
INSERT INTO sync_namespace_objects(namespace,file_id,path,revision,size,mtime_ns,ctime_ns,device,inode,deleted,updated,last_seq)
 SELECT 'home:'||o.owner_id,o.file_id,o.path,o.revision,o.size,o.mtime_ns,o.ctime_ns,o.device,o.inode,o.deleted,o.updated,
 COALESCE((SELECT MAX(c.seq) FROM sync_changes c WHERE c.owner_id=o.owner_id AND c.scope=o.scope AND c.file_id=o.file_id),0)
 FROM sync_objects o;
INSERT INTO sync_namespace_state(namespace,epoch,min_cursor,max_seq,updated)
 SELECT 'home:'||u.id,lower(hex(randomblob(16))),COALESCE(s.min_cursor,0),
 COALESCE((SELECT MAX(c.seq) FROM sync_changes c WHERE c.owner_id=u.id AND c.scope='home'),0),0
 FROM users u LEFT JOIN sync_feed_state s ON s.owner_id=u.id AND s.scope='home';
UPDATE file_catalog SET
 file_id=(SELECT s.file_id FROM sync_objects s WHERE file_catalog.namespace='home:'||s.owner_id AND s.scope='home' AND s.path=file_catalog.path AND s.deleted=0),
 content_version=MAX(content_version,(SELECT s.revision FROM sync_objects s WHERE file_catalog.namespace='home:'||s.owner_id AND s.scope='home' AND s.path=file_catalog.path AND s.deleted=0))
 WHERE deleted=0 AND EXISTS(SELECT 1 FROM sync_objects s WHERE file_catalog.namespace='home:'||s.owner_id AND s.scope='home' AND s.path=file_catalog.path AND s.deleted=0);

-- Triggers record IDs only. Filesystem observation stays in the catalog worker;
-- a short projection transaction coalesces delete+insert into one rename.
CREATE TRIGGER sync_catalog_insert AFTER INSERT ON file_catalog
 WHEN NEW.directory=0 AND NEW.file_id<>'' BEGIN
 INSERT INTO sync_projection_dirty(namespace,file_id) VALUES(NEW.namespace,NEW.file_id)
 ON CONFLICT(namespace,file_id) DO NOTHING;
END;
CREATE TRIGGER sync_catalog_update AFTER UPDATE ON file_catalog
 WHEN (NEW.directory=0 OR OLD.directory=0) AND NEW.file_id<>'' AND
 (NEW.file_id<>OLD.file_id OR NEW.path<>OLD.path OR NEW.deleted<>OLD.deleted OR NEW.content_pending<>OLD.content_pending OR
 NEW.content_version<>OLD.content_version OR NEW.size<>OLD.size OR NEW.modified_ns<>OLD.modified_ns OR
 NEW.ctime_ns<>OLD.ctime_ns OR NEW.device<>OLD.device OR NEW.inode<>OLD.inode OR NEW.directory<>OLD.directory) BEGIN
 INSERT INTO sync_projection_dirty(namespace,file_id) VALUES(NEW.namespace,NEW.file_id)
 ON CONFLICT(namespace,file_id) DO NOTHING;
 INSERT INTO sync_projection_dirty(namespace,file_id) SELECT OLD.namespace,OLD.file_id WHERE OLD.file_id<>NEW.file_id AND OLD.file_id<>''
 ON CONFLICT(namespace,file_id) DO NOTHING;
END;
CREATE TRIGGER sync_catalog_delete AFTER DELETE ON file_catalog
 WHEN OLD.directory=0 AND OLD.file_id<>'' BEGIN
 INSERT INTO sync_projection_dirty(namespace,file_id) VALUES(OLD.namespace,OLD.file_id)
 ON CONFLICT(namespace,file_id) DO NOTHING;
END;
INSERT INTO sync_projection_dirty(namespace,file_id) SELECT DISTINCT namespace,file_id FROM file_catalog WHERE directory=0 AND file_id<>'';
INSERT INTO sync_projection_dirty(namespace,file_id) SELECT namespace,file_id FROM sync_namespace_objects WHERE 1
 ON CONFLICT(namespace,file_id) DO NOTHING;

-- A replacement moves the displaced inode rather than copying its current
-- bytes. The journal must survive EXCHANGE and directory fsync independently
-- of the upload receipt. Automatic version retention excludes every referenced
-- version_id: an already-open external writer may still append to that inode.
CREATE TABLE sync_replacements(
 -- Terminal upload sessions may be pruned. Keep their durable receipt and
 -- retained-version pin until explicit owner erasure, independently of that
 -- upload row's lifetime.
 upload_id TEXT PRIMARY KEY,
 owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 namespace TEXT NOT NULL,target_path TEXT NOT NULL,version_id TEXT NOT NULL UNIQUE,
 state TEXT NOT NULL CHECK(state IN ('prepared','exchanged','preserved','committed','conflict','aborted','blocked')),
 payload TEXT NOT NULL CHECK(json_valid(payload)),
 receipt TEXT CHECK(receipt IS NULL OR (json_valid(receipt) AND length(receipt)<=65536)),
 error_code TEXT,created INTEGER NOT NULL,updated INTEGER NOT NULL
);
CREATE UNIQUE INDEX sync_replacements_pending_target_idx ON sync_replacements(namespace,target_path)
 WHERE state IN ('prepared','exchanged','preserved','blocked');
CREATE INDEX sync_replacements_recovery_idx ON sync_replacements(state,updated,upload_id);

-- First-time uploads need the same fixed replay response as replacements.
-- Keep receipts independent of terminal upload-session pruning.
CREATE TABLE sync_upload_receipts(
 upload_id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 namespace TEXT NOT NULL,source_device INTEGER NOT NULL,source_inode INTEGER NOT NULL,
 source_size INTEGER NOT NULL CHECK(source_size>=0),mtime_ns INTEGER NOT NULL,ctime_ns INTEGER NOT NULL,
 sha256 TEXT NOT NULL CHECK(length(sha256)=64),
 body TEXT NOT NULL CHECK(json_valid(body) AND length(body)<=65536),created INTEGER NOT NULL
);
CREATE INDEX sync_upload_receipts_owner_idx ON sync_upload_receipts(owner_id,created);
-- A sync writer that resolved its source before namespace quiescence cannot
-- create/reactivate a durable replacement after the barrier transaction.
CREATE TRIGGER namespace_move_sync_replacement_insert
BEFORE INSERT ON sync_replacements
WHEN NEW.state IN ('prepared','exchanged','preserved','blocked') AND EXISTS(
 SELECT 1 FROM namespace_write_barriers WHERE namespace=NEW.namespace)
BEGIN SELECT RAISE(ABORT,'namespace-move-write-barrier'); END;
CREATE TRIGGER namespace_move_sync_replacement_update
BEFORE UPDATE ON sync_replacements
WHEN NEW.state IN ('prepared','exchanged','preserved','blocked') AND EXISTS(
 SELECT 1 FROM namespace_write_barriers WHERE namespace=NEW.namespace)
BEGIN SELECT RAISE(ABORT,'namespace-move-write-barrier'); END;
