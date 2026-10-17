CREATE TABLE namespace_locations (
    namespace TEXT PRIMARY KEY,
    generation INTEGER NOT NULL CHECK(generation > 0),
    relative_root TEXT NOT NULL,
    identity_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('activating','active')),
    move_id TEXT NOT NULL UNIQUE,
    record_mac BLOB NOT NULL CHECK(length(record_mac) = 32),
    updated INTEGER NOT NULL
);

CREATE TABLE namespace_move_targets (
    namespace TEXT NOT NULL,
    target_id TEXT NOT NULL,
    policy_sha256 TEXT NOT NULL CHECK(length(policy_sha256) = 64),
    policy_generation INTEGER NOT NULL CHECK(policy_generation > 0),
    contract_json TEXT NOT NULL,
    source_identity_json TEXT NOT NULL,
    target_identity_json TEXT NOT NULL,
    source_relative TEXT NOT NULL,
    target_relative TEXT NOT NULL,
    preflight_json TEXT NOT NULL DEFAULT '{}',
    state TEXT NOT NULL CHECK(state IN ('ready','unavailable')),
    reason TEXT NOT NULL DEFAULT '',
    observed INTEGER NOT NULL,
    PRIMARY KEY(namespace, target_id)
);

CREATE TABLE namespace_moves (
    id TEXT PRIMARY KEY,
    namespace TEXT NOT NULL,
    scope TEXT NOT NULL,
    submitter_id TEXT NOT NULL,
    source_generation INTEGER NOT NULL CHECK(source_generation >= 0),
    target_generation INTEGER NOT NULL CHECK(target_generation = source_generation + 1),
    source_relative TEXT NOT NULL,
    target_relative TEXT NOT NULL,
    source_identity_json TEXT NOT NULL,
    target_identity_json TEXT NOT NULL,
    policy_sha256 TEXT NOT NULL CHECK(length(policy_sha256) = 64),
    contract_json TEXT NOT NULL,
    prepared_json TEXT NOT NULL,
    phase TEXT NOT NULL CHECK(phase IN ('planned','copying','copied','quiescing','frozen','verifying','verified','committing','committed','cancelled','failed')),
    source_frozen INTEGER NOT NULL DEFAULT 0 CHECK(source_frozen IN (0,1)),
    kernel_guard_json TEXT,
    manifest_sha256 TEXT,
    verification_mac TEXT,
    manifest_files INTEGER NOT NULL DEFAULT 0 CHECK(manifest_files >= 0),
    manifest_bytes INTEGER NOT NULL DEFAULT 0 CHECK(manifest_bytes >= 0),
    copied_bytes INTEGER NOT NULL DEFAULT 0 CHECK(copied_bytes >= 0),
    retained_until INTEGER NOT NULL,
    last_error TEXT NOT NULL DEFAULT '',
    created INTEGER NOT NULL,
    updated INTEGER NOT NULL,
    committed INTEGER,
    job_id TEXT,
    lease_owner TEXT,
    lease_until INTEGER,
    lease_generation INTEGER NOT NULL DEFAULT 0 CHECK(lease_generation >= 0)
);
CREATE UNIQUE INDEX namespace_move_one_unfinished
    ON namespace_moves(namespace) WHERE phase NOT IN ('committed','cancelled');
CREATE INDEX namespace_move_submitter ON namespace_moves(submitter_id, created DESC);

CREATE TABLE namespace_move_entries (
    move_id TEXT NOT NULL REFERENCES namespace_moves(id),
    relative_path BLOB NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('directory','file','symlink','hardlink')),
    source_fingerprint TEXT NOT NULL,
    target_fingerprint TEXT,
    metadata_json TEXT NOT NULL,
    content_sha256 TEXT,
    bytes INTEGER NOT NULL CHECK(bytes >= 0),
    phase TEXT NOT NULL CHECK(phase IN ('pending','copied','verified')),
    updated INTEGER NOT NULL,
    PRIMARY KEY(move_id, relative_path)
);

CREATE TABLE namespace_write_barriers (
    namespace TEXT PRIMARY KEY,
    move_id TEXT NOT NULL UNIQUE REFERENCES namespace_moves(id),
    source_generation INTEGER NOT NULL CHECK(source_generation >= 0),
    created INTEGER NOT NULL
);

-- An admission that resolved its path before quiescence cannot insert a new
-- durable writer after the barrier transaction commits. Publication and
-- recovery continue to perform their descriptor and generation checks.
CREATE TRIGGER namespace_move_upload_insert
BEFORE INSERT ON upload_sessions
WHEN NEW.state IN ('created','uploading') AND EXISTS(
 SELECT 1 FROM namespace_write_barriers WHERE namespace=
 CASE WHEN NEW.scope='home' THEN 'home:'||NEW.owner_id ELSE NEW.scope END)
BEGIN SELECT RAISE(ABORT,'namespace-move-write-barrier'); END;
CREATE TRIGGER namespace_move_upload_update
BEFORE UPDATE ON upload_sessions
WHEN NEW.state IN ('created','uploading') AND EXISTS(
 SELECT 1 FROM namespace_write_barriers WHERE namespace=
 CASE WHEN NEW.scope='home' THEN 'home:'||NEW.owner_id ELSE NEW.scope END)
BEGIN SELECT RAISE(ABORT,'namespace-move-write-barrier'); END;
CREATE TRIGGER namespace_move_publication_insert
BEFORE INSERT ON upload_publications
WHEN NEW.state='prepared' AND EXISTS(
 SELECT 1 FROM namespace_write_barriers WHERE namespace=
 CASE WHEN NEW.scope='home' THEN 'home:'||NEW.owner_id ELSE NEW.scope END)
BEGIN SELECT RAISE(ABORT,'namespace-move-write-barrier'); END;
CREATE TRIGGER namespace_move_publication_update
BEFORE UPDATE ON upload_publications
WHEN NEW.state='prepared' AND EXISTS(
 SELECT 1 FROM namespace_write_barriers WHERE namespace=
 CASE WHEN NEW.scope='home' THEN 'home:'||NEW.owner_id ELSE NEW.scope END)
BEGIN SELECT RAISE(ABORT,'namespace-move-write-barrier'); END;
CREATE TRIGGER namespace_move_mutation_insert
BEFORE INSERT ON mutation_journal
WHEN NEW.state='prepared' AND EXISTS(
 SELECT 1 FROM namespace_write_barriers WHERE namespace=
 CASE WHEN NEW.scope='home' THEN 'home:'||NEW.actor_id ELSE NEW.scope END)
BEGIN SELECT RAISE(ABORT,'namespace-move-write-barrier'); END;
CREATE TRIGGER namespace_move_mutation_update
BEFORE UPDATE ON mutation_journal
WHEN NEW.state='prepared' AND EXISTS(
 SELECT 1 FROM namespace_write_barriers WHERE namespace=
 CASE WHEN NEW.scope='home' THEN 'home:'||NEW.actor_id ELSE NEW.scope END)
BEGIN SELECT RAISE(ABORT,'namespace-move-write-barrier'); END;
