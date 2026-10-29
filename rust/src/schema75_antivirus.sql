-- Version-bound antivirus jobs and bounded private scan artifacts.
-- Existing verdicts have no artifact and therefore cannot authorize strict
-- public access until a fresh scan has produced a pinned copy.
ALTER TABLE antivirus_queue ADD COLUMN generation INTEGER NOT NULL DEFAULT 1 CHECK(generation>0);
ALTER TABLE antivirus_queue ADD COLUMN state TEXT NOT NULL DEFAULT 'queued' CHECK(state IN ('queued','running'));
ALTER TABLE antivirus_queue ADD COLUMN owner TEXT NOT NULL DEFAULT '';
ALTER TABLE antivirus_queue ADD COLUMN lease_fence INTEGER NOT NULL DEFAULT 0 CHECK(lease_fence>=0);
ALTER TABLE antivirus_queue ADD COLUMN lease_expires INTEGER NOT NULL DEFAULT 0;
ALTER TABLE antivirus_queue ADD COLUMN retry_at INTEGER NOT NULL DEFAULT 0;
CREATE INDEX antivirus_queue_ready ON antivirus_queue(state,retry_at,lease_expires,enqueued,id);

ALTER TABLE antivirus_scans ADD COLUMN ctime_ns INTEGER NOT NULL DEFAULT 0;
ALTER TABLE antivirus_scans ADD COLUMN blob_id TEXT NOT NULL DEFAULT '' CHECK(length(blob_id)<=64);
ALTER TABLE antivirus_scans ADD COLUMN source_retained INTEGER NOT NULL DEFAULT 0 CHECK(source_retained IN (0,1));
CREATE INDEX antivirus_scans_blob ON antivirus_scans(blob_id);

-- A row reserves size bytes before a file is created. Both staging and ready
-- artifacts count against one byte/count budget, including crashed work until
-- cleanup has removed its file. These records are not user quota reservations.
CREATE TABLE antivirus_blobs(
  id TEXT PRIMARY KEY CHECK(length(id)=48),
  size INTEGER NOT NULL CHECK(size>=0),
  digest TEXT NOT NULL DEFAULT '' CHECK(length(digest)<=64),
  state TEXT NOT NULL DEFAULT 'staging' CHECK(state IN ('staging','ready')),
  retention_class TEXT NOT NULL DEFAULT 'unknown' CHECK(retention_class IN ('unknown','clean','evidence','ephemeral')),
  queue_id INTEGER NOT NULL,
  generation INTEGER NOT NULL CHECK(generation>0),
  lease_fence INTEGER NOT NULL CHECK(lease_fence>0),
  owner TEXT NOT NULL,
  -- Standalone pre-publication upload scans have queue_id=0 and use this lease.
  expires INTEGER NOT NULL DEFAULT 0,
  device INTEGER NOT NULL DEFAULT 0,
  inode INTEGER NOT NULL DEFAULT 0,
  modified_ns INTEGER NOT NULL DEFAULT 0,
  ctime_ns INTEGER NOT NULL DEFAULT 0,
  created INTEGER NOT NULL,
  updated INTEGER NOT NULL
);
CREATE INDEX antivirus_blobs_cleanup ON antivirus_blobs(updated,queue_id);
CREATE INDEX antivirus_blobs_lru ON antivirus_blobs(retention_class,state,updated,id);

-- Evidence keeps its original source and signature after antivirus_scans is
-- replaced by a later result. This is a retained historical copy, not a move.
CREATE TABLE antivirus_evidence(
  blob_id TEXT PRIMARY KEY REFERENCES antivirus_blobs(id) ON DELETE RESTRICT,
  namespace TEXT NOT NULL,
  path TEXT NOT NULL,
  signature TEXT NOT NULL,
  source_device INTEGER NOT NULL,
  source_inode INTEGER NOT NULL,
  source_modified_ns INTEGER NOT NULL,
  source_ctime_ns INTEGER NOT NULL,
  source_retained INTEGER NOT NULL DEFAULT 1 CHECK(source_retained=1),
  scanned INTEGER NOT NULL
);
CREATE INDEX antivirus_evidence_scanned ON antivirus_evidence(scanned DESC,blob_id);
