use crate::{config::Config, perf, security};
use anyhow::{Context, Result, bail};
use once_cell::sync::Lazy;
use rusqlite::{Connection, OpenFlags, params};
use std::{
    collections::HashMap,
    env,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    ops::{Deref, DerefMut},
    os::{
        fd::AsRawFd,
        unix::fs::{OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const BASE_SCHEMA_VERSION: i64 = 46;
pub const SCHEMA_VERSION: i64 = 99;
pub const FEATURE_NAMES: [&str; 13] = [
    "backup",
    "restore",
    "media",
    "smart_ingest",
    "webdav",
    "network_drive",
    "nfs",
    "sftp",
    "dlna",
    "resumable_upload",
    "dedupe",
    "pim",
    "federation",
];
const DEFAULT_ON: [&str; 3] = ["media", "resumable_upload", "pim"];

struct MigrationLock(File);
impl Drop for MigrationLock {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut value = OsString::from(path.as_os_str());
    value.push(suffix);
    PathBuf::from(value)
}

/// Root (the maintenance service, or an administrator's command) must not leave files
/// that the web server, which owns the data folder, cannot open. Only root's own files change.
fn hand_over(path: &Path) -> Result<()> {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
    if unsafe { libc::geteuid() } != 0 {
        return Ok(());
    }
    let Some(parent) = path.parent() else { return Ok(()) };
    let owner = fs::metadata(parent)?;
    let file = match fs::symlink_metadata(path) {
        Ok(value) => value,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if owner.uid() == 0 || file.uid() != 0 || !file.is_file() || file.nlink() != 1 {
        return Ok(());
    }
    let raw = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    if unsafe { libc::lchown(raw.as_ptr(), owner.uid(), owner.gid()) } != 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| format!("hand over {}", path.display()));
    }
    Ok(())
}

fn migration_lock(path: &Path) -> Result<MigrationLock> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let lock_path = sidecar(path, ".migration.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .open(&lock_path)
        .with_context(|| format!("open migration lock {}", lock_path.display()))?;
    fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o600))?;
    hand_over(&lock_path)?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error()).context("lock schema migration");
    }
    Ok(MigrationLock(file))
}

fn private_sqlite_files(path: &Path) -> Result<()> {
    for candidate in [path.to_path_buf(), sidecar(path, "-wal"), sidecar(path, "-shm")] {
        hand_over(&candidate)?;
        match fs::set_permissions(&candidate, fs::Permissions::from_mode(0o600)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).with_context(|| format!("secure sqlite {}", candidate.display())),
        }
    }
    Ok(())
}

type PoolKey = (PathBuf, bool);
static CONNECTION_POOL: Lazy<Mutex<HashMap<PoolKey, Vec<Connection>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
const RW_POOL_PER_DB: usize = 8;
const RO_POOL_PER_DB: usize = 16;
const MAX_POOL_DATABASES: usize = 8;

pub struct DbConnection {
    conn: Option<Connection>,
    path: PathBuf,
    read_only: bool,
    poolable: bool,
}
impl DbConnection {
    /// Close this handle on drop instead of retaining its TEMP database in the pool.
    pub(crate) fn retire(&mut self) {
        self.poolable = false;
    }
    /// Keep the observation's larger main-page cache out of the ordinary pool.
    /// This is an advisory 16 MiB page-cache target, not a total memory limit.
    pub(crate) fn prepare_catalog_observation(&mut self) -> Result<()> {
        self.retire();
        self.pragma_update(Some("main"), "cache_size", -16_384_i64)?;
        Ok(())
    }
}
impl Deref for DbConnection {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("db connection present")
    }
}
impl DerefMut for DbConnection {
    fn deref_mut(&mut self) -> &mut Connection {
        self.conn.as_mut().expect("db connection present")
    }
}
impl Drop for DbConnection {
    fn drop(&mut self) {
        let Some(conn) = self.conn.take() else { return };
        if !self.poolable || !conn.is_autocommit() {
            return;
        }
        let max = if self.read_only { RO_POOL_PER_DB } else { RW_POOL_PER_DB };
        let mut pool = CONNECTION_POOL.lock().unwrap();
        let key = (self.path.clone(), self.read_only);
        if !pool.contains_key(&key) && pool.len() >= MAX_POOL_DATABASES {
            return;
        }
        let entries = pool.entry(key).or_default();
        if entries.len() < max {
            entries.push(conn)
        }
    }
}
fn pooled(path: &Path, read_only: bool) -> Option<Connection> {
    if cfg!(test) {
        return None;
    }
    let mut pool = CONNECTION_POOL.lock().unwrap();
    let key = (path.to_path_buf(), read_only);
    let conn = pool.get_mut(&key).and_then(Vec::pop);
    if pool.get(&key).is_some_and(Vec::is_empty) {
        pool.remove(&key);
    }
    conn
}
fn configure(conn: &mut Connection, read_only: bool) -> Result<()> {
    conn.busy_timeout(Duration::from_secs(15))?;
    conn.set_prepared_statement_cache_capacity(256);
    conn.trace_v2(
        rusqlite::trace::TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(|event: rusqlite::trace::TraceEvent<'_>| {
            if let rusqlite::trace::TraceEvent::Profile(statement, duration) = event {
                perf::db_profile(&statement.sql(), duration)
            }
        }),
    )?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    // The part after the last dot, in lower case. Search asks for the type of every file, and
    // sixty pattern comparisons per file took most of the time of a search.
    conn.create_scalar_function(
        "file_suffix",
        1,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8 | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
        |context| {
            Ok(context
                .get_raw(0)
                .as_str()
                .ok()
                .and_then(|path| path.rsplit_once('.'))
                .map(|(_, suffix)| suffix.to_ascii_lowercase())
                .unwrap_or_default())
        },
    )?;
    // A transaction that reads first and writes later fails at once when somebody else wrote in
    // between; the busy timeout does not apply. Taking the write lock at the start makes it wait.
    if !read_only {
        conn.set_transaction_behavior(rusqlite::TransactionBehavior::Immediate)
    }
    if read_only {
        conn.pragma_update(None, "query_only", "ON")?;
    } else {
        let journal: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
        if !journal.eq_ignore_ascii_case("wal") {
            conn.pragma_update(None, "journal_mode", "WAL")?;
        }
        conn.pragma_update(None, "secure_delete", "ON")?;
    }
    Ok(())
}
fn open_connection(path: &Path, read_only: bool) -> Result<DbConnection> {
    if read_only {
        perf::db_open_ro()
    } else {
        perf::db_open_rw()
    }
    if !read_only {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
    }
    if let Some(conn) = pooled(path, read_only) {
        perf::db_pool_hit(!read_only);
        return Ok(DbConnection { conn: Some(conn), path: path.to_path_buf(), read_only, poolable: true });
    }
    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_FULL_MUTEX
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_FULL_MUTEX
    };
    let mut conn = Connection::open_with_flags(path, flags)
        .with_context(|| format!("open sqlite{} {}", if read_only { " read-only" } else { "" }, path.display()))?;
    configure(&mut conn, read_only)?;
    perf::db_physical(!read_only);
    Ok(DbConnection { conn: Some(conn), path: path.to_path_buf(), read_only, poolable: !cfg!(test) })
}
pub fn open(path: &Path) -> Result<DbConnection> {
    open_connection(path, false)
}
pub fn open_readonly(path: &Path) -> Result<DbConnection> {
    open_connection(path, true)
}

fn migrate_46_to_47(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "ALTER TABLE backup_schedules ADD COLUMN repository_id TEXT;
         ALTER TABLE backup_schedules ADD COLUMN source_owner_id TEXT;
         ALTER TABLE backup_schedules ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0 CHECK(deleted IN (0,1));
         ALTER TABLE backup_runs ADD COLUMN repository_id TEXT;
         ALTER TABLE backup_runs ADD COLUMN snapshot_id TEXT;
         ALTER TABLE backup_runs ADD COLUMN source_owner_id TEXT;
         ALTER TABLE backup_runs ADD COLUMN owner TEXT;
         ALTER TABLE backup_runs ADD COLUMN lease_expires INTEGER;
         ALTER TABLE backup_runs ADD COLUMN files INTEGER;
         ALTER TABLE backup_runs ADD COLUMN logical_bytes INTEGER;
         ALTER TABLE backup_runs ADD COLUMN format_version INTEGER;
         ALTER TABLE backup_runs ADD COLUMN pruned INTEGER NOT NULL DEFAULT 0 CHECK(pruned IN (0,1));
         ALTER TABLE backup_runs ADD COLUMN prune_detail TEXT;
         ALTER TABLE restore_requests ADD COLUMN repository_id TEXT;
         ALTER TABLE restore_requests ADD COLUMN scope TEXT;
         ALTER TABLE restore_requests ADD COLUMN source_owner_id TEXT;
         ALTER TABLE restore_requests ADD COLUMN finalized INTEGER NOT NULL DEFAULT 0 CHECK(finalized IN (0,1));
         CREATE TABLE backup_prune_jobs(
           id TEXT PRIMARY KEY,
           schedule_id TEXT,
           repository_id TEXT NOT NULL,
           target TEXT NOT NULL,
           stale_snapshot_ids TEXT NOT NULL,
           retained_snapshot_ids TEXT NOT NULL,
           plan_json TEXT,
           state TEXT NOT NULL CHECK(state IN ('queued','planned','manifests_deleted','complete','failed')),
           detail TEXT,
           attempts INTEGER NOT NULL DEFAULT 0,
           retry_at INTEGER NOT NULL DEFAULT 0,
           created INTEGER NOT NULL,
           updated INTEGER NOT NULL
         );
         CREATE TABLE backup_restore_drills(
           id TEXT PRIMARY KEY,
           schedule_id TEXT,
           repository_id TEXT NOT NULL,
           target TEXT NOT NULL,
           snapshot_id TEXT NOT NULL,
           scope TEXT NOT NULL,
           source_owner_id TEXT NOT NULL,
           backup_finished INTEGER NOT NULL,
           requested_by TEXT REFERENCES users(id),
           state TEXT NOT NULL CHECK(state IN ('queued','running','succeeded','failed')),
           detail TEXT NOT NULL DEFAULT '',
           owner TEXT,
           created INTEGER NOT NULL,
           started INTEGER,
           finished INTEGER,
           updated INTEGER NOT NULL,
           files INTEGER,
           logical_bytes INTEGER,
           format_version INTEGER,
           rpo_seconds INTEGER,
           verify_ms INTEGER,
           restore_ms INTEGER,
           rto_ms INTEGER
         );",
    )?;
    tx.execute(
        "UPDATE backup_schedules SET repository_id='repo-'||id WHERE repository_id IS NULL OR repository_id=''",
        [],
    )?;
    tx.execute(
        "UPDATE backup_schedules SET source_owner_id=created_by WHERE source_owner_id IS NULL OR source_owner_id=''",
        [],
    )?;
    tx.execute_batch(
        "CREATE UNIQUE INDEX backup_schedules_repository_id_idx ON backup_schedules(repository_id) WHERE repository_id IS NOT NULL;
         CREATE INDEX backup_schedules_due_v47_idx ON backup_schedules(enabled,deleted,next_run,id);
         CREATE INDEX backup_runs_repository_started_idx ON backup_runs(repository_id,started DESC,id DESC);
         CREATE INDEX backup_runs_running_lease_idx ON backup_runs(state,lease_expires,id);
         CREATE UNIQUE INDEX backup_runs_one_running_per_schedule_idx ON backup_runs(schedule_id) WHERE schedule_id IS NOT NULL AND state='running';
         CREATE UNIQUE INDEX backup_runs_repository_snapshot_idx ON backup_runs(repository_id,snapshot_id) WHERE repository_id IS NOT NULL AND snapshot_id IS NOT NULL;
         CREATE INDEX backup_prune_jobs_state_idx ON backup_prune_jobs(state,retry_at,updated,id);
         CREATE INDEX backup_restore_drills_state_idx ON backup_restore_drills(state,updated,created,id);"
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(47,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_47_to_48(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE sync_objects(
           owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           scope TEXT NOT NULL CHECK(scope='home'),
           file_id TEXT NOT NULL,
           path TEXT NOT NULL,
           revision INTEGER NOT NULL CHECK(revision>=1),
           size INTEGER NOT NULL CHECK(size>=0),
           mtime_ns INTEGER NOT NULL,
           ctime_ns INTEGER NOT NULL,
           device INTEGER NOT NULL,
           inode INTEGER NOT NULL,
           deleted INTEGER NOT NULL DEFAULT 0 CHECK(deleted IN (0,1)),
           updated INTEGER NOT NULL,
           PRIMARY KEY(owner_id,scope,file_id)
         );
         CREATE UNIQUE INDEX sync_objects_active_path_idx ON sync_objects(owner_id,scope,path) WHERE deleted=0;
         CREATE INDEX sync_objects_identity_idx ON sync_objects(owner_id,scope,device,inode,deleted);
         CREATE TABLE sync_changes(
           seq INTEGER PRIMARY KEY AUTOINCREMENT,
           owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           scope TEXT NOT NULL CHECK(scope='home'),
           file_id TEXT NOT NULL,
           kind TEXT NOT NULL CHECK(kind IN ('create','update','rename','delete')),
           path TEXT NOT NULL,
           old_path TEXT,
           revision INTEGER NOT NULL CHECK(revision>=1),
           size INTEGER NOT NULL CHECK(size>=0),
           mtime_ns INTEGER NOT NULL,
           ctime_ns INTEGER NOT NULL,
           created INTEGER NOT NULL
         );
         CREATE INDEX sync_changes_owner_seq_idx ON sync_changes(owner_id,scope,seq);
         CREATE INDEX sync_changes_file_idx ON sync_changes(owner_id,scope,file_id,seq);
         CREATE TABLE sync_feed_state(
           owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           scope TEXT NOT NULL CHECK(scope='home'),
           min_cursor INTEGER NOT NULL DEFAULT 0 CHECK(min_cursor>=0),
           updated INTEGER NOT NULL,
           PRIMARY KEY(owner_id,scope)
         );",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(48,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_48_to_49(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "ALTER TABLE upload_sessions ADD COLUMN media_sha256 TEXT;
         ALTER TABLE upload_sessions ADD COLUMN media_captured_at INTEGER;
         ALTER TABLE upload_sessions ADD COLUMN media_mime TEXT NOT NULL DEFAULT '';
         ALTER TABLE media_assets ADD COLUMN content_sha256 TEXT;
         ALTER TABLE media_assets ADD COLUMN captured_at INTEGER;
         ALTER TABLE media_assets ADD COLUMN mime TEXT NOT NULL DEFAULT '';
         ALTER TABLE media_index_outbox ADD COLUMN content_sha256 TEXT;
         ALTER TABLE media_index_outbox ADD COLUMN captured_at INTEGER;
         ALTER TABLE media_index_outbox ADD COLUMN mime TEXT NOT NULL DEFAULT '';
         CREATE INDEX media_assets_content_idx
           ON media_assets(owner_id,scope,content_sha256,size)
           WHERE content_sha256 IS NOT NULL AND content_sha256<>'';",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(49,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_49_to_50(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "ALTER TABLE quota_reservations ADD COLUMN scope TEXT NOT NULL DEFAULT 'home';
         UPDATE quota_reservations
            SET scope=COALESCE((
                SELECT CASE
                    WHEN upload_sessions.scope='shared' THEN 'shared'
                    WHEN upload_sessions.scope LIKE 'team:%' THEN upload_sessions.scope
                    ELSE 'home'
                END
                  FROM upload_sessions
                 WHERE upload_sessions.reservation_id=quota_reservations.id
                 LIMIT 1
            ),'home');
         CREATE INDEX quota_reservations_scope_idx ON quota_reservations(scope,expires);",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(50,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_50_to_51(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch("ALTER TABLE devices ADD COLUMN client_key TEXT;")?;
    tx.execute(
        "DELETE FROM sessions
          WHERE revoked=1 OR expires<=?
             OR NOT EXISTS (
                  SELECT 1 FROM users u
                   WHERE u.id=sessions.user_id
                     AND sessions.epoch=u.session_epoch
                     AND u.state NOT IN ('disabled','retired')
             )
             OR EXISTS (
                  SELECT 1 FROM devices d
                   WHERE d.id=sessions.device_id
                     AND d.user_id=sessions.user_id
                     AND d.revoked=1
             )",
        params![now],
    )?;
    // Legacy rows have no durable browser-install key. Preserve only devices
    // that still back a live session; ambiguous offline trust is retired and
    // can be re-established after the next strong login.
    tx.execute(
        "UPDATE devices
            SET revoked=1
          WHERE revoked=0
            AND NOT EXISTS (
                SELECT 1
                  FROM sessions s JOIN users u ON u.id=s.user_id
                 WHERE s.user_id=devices.user_id
                   AND s.device_id=devices.id
                   AND s.revoked=0
                   AND s.expires>?
                   AND s.epoch=u.session_epoch
                   AND u.state NOT IN ('disabled','retired')
            )",
        params![now],
    )?;
    tx.execute_batch(
        "CREATE UNIQUE INDEX devices_active_client_key_idx
           ON devices(user_id,client_key)
           WHERE revoked=0 AND client_key IS NOT NULL AND client_key<>'';
         CREATE INDEX devices_user_active_seen_idx
           ON devices(user_id,revoked,last_seen DESC);",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(51,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_51_to_52(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE passkeys(
           id TEXT PRIMARY KEY,
           user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           credential_id TEXT NOT NULL UNIQUE,
           credential_json TEXT NOT NULL,
           label TEXT NOT NULL DEFAULT '',
           created INTEGER NOT NULL,
           last_used INTEGER NOT NULL DEFAULT 0,
           revoked INTEGER NOT NULL DEFAULT 0 CHECK(revoked IN (0,1))
         );
         CREATE INDEX passkeys_user_active_idx ON passkeys(user_id,revoked,created);
         ALTER TABLE sessions ADD COLUMN reauthenticated INTEGER NOT NULL DEFAULT 0;",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(52,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_52_to_53(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE content_identities(
           namespace TEXT NOT NULL,
           path TEXT NOT NULL,
           device INTEGER NOT NULL,
           inode INTEGER NOT NULL,
           size INTEGER NOT NULL,
           mtime_ns INTEGER NOT NULL,
           ctime_ns INTEGER NOT NULL,
           sha256 TEXT NOT NULL CHECK(length(sha256)=64),
           updated INTEGER NOT NULL,
           PRIMARY KEY(namespace,path)
         );
         CREATE INDEX content_identities_digest_idx ON content_identities(size,sha256);
         CREATE INDEX content_identities_inode_idx ON content_identities(device,inode,size,mtime_ns,ctime_ns);
         CREATE TABLE file_catalog(
           namespace TEXT NOT NULL,
           path TEXT NOT NULL,
           parent TEXT NOT NULL,
           name TEXT NOT NULL,
           name_fold TEXT NOT NULL,
           directory INTEGER NOT NULL CHECK(directory IN (0,1)),
           size INTEGER NOT NULL,
           modified_ns INTEGER NOT NULL,
           ctime_ns INTEGER NOT NULL,
           device INTEGER NOT NULL,
           inode INTEGER NOT NULL,
           mime TEXT NOT NULL DEFAULT '',
           search_text TEXT NOT NULL DEFAULT '',
           deleted INTEGER NOT NULL DEFAULT 0 CHECK(deleted IN (0,1)),
           updated INTEGER NOT NULL,
           PRIMARY KEY(namespace,path)
         );
         CREATE INDEX file_catalog_parent_idx ON file_catalog(namespace,parent,deleted,name_fold,path);
         CREATE INDEX file_catalog_name_idx ON file_catalog(namespace,deleted,name_fold,path);
         CREATE INDEX file_catalog_size_idx ON file_catalog(namespace,deleted,size,path);
         CREATE INDEX file_catalog_inode_idx ON file_catalog(device,inode,namespace,path);
         CREATE TABLE catalog_directories(
           namespace TEXT NOT NULL,
           path TEXT NOT NULL,
           generation INTEGER NOT NULL DEFAULT 0,
           last_scan INTEGER NOT NULL DEFAULT 0,
           mtime_ns INTEGER NOT NULL DEFAULT 0,
           updated INTEGER NOT NULL,
           PRIMARY KEY(namespace,path)
         );
         CREATE TABLE catalog_state(
           namespace TEXT PRIMARY KEY,
           generation INTEGER NOT NULL DEFAULT 0,
           last_scan INTEGER NOT NULL DEFAULT 0,
           dirty INTEGER NOT NULL DEFAULT 1 CHECK(dirty IN (0,1)),
           updated INTEGER NOT NULL
         );
         CREATE TABLE core_events(
           seq INTEGER PRIMARY KEY AUTOINCREMENT,
           namespace TEXT NOT NULL,
           kind TEXT NOT NULL,
           path TEXT NOT NULL,
           old_path TEXT,
           object_id TEXT,
           detail TEXT NOT NULL DEFAULT '{}',
           created INTEGER NOT NULL
         );
         CREATE INDEX core_events_namespace_seq_idx ON core_events(namespace,seq);",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(53,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_53_to_54(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE upload_parts(
           upload_id TEXT NOT NULL REFERENCES upload_sessions(id) ON DELETE CASCADE,
           part_index INTEGER NOT NULL CHECK(part_index>=0),
           size INTEGER NOT NULL CHECK(size>=0),
           durable_at INTEGER NOT NULL,
           PRIMARY KEY(upload_id,part_index)
         );
         CREATE INDEX upload_parts_upload_idx ON upload_parts(upload_id,part_index);
         CREATE TABLE core_jobs(
           id TEXT PRIMARY KEY,
           kind TEXT NOT NULL,
           dedupe_key TEXT,
           submitter_id TEXT REFERENCES users(id) ON DELETE SET NULL,
           payload TEXT NOT NULL DEFAULT '{}',
           result TEXT,
           state TEXT NOT NULL CHECK(state IN ('queued','running','succeeded','failed','cancelled')),
           owner TEXT,
           lease_expires INTEGER NOT NULL DEFAULT 0,
           lease_fence INTEGER NOT NULL DEFAULT 0,
           attempts INTEGER NOT NULL DEFAULT 0,
           max_attempts INTEGER NOT NULL DEFAULT 5,
           retry_at INTEGER NOT NULL DEFAULT 0,
           last_error TEXT,
           created INTEGER NOT NULL,
           updated INTEGER NOT NULL
         );
         CREATE UNIQUE INDEX core_jobs_active_dedupe_idx ON core_jobs(kind,dedupe_key)
           WHERE dedupe_key IS NOT NULL AND state IN ('queued','running');
         CREATE INDEX core_jobs_ready_idx ON core_jobs(state,retry_at,kind,created,id);
         CREATE INDEX core_jobs_submitter_idx ON core_jobs(kind,submitter_id,state,updated);
         CREATE TABLE catalog_terms(
           namespace TEXT NOT NULL,
           token TEXT NOT NULL,
           path TEXT NOT NULL,
           PRIMARY KEY(namespace,token,path),
           FOREIGN KEY(namespace,path) REFERENCES file_catalog(namespace,path) ON DELETE CASCADE
         );
         CREATE INDEX catalog_terms_lookup_idx ON catalog_terms(namespace,token,path);",
    )?;
    tx.execute("INSERT OR IGNORE INTO core_jobs(id,kind,dedupe_key,submitter_id,payload,result,state,owner,lease_expires,lease_fence,attempts,max_attempts,retry_at,last_error,created,updated) SELECT id,'media.derivative',id,submitter_id,payload,result,state,owner,lease_expires,lease_fence,attempts,max_attempts,retry_at,last_error,created,updated FROM worker_jobs WHERE worker='media'", [])?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(54,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_54_to_55(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE file_comments(
           seq INTEGER PRIMARY KEY AUTOINCREMENT,
           id TEXT NOT NULL UNIQUE,
           namespace TEXT NOT NULL,
           path TEXT NOT NULL,
           target_device INTEGER NOT NULL,
           target_inode INTEGER NOT NULL,
           author_id TEXT REFERENCES users(id) ON DELETE SET NULL,
           author_name TEXT NOT NULL,
           body TEXT,
           parent_id TEXT REFERENCES file_comments(id),
           created INTEGER NOT NULL,
           updated INTEGER NOT NULL,
           deleted INTEGER NOT NULL DEFAULT 0 CHECK(deleted IN (0,1)),
           CHECK((deleted=0 AND body IS NOT NULL AND length(body)>0) OR deleted=1)
         );
         CREATE INDEX file_comments_target_idx ON file_comments(namespace,path,seq);
         CREATE INDEX file_comments_author_idx ON file_comments(author_id,created);
         CREATE TABLE comment_mentions(
           seq INTEGER PRIMARY KEY AUTOINCREMENT,
           comment_id TEXT NOT NULL REFERENCES file_comments(id) ON DELETE CASCADE,
           user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           created INTEGER NOT NULL,
           read_at INTEGER NOT NULL DEFAULT 0,
           UNIQUE(comment_id,user_id)
         );
         CREATE INDEX comment_mentions_inbox_idx ON comment_mentions(user_id,read_at,seq);",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(55,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_55_to_56(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE oidc_login_states(
           state_hash BLOB PRIMARY KEY CHECK(length(state_hash)=32),
           nonce_hash BLOB NOT NULL CHECK(length(nonce_hash)=32),
           verifier_ciphertext BLOB NOT NULL,
           verifier_nonce BLOB NOT NULL CHECK(length(verifier_nonce)=12),
           link_user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
           remember INTEGER NOT NULL DEFAULT 0 CHECK(remember IN (0,1)),
           created INTEGER NOT NULL,
           expires INTEGER NOT NULL
         );
         CREATE INDEX oidc_login_states_expiry_idx ON oidc_login_states(expires);
         CREATE TABLE oidc_identities(
           issuer TEXT NOT NULL,
           subject TEXT NOT NULL,
           user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           email_snapshot TEXT NOT NULL DEFAULT '',
           username_snapshot TEXT NOT NULL DEFAULT '',
           created INTEGER NOT NULL,
           last_login INTEGER NOT NULL DEFAULT 0,
           PRIMARY KEY(issuer,subject),
           UNIQUE(issuer,user_id)
         );
         CREATE INDEX oidc_identities_user_idx ON oidc_identities(user_id,issuer);",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(56,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_56_to_57(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE sync_tokens(
           id TEXT PRIMARY KEY CHECK(length(id) BETWEEN 20 AND 64),
           owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           secret_hash BLOB NOT NULL UNIQUE CHECK(length(secret_hash)=32),
           name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 64),
           scope TEXT NOT NULL DEFAULT 'home' CHECK(scope='home'),
           session_epoch INTEGER NOT NULL CHECK(session_epoch>=0),
           created INTEGER NOT NULL,
           expires INTEGER NOT NULL CHECK(expires>created),
           last_used INTEGER NOT NULL DEFAULT 0 CHECK(last_used>=0),
           revoked INTEGER NOT NULL DEFAULT 0 CHECK(revoked IN (0,1))
         );
         CREATE INDEX sync_tokens_owner_active_idx ON sync_tokens(owner_id,revoked,expires);
         CREATE INDEX sync_tokens_expiry_idx ON sync_tokens(expires);",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(57,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_57_to_58(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE fulltext_documents(
           id INTEGER PRIMARY KEY,
           namespace TEXT NOT NULL,
           path TEXT NOT NULL,
           name TEXT NOT NULL,
           size INTEGER NOT NULL CHECK(size>=0),
           modified_ns INTEGER NOT NULL,
           ctime_ns INTEGER NOT NULL,
           device INTEGER NOT NULL,
           inode INTEGER NOT NULL,
           mime TEXT NOT NULL DEFAULT '',
           status TEXT NOT NULL CHECK(status IN ('queued','ready','too_large','failed')),
           body TEXT NOT NULL DEFAULT '',
           truncated INTEGER NOT NULL DEFAULT 0 CHECK(truncated IN (0,1)),
           error_code TEXT,
           updated INTEGER NOT NULL,
           UNIQUE(namespace,path),
           FOREIGN KEY(namespace,path) REFERENCES file_catalog(namespace,path) ON DELETE CASCADE
         );
         CREATE INDEX fulltext_documents_state_idx ON fulltext_documents(namespace,status,updated,path);
         CREATE VIRTUAL TABLE fulltext_fts USING fts5(
           name,path,body,
           content='fulltext_documents',content_rowid='id',
           tokenize='unicode61 remove_diacritics 2'
         );
         CREATE TRIGGER fulltext_documents_ai AFTER INSERT ON fulltext_documents
           WHEN new.status='ready' BEGIN
             INSERT INTO fulltext_fts(rowid,name,path,body) VALUES(new.id,new.name,new.path,new.body);
           END;
         CREATE TRIGGER fulltext_documents_ad AFTER DELETE ON fulltext_documents
           WHEN old.status='ready' BEGIN
             INSERT INTO fulltext_fts(fulltext_fts,rowid,name,path,body) VALUES('delete',old.id,old.name,old.path,old.body);
           END;
         CREATE TRIGGER fulltext_documents_au_delete AFTER UPDATE ON fulltext_documents
           WHEN old.status='ready' BEGIN
             INSERT INTO fulltext_fts(fulltext_fts,rowid,name,path,body) VALUES('delete',old.id,old.name,old.path,old.body);
           END;
         CREATE TRIGGER fulltext_documents_au_insert AFTER UPDATE ON fulltext_documents
           WHEN new.status='ready' BEGIN
             INSERT INTO fulltext_fts(rowid,name,path,body) VALUES(new.id,new.name,new.path,new.body);
           END;
         CREATE TRIGGER catalog_user_namespace_cleanup BEFORE DELETE ON users BEGIN
           DELETE FROM file_catalog WHERE namespace='home:'||old.id;
           DELETE FROM catalog_directories WHERE namespace='home:'||old.id;
           DELETE FROM catalog_state WHERE namespace='home:'||old.id;
           DELETE FROM content_identities WHERE namespace='home:'||old.id;
           DELETE FROM core_events WHERE namespace='home:'||old.id;
         END;
         CREATE TRIGGER catalog_team_namespace_cleanup BEFORE DELETE ON team_folders BEGIN
           DELETE FROM file_catalog WHERE namespace='team:'||old.id;
           DELETE FROM catalog_directories WHERE namespace='team:'||old.id;
           DELETE FROM catalog_state WHERE namespace='team:'||old.id;
           DELETE FROM content_identities WHERE namespace='team:'||old.id;
           DELETE FROM core_events WHERE namespace='team:'||old.id;
           END;"
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(58,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_58_to_59(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE ldap_identities(
           directory_id TEXT NOT NULL CHECK(length(directory_id) BETWEEN 1 AND 64),
           subject TEXT NOT NULL CHECK(length(subject) BETWEEN 1 AND 2048),
           user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           dn_snapshot TEXT NOT NULL DEFAULT '' CHECK(length(dn_snapshot)<=2048),
           username_snapshot TEXT NOT NULL DEFAULT '' CHECK(length(username_snapshot)<=128),
           email_snapshot TEXT NOT NULL DEFAULT '' CHECK(length(email_snapshot)<=254),
           display_name_snapshot TEXT NOT NULL DEFAULT '' CHECK(length(display_name_snapshot)<=256),
           created INTEGER NOT NULL,
           last_verified INTEGER NOT NULL DEFAULT 0,
           PRIMARY KEY(directory_id,subject),
           UNIQUE(directory_id,user_id)
         );
         CREATE INDEX ldap_identities_user_idx ON ldap_identities(user_id,directory_id);",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(59,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_59_to_60(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE sync_device_enrollments(
           id TEXT PRIMARY KEY CHECK(length(id) BETWEEN 20 AND 64),
           secret_challenge BLOB NOT NULL CHECK(length(secret_challenge)=32),
           user_code_hash BLOB NOT NULL UNIQUE CHECK(length(user_code_hash)=32),
           device_name TEXT NOT NULL CHECK(length(device_name) BETWEEN 1 AND 64),
           ttl_days INTEGER NOT NULL CHECK(ttl_days BETWEEN 1 AND 365),
           state TEXT NOT NULL CHECK(state IN ('pending','approved','denied','delivered','acknowledged')),
           owner_id TEXT REFERENCES users(id) ON DELETE CASCADE,
           session_epoch INTEGER,
           created INTEGER NOT NULL,
           expires INTEGER NOT NULL CHECK(expires>created),
           approved INTEGER NOT NULL DEFAULT 0,
           delivered INTEGER NOT NULL DEFAULT 0,
           last_poll INTEGER NOT NULL DEFAULT 0,
           token_ciphertext BLOB,
           token_nonce BLOB CHECK(token_nonce IS NULL OR length(token_nonce)=12),
           issued_token_id TEXT REFERENCES sync_tokens(id) ON DELETE CASCADE,
           CHECK(state IN ('pending','denied') OR (owner_id IS NOT NULL AND session_epoch IS NOT NULL)),
           CHECK(state!='delivered' OR (length(token_ciphertext)>=17 AND length(token_nonce)=12 AND issued_token_id IS NOT NULL)),
           CHECK(state!='acknowledged' OR (token_ciphertext IS NULL AND token_nonce IS NULL AND issued_token_id IS NOT NULL))
         );
         CREATE INDEX sync_device_enrollments_expiry_idx ON sync_device_enrollments(expires,state);
         CREATE INDEX sync_device_enrollments_owner_idx ON sync_device_enrollments(owner_id,state,expires);"
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(60,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_60_to_61(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE pim_collections(
           id TEXT PRIMARY KEY CHECK(length(id) BETWEEN 20 AND 64),
           owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           kind TEXT NOT NULL CHECK(kind IN ('calendar','addressbook')),
           slug TEXT NOT NULL CHECK(length(slug) BETWEEN 1 AND 64),
           display_name TEXT NOT NULL CHECK(length(display_name) BETWEEN 1 AND 128),
           description TEXT NOT NULL DEFAULT '' CHECK(length(description)<=1024),
           color TEXT NOT NULL DEFAULT '' CHECK(length(color)<=16),
           sync_revision INTEGER NOT NULL DEFAULT 0 CHECK(sync_revision>=0),
           created INTEGER NOT NULL,
           updated INTEGER NOT NULL,
           UNIQUE(owner_id,kind,slug)
         );
         CREATE INDEX pim_collections_owner_idx ON pim_collections(owner_id,kind,display_name,id);
         CREATE TABLE pim_objects(
           id TEXT PRIMARY KEY CHECK(length(id) BETWEEN 20 AND 64),
           collection_id TEXT NOT NULL REFERENCES pim_collections(id) ON DELETE CASCADE,
           href TEXT NOT NULL CHECK(length(href) BETWEEN 1 AND 255),
           uid TEXT NOT NULL CHECK(length(uid) BETWEEN 1 AND 512),
           component_type TEXT NOT NULL CHECK(component_type IN ('VEVENT','VTODO','VJOURNAL','VCARD')),
           content_type TEXT NOT NULL CHECK(content_type IN ('text/calendar','text/vcard')),
           payload TEXT NOT NULL CHECK(length(payload)<=5242880),
           etag TEXT NOT NULL CHECK(length(etag)=66),
           start_ts INTEGER,
           end_ts INTEGER,
           revision INTEGER NOT NULL CHECK(revision>=1),
           deleted INTEGER NOT NULL DEFAULT 0 CHECK(deleted IN (0,1)),
           created INTEGER NOT NULL,
           updated INTEGER NOT NULL
         );
         CREATE UNIQUE INDEX pim_objects_active_href_idx ON pim_objects(collection_id,href) WHERE deleted=0;
         CREATE UNIQUE INDEX pim_objects_active_uid_idx ON pim_objects(collection_id,uid) WHERE deleted=0;
         CREATE INDEX pim_objects_range_idx ON pim_objects(collection_id,deleted,start_ts,end_ts,href);
         CREATE INDEX pim_objects_updated_idx ON pim_objects(collection_id,deleted,updated DESC,id);
         CREATE TABLE pim_changes(
           collection_id TEXT NOT NULL REFERENCES pim_collections(id) ON DELETE CASCADE,
           revision INTEGER NOT NULL CHECK(revision>=1),
           href TEXT NOT NULL CHECK(length(href) BETWEEN 1 AND 255),
           deleted INTEGER NOT NULL CHECK(deleted IN (0,1)),
           etag TEXT NOT NULL DEFAULT '' CHECK(length(etag) IN (0,66)),
           changed INTEGER NOT NULL,
           PRIMARY KEY(collection_id,revision)
         );
         CREATE INDEX pim_changes_href_idx ON pim_changes(collection_id,href,revision DESC);
         INSERT INTO pim_collections(id,owner_id,kind,slug,display_name,color,created,updated)
           SELECT lower(hex(randomblob(16))),id,'calendar','personal','Personal','#4F7DFFFF',strftime('%s','now'),strftime('%s','now') FROM users WHERE guest=0;
         INSERT INTO pim_collections(id,owner_id,kind,slug,display_name,created,updated)
           SELECT lower(hex(randomblob(16))),id,'addressbook','contacts','Contacts',strftime('%s','now'),strftime('%s','now') FROM users WHERE guest=0;
         INSERT OR IGNORE INTO feature_flags(name,enabled) VALUES('pim',0);"
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(61,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_62_to_63(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE app_catalog(
           id TEXT PRIMARY KEY CHECK(length(id) BETWEEN 2 AND 64),
           source TEXT NOT NULL DEFAULT 'builtin' CHECK(source IN ('builtin','registry')),
           name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 128),
           summary TEXT NOT NULL DEFAULT '' CHECK(length(summary)<=512),
           version TEXT NOT NULL CHECK(length(version) BETWEEN 1 AND 32),
           kind TEXT NOT NULL CHECK(kind IN ('editor','scanner','viewer','integration')),
           capabilities TEXT NOT NULL DEFAULT '[]' CHECK(length(capabilities)<=4096),
           manifest TEXT NOT NULL CHECK(length(manifest)<=65536),
           digest TEXT NOT NULL DEFAULT '' CHECK(length(digest)<=128),
           published INTEGER NOT NULL DEFAULT 0,
           updated INTEGER NOT NULL
         );
         CREATE TABLE app_installs(
           app_id TEXT PRIMARY KEY REFERENCES app_catalog(id) ON DELETE CASCADE,
           state TEXT NOT NULL DEFAULT 'installed' CHECK(state IN ('installed','disabled','failed')),
           version TEXT NOT NULL CHECK(length(version) BETWEEN 1 AND 32),
           settings TEXT NOT NULL DEFAULT '{}' CHECK(length(settings)<=16384),
           granted TEXT NOT NULL DEFAULT '[]' CHECK(length(granted)<=4096),
           endpoint TEXT NOT NULL DEFAULT '' CHECK(length(endpoint)<=512),
           health TEXT NOT NULL DEFAULT 'unknown' CHECK(health IN ('unknown','ok','degraded','down')),
           health_checked INTEGER NOT NULL DEFAULT 0,
           last_error TEXT NOT NULL DEFAULT '' CHECK(length(last_error)<=512),
           installed_by TEXT REFERENCES users(id) ON DELETE SET NULL,
           installed INTEGER NOT NULL,
           updated INTEGER NOT NULL
         );
         CREATE INDEX app_installs_state ON app_installs(state,app_id);
         CREATE TABLE antivirus_scans(
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           namespace TEXT NOT NULL CHECK(length(namespace) BETWEEN 1 AND 128),
           path TEXT NOT NULL CHECK(length(path) BETWEEN 1 AND 1024),
           size INTEGER NOT NULL DEFAULT 0 CHECK(size>=0),
           device INTEGER NOT NULL DEFAULT 0,
           inode INTEGER NOT NULL DEFAULT 0,
           modified_ns INTEGER NOT NULL DEFAULT 0,
           digest TEXT NOT NULL DEFAULT '' CHECK(length(digest)<=128),
           verdict TEXT NOT NULL CHECK(verdict IN ('clean','infected','skipped','error')),
           signature TEXT NOT NULL DEFAULT '' CHECK(length(signature)<=256),
           engine TEXT NOT NULL DEFAULT '' CHECK(length(engine)<=128),
           quarantined INTEGER NOT NULL DEFAULT 0 CHECK(quarantined IN (0,1)),
           quarantine_path TEXT NOT NULL DEFAULT '' CHECK(length(quarantine_path)<=1024),
           detail TEXT NOT NULL DEFAULT '' CHECK(length(detail)<=1024),
           scanned INTEGER NOT NULL
         );
         CREATE UNIQUE INDEX antivirus_scans_target ON antivirus_scans(namespace,path);
         CREATE INDEX antivirus_scans_verdict ON antivirus_scans(verdict,scanned DESC);
         CREATE TABLE antivirus_queue(
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           namespace TEXT NOT NULL CHECK(length(namespace) BETWEEN 1 AND 128),
           path TEXT NOT NULL CHECK(length(path) BETWEEN 1 AND 1024),
           reason TEXT NOT NULL DEFAULT 'upload' CHECK(reason IN ('upload','rescan','manual','signature-update')),
           attempts INTEGER NOT NULL DEFAULT 0 CHECK(attempts>=0),
           enqueued INTEGER NOT NULL
         );
         CREATE UNIQUE INDEX antivirus_queue_target ON antivirus_queue(namespace,path);",
    )?;
    // Built-in catalog entries. These describe integrations shNAS already knows
    // how to talk to; installing one wires the existing client code to a running
    // sidecar instead of loading third-party code into this process.
    for (id, name, summary, version, kind, caps) in [
        (
            "clamav",
            "ClamAV Antivirus",
            "Upload and scheduled malware scanning with quarantine.",
            "1.0.0",
            "scanner",
            r#"["scan.files","quarantine.write"]"#,
        ),
        (
            "onlyoffice",
            "ONLYOFFICE Document Server",
            "Collaborative editing for Word, Excel and PowerPoint formats.",
            "1.0.0",
            "editor",
            r#"["documents.edit","documents.convert"]"#,
        ),
        (
            "rhwp",
            "rHWP Viewer",
            "Preview and convert Hangul HWP and HWPX documents.",
            "1.0.0",
            "viewer",
            r#"["documents.preview","documents.convert"]"#,
        ),
    ] {
        tx.execute("INSERT INTO app_catalog(id,source,name,summary,version,kind,capabilities,manifest,digest,published,updated) VALUES(?,'builtin',?,?,?,?,?,'{}','',?,?)",
            params![id,name,summary,version,kind,caps,now,now])?;
    }
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(63,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

// A locked-out user previously had no path back except an administrator editing the
// database directly or handing over a password out of band, which is how shared
// plaintext passwords get created. This models recovery as an explicit request an
// administrator approves, mirroring the signup-request flow that already exists.
//
// The reset token is stored as a verifier, never in the clear: a leaked database
// must not hand out account recovery. The token is shown once at approval time and
// is consumed on use, so an approval cannot be replayed.
fn migrate_63_to_64(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE password_reset_requests(
           id TEXT PRIMARY KEY,
           user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           username TEXT NOT NULL COLLATE NOCASE,
           reason TEXT NOT NULL DEFAULT '' CHECK(length(reason)<=512),
           state TEXT NOT NULL CHECK(state IN ('pending','approved','rejected','consumed','expired')),
           token_verifier TEXT NOT NULL DEFAULT '',
           token_expires INTEGER NOT NULL DEFAULT 0,
           requested INTEGER NOT NULL,
           requested_ip TEXT NOT NULL DEFAULT '' CHECK(length(requested_ip)<=64),
           decided INTEGER,
           decided_by TEXT REFERENCES users(id),
           consumed INTEGER
         );
         CREATE UNIQUE INDEX password_reset_requests_pending_idx
           ON password_reset_requests(user_id) WHERE state IN ('pending','approved');
         CREATE INDEX password_reset_requests_state_idx
           ON password_reset_requests(state,requested);
         CREATE INDEX password_reset_requests_user_idx
           ON password_reset_requests(user_id,requested DESC);",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(64,?)", params![now])?;
    tx.commit()?;
    Ok(())
}
fn migrate_64_to_65(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE storage_pools(
           id TEXT PRIMARY KEY,
           name TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK(length(name)BETWEEN 1 AND 32),
           level TEXT NOT NULL CHECK(level IN ('raid0','raid1','raid5','raid6','raid10','linear')),
           device TEXT NOT NULL DEFAULT '' CHECK(length(device)<=64),
           filesystem TEXT NOT NULL DEFAULT 'ext4' CHECK(filesystem IN ('ext4','xfs','btrfs')),
           mount_point TEXT NOT NULL DEFAULT '' CHECK(length(mount_point)<=256),
           state TEXT NOT NULL CHECK(state IN ('planned','creating','active','degraded','failed','removed')),
           usable_bytes INTEGER NOT NULL DEFAULT 0 CHECK(usable_bytes>=0),
           raw_bytes INTEGER NOT NULL DEFAULT 0 CHECK(raw_bytes>=0),
           created INTEGER NOT NULL,
           created_by TEXT REFERENCES users(id) ON DELETE SET NULL
         );
         CREATE INDEX storage_pools_state_idx ON storage_pools(state,created DESC);
         CREATE TABLE storage_pool_members(
           pool_id TEXT NOT NULL REFERENCES storage_pools(id) ON DELETE CASCADE,
           device TEXT NOT NULL CHECK(length(device)BETWEEN 1 AND 64),
           role TEXT NOT NULL CHECK(role IN ('active','spare','failed')),
           size_bytes INTEGER NOT NULL DEFAULT 0 CHECK(size_bytes>=0),
           added INTEGER NOT NULL,
           PRIMARY KEY(pool_id,device)
         );
         CREATE INDEX storage_pool_members_device_idx ON storage_pool_members(device);
         CREATE TABLE storage_pool_intents(
           id TEXT PRIMARY KEY,
           pool_id TEXT REFERENCES storage_pools(id) ON DELETE CASCADE,
           operation TEXT NOT NULL CHECK(operation IN ('create','add-spare','fail-device','remove-device','scrub','delete')),
           payload TEXT NOT NULL DEFAULT '{}' CHECK(length(payload)<=8192),
           state TEXT NOT NULL CHECK(state IN ('pending','running','succeeded','failed','rejected')),
           requested INTEGER NOT NULL,
           requested_by TEXT REFERENCES users(id) ON DELETE SET NULL,
           started INTEGER,
           finished INTEGER,
           detail TEXT NOT NULL DEFAULT '' CHECK(length(detail)<=4096)
         );
         CREATE INDEX storage_pool_intents_state_idx ON storage_pool_intents(state,requested);
         CREATE INDEX storage_pool_intents_pool_idx ON storage_pool_intents(pool_id,requested DESC);"
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(65,?)", params![now])?;
    tx.commit()?;
    Ok(())
}
fn migrate_68_to_69(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    // Email is the channel a commercial NAS uses to report a failed disk. Until
    // now the only delivery routes were an outbound webhook and web push, both of
    // which need something already running to receive them.
    //
    // The relay credentials are not stored here: smtp_username_env and
    // smtp_password_env hold the *names* of environment variables, the same
    // convention destination_env already uses for the webhook URL. A database
    // copy therefore never carries a usable mail credential.
    tx.execute_batch(
        "CREATE TABLE notification_config_new(
           user_id TEXT PRIMARY KEY REFERENCES users(id),
           enabled INTEGER NOT NULL DEFAULT 0 CHECK(enabled IN (0,1)),
           destination TEXT NOT NULL DEFAULT '',
           updated INTEGER NOT NULL,
           channel TEXT NOT NULL DEFAULT 'webhook' CHECK(channel IN ('webhook','web_push','email')),
           public_key TEXT NOT NULL DEFAULT '',
           destination_env TEXT NOT NULL DEFAULT '',
           email_to TEXT NOT NULL DEFAULT '' CHECK(length(email_to)<=254),
           smtp_host TEXT NOT NULL DEFAULT '' CHECK(length(smtp_host)<=253),
           smtp_port INTEGER NOT NULL DEFAULT 587 CHECK(smtp_port>=0 AND smtp_port<=65535),
           smtp_security TEXT NOT NULL DEFAULT 'starttls' CHECK(smtp_security IN ('starttls','implicit_tls')),
           smtp_from TEXT NOT NULL DEFAULT '' CHECK(length(smtp_from)<=254),
           smtp_username_env TEXT NOT NULL DEFAULT '' CHECK(length(smtp_username_env)<=128),
           smtp_password_env TEXT NOT NULL DEFAULT '' CHECK(length(smtp_password_env)<=128)
         );
         INSERT INTO notification_config_new(user_id,enabled,destination,updated,channel,public_key,destination_env)
           SELECT user_id,enabled,destination,updated,channel,public_key,destination_env FROM notification_config;
         DROP TABLE notification_config;
         ALTER TABLE notification_config_new RENAME TO notification_config;",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(69,?)", params![now])?;
    tx.commit()?;
    Ok(())
}
fn migrate_69_to_70(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    // Web push subscriptions cannot live in notification_config: that table is
    // one row per user, and a person browsing from a phone and a laptop has one
    // subscription per browser. Each row is also independently revocable,
    // because a push service reports 410 Gone per endpoint.
    //
    // endpoint is UNIQUE so a browser re-subscribing replaces its own row
    // instead of accumulating duplicates that would each get a copy of every
    // alert. ON DELETE CASCADE means retiring a user takes their subscriptions
    // with them; a stale row would keep receiving disk alerts after the account
    // is gone.
    tx.execute_batch(
        "CREATE TABLE push_subscriptions(
           id TEXT PRIMARY KEY,
           user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           endpoint TEXT NOT NULL UNIQUE CHECK(length(endpoint)<=2048 AND endpoint LIKE 'https://%'),
           p256dh TEXT NOT NULL CHECK(length(p256dh)<=200),
           auth TEXT NOT NULL CHECK(length(auth)<=48),
           user_agent TEXT NOT NULL DEFAULT '' CHECK(length(user_agent)<=200),
           created INTEGER NOT NULL,
           last_used INTEGER NOT NULL DEFAULT 0,
           failures INTEGER NOT NULL DEFAULT 0 CHECK(failures>=0)
         );
         CREATE INDEX push_subscriptions_user ON push_subscriptions(user_id);",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(70,?)", params![now])?;
    tx.commit()?;
    Ok(())
}
fn migrate_70_to_71(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE google_oauth_flows(
           state_hash TEXT PRIMARY KEY CHECK(length(state_hash)=64),
           owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           verifier_cipher BLOB NOT NULL CHECK(length(verifier_cipher)>16),
           verifier_nonce BLOB NOT NULL CHECK(length(verifier_nonce)=12),
           created INTEGER NOT NULL,
           expires INTEGER NOT NULL
         );
         CREATE UNIQUE INDEX google_oauth_flows_owner ON google_oauth_flows(owner_id);
         CREATE INDEX google_oauth_flows_expiry ON google_oauth_flows(expires);
         CREATE TABLE google_calendar_accounts(
           owner_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
           primary_calendar_id TEXT NOT NULL DEFAULT '' CHECK(length(primary_calendar_id)<=1024),
           account_label TEXT NOT NULL DEFAULT '' CHECK(length(account_label)<=200),
           refresh_cipher BLOB NOT NULL,
           refresh_nonce BLOB NOT NULL CHECK(length(refresh_nonce)=12),
           access_cipher BLOB NOT NULL DEFAULT X'',
           access_nonce BLOB NOT NULL DEFAULT X'',
           access_expires INTEGER NOT NULL DEFAULT 0,
           scopes TEXT NOT NULL DEFAULT '' CHECK(length(scopes)<=2048),
           state TEXT NOT NULL DEFAULT 'connected' CHECK(state IN ('connected','error')),
           last_sync INTEGER NOT NULL DEFAULT 0,
           last_calendar_list INTEGER NOT NULL DEFAULT 0,
           last_error TEXT NOT NULL DEFAULT '' CHECK(length(last_error)<=512),
           created INTEGER NOT NULL,
           updated INTEGER NOT NULL
         );
         CREATE TABLE google_calendar_links(
           id TEXT PRIMARY KEY CHECK(length(id) BETWEEN 20 AND 64),
           owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           local_collection_id TEXT NOT NULL UNIQUE REFERENCES pim_collections(id) ON DELETE CASCADE,
           remote_calendar_id TEXT NOT NULL CHECK(length(remote_calendar_id) BETWEEN 1 AND 1024),
           access_role TEXT NOT NULL CHECK(access_role IN ('reader','writer','owner')),
           color TEXT NOT NULL DEFAULT '#4285F4FF' CHECK(length(color)<=16),
           selected INTEGER NOT NULL DEFAULT 1 CHECK(selected IN (0,1)),
           sync_token TEXT NOT NULL DEFAULT '' CHECK(length(sync_token)<=4096),
           last_sync INTEGER NOT NULL DEFAULT 0,
           last_error TEXT NOT NULL DEFAULT '' CHECK(length(last_error)<=512),
           created INTEGER NOT NULL,
           updated INTEGER NOT NULL,
           UNIQUE(owner_id,remote_calendar_id)
         );
         CREATE INDEX google_calendar_links_owner ON google_calendar_links(owner_id,remote_calendar_id);
         CREATE TABLE google_calendar_event_map(
           link_id TEXT NOT NULL REFERENCES google_calendar_links(id) ON DELETE CASCADE,
           local_object_id TEXT NOT NULL UNIQUE REFERENCES pim_objects(id) ON DELETE CASCADE,
           remote_event_id TEXT NOT NULL CHECK(length(remote_event_id) BETWEEN 1 AND 1024),
           remote_etag TEXT NOT NULL DEFAULT '' CHECK(length(remote_etag)<=512),
           remote_updated TEXT NOT NULL DEFAULT '' CHECK(length(remote_updated)<=128),
           local_revision INTEGER NOT NULL DEFAULT 0,
           PRIMARY KEY(link_id,remote_event_id)
         );
         CREATE TABLE google_calendar_outbox(
           local_object_id TEXT PRIMARY KEY REFERENCES pim_objects(id) ON DELETE CASCADE,
           link_id TEXT NOT NULL REFERENCES google_calendar_links(id) ON DELETE CASCADE,
           operation TEXT NOT NULL CHECK(operation IN ('upsert','delete')),
           revision INTEGER NOT NULL,
           attempts INTEGER NOT NULL DEFAULT 0 CHECK(attempts>=0),
           retry_at INTEGER NOT NULL DEFAULT 0,
           last_error TEXT NOT NULL DEFAULT '' CHECK(length(last_error)<=512),
           queued INTEGER NOT NULL,
           updated INTEGER NOT NULL
         );
         CREATE INDEX google_calendar_outbox_due ON google_calendar_outbox(retry_at,queued);",
    )?;
    tx.execute(
        "INSERT INTO app_catalog(id,source,name,summary,version,kind,capabilities,manifest,digest,published,updated)
         VALUES('google-calendar','builtin','Google Calendar','Sync Google calendars and events with the shNAS calendar.','1.0.0','integration','[\"calendar.google.sync\"]','{\"runtime\":\"core\",\"oauth\":true}','',?,?)
         ON CONFLICT(id) DO UPDATE SET name=excluded.name,summary=excluded.summary,version=excluded.version,kind=excluded.kind,capabilities=excluded.capabilities,manifest=excluded.manifest,published=excluded.published,updated=excluded.updated",
        params![now,now],
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(71,?)", params![now])?;
    tx.commit()?;
    Ok(())
}
fn migrate_67_to_68(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    // Second time this CHECK has blocked a new operation after the code shipped
    // (attach in 66, grow here). The list is now generated from POOL_OPERATIONS
    // so adding an operation without widening the constraint fails a test rather
    // than only failing in production.
    tx.execute_batch(&format!(
        "CREATE TABLE storage_pool_intents_new(
           id TEXT PRIMARY KEY,
           pool_id TEXT REFERENCES storage_pools(id) ON DELETE CASCADE,
           operation TEXT NOT NULL CHECK(operation IN ({})),
           payload TEXT NOT NULL DEFAULT '{{}}' CHECK(length(payload)<=8192),
           state TEXT NOT NULL CHECK(state IN ('pending','running','succeeded','failed','rejected')),
           requested INTEGER NOT NULL,
           requested_by TEXT REFERENCES users(id) ON DELETE SET NULL,
           started INTEGER,
           finished INTEGER,
           detail TEXT NOT NULL DEFAULT '' CHECK(length(detail)<=4096)
         );
         INSERT INTO storage_pool_intents_new(id,pool_id,operation,payload,state,requested,requested_by,started,finished,detail)
           SELECT id,pool_id,operation,payload,state,requested,requested_by,started,finished,detail FROM storage_pool_intents;
         DROP TABLE storage_pool_intents;
         ALTER TABLE storage_pool_intents_new RENAME TO storage_pool_intents;
         CREATE INDEX storage_pool_intents_state_idx ON storage_pool_intents(state,requested);
         CREATE INDEX storage_pool_intents_pool_idx ON storage_pool_intents(pool_id,requested DESC);",
        crate::storage_pools::operation_sql_list()
    ))?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(68,?)", params![now])?;
    tx.commit()?;
    Ok(())
}
fn migrate_66_to_67(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    // 66 added attach columns but left the intent operation CHECK listing only the
    // six pre-attach operations, so every attach request was rejected by the
    // constraint rather than by any deliberate guard. SQLite cannot alter a CHECK,
    // so the table is rebuilt with the wider list. Rows carry over unchanged; the
    // old values are all still legal.
    tx.execute_batch(
        "CREATE TABLE storage_pool_intents_new(
           id TEXT PRIMARY KEY,
           pool_id TEXT REFERENCES storage_pools(id) ON DELETE CASCADE,
           operation TEXT NOT NULL CHECK(operation IN ('create','add-spare','fail-device','remove-device','scrub','delete','attach','detach')),
           payload TEXT NOT NULL DEFAULT '{}' CHECK(length(payload)<=8192),
           state TEXT NOT NULL CHECK(state IN ('pending','running','succeeded','failed','rejected')),
           requested INTEGER NOT NULL,
           requested_by TEXT REFERENCES users(id) ON DELETE SET NULL,
           started INTEGER,
           finished INTEGER,
           detail TEXT NOT NULL DEFAULT '' CHECK(length(detail)<=4096)
         );
         INSERT INTO storage_pool_intents_new(id,pool_id,operation,payload,state,requested,requested_by,started,finished,detail)
           SELECT id,pool_id,operation,payload,state,requested,requested_by,started,finished,detail FROM storage_pool_intents;
         DROP TABLE storage_pool_intents;
         ALTER TABLE storage_pool_intents_new RENAME TO storage_pool_intents;
         CREATE INDEX storage_pool_intents_state_idx ON storage_pool_intents(state,requested);
         CREATE INDEX storage_pool_intents_pool_idx ON storage_pool_intents(pool_id,requested DESC);"
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(67,?)", params![now])?;
    tx.commit()?;
    Ok(())
}
fn migrate_65_to_66(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    // Promoting a pool to hold real data needs two things the pool tables did not
    // track: where inside the data root it is attached, and whether the running
    // containers can actually see it. The API containers bind-mount the data root
    // with rprivate propagation, so a mount created on the host after they started
    // is invisible to them until they are recreated. Recording that explicitly
    // keeps the UI from claiming a pool is serving data when it is not.
    tx.execute_batch(
        "ALTER TABLE storage_pools ADD COLUMN attach_path TEXT NOT NULL DEFAULT '';
         ALTER TABLE storage_pools ADD COLUMN attach_state TEXT NOT NULL DEFAULT 'detached'
           CHECK(attach_state IN ('detached','attaching','visible','awaiting-restart','failed'));
         ALTER TABLE storage_pools ADD COLUMN attach_checked INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE team_folders ADD COLUMN pool_id TEXT REFERENCES storage_pools(id) ON DELETE SET NULL;
         CREATE INDEX team_folders_pool_idx ON team_folders(pool_id);",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(66,?)", params![now])?;
    tx.commit()?;
    Ok(())
}
fn migrate_61_to_62(conn: &mut Connection) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE federation_peers(
           domain TEXT PRIMARY KEY CHECK(length(domain) BETWEEN 3 AND 255),
           display_name TEXT NOT NULL DEFAULT '' CHECK(length(display_name)<=255),
           api_version TEXT NOT NULL DEFAULT '' CHECK(length(api_version)<=32),
           end_point TEXT NOT NULL CHECK(length(end_point) BETWEEN 1 AND 512),
           webdav_root TEXT NOT NULL DEFAULT '' CHECK(length(webdav_root)<=255),
           inbound_enabled INTEGER NOT NULL DEFAULT 1 CHECK(inbound_enabled IN (0,1)),
           outbound_enabled INTEGER NOT NULL DEFAULT 1 CHECK(outbound_enabled IN (0,1)),
           created INTEGER NOT NULL,
           last_seen INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE federation_outgoing_shares(
           id TEXT PRIMARY KEY CHECK(length(id) BETWEEN 8 AND 64),
           owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           scope TEXT NOT NULL CHECK(scope IN ('home','shared')),
           path TEXT NOT NULL CHECK(length(path) BETWEEN 1 AND 4096),
           name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 255),
           resource_type TEXT NOT NULL CHECK(resource_type IN ('file','folder')),
           share_with TEXT NOT NULL CHECK(length(share_with) BETWEEN 3 AND 255),
           peer_domain TEXT NOT NULL REFERENCES federation_peers(domain) ON DELETE CASCADE,
           permissions TEXT NOT NULL CHECK(permissions IN ('read','write')),
           secret_verifier TEXT NOT NULL,
           state TEXT NOT NULL CHECK(state IN ('sent','accepted','declined','revoked')),
           created INTEGER NOT NULL,
           updated INTEGER NOT NULL
         );
         CREATE INDEX federation_outgoing_owner_idx ON federation_outgoing_shares(owner_id,state,created DESC);
         CREATE INDEX federation_outgoing_peer_idx ON federation_outgoing_shares(peer_domain,state);
         CREATE TABLE federation_incoming_shares(
           id TEXT PRIMARY KEY CHECK(length(id) BETWEEN 8 AND 64),
           recipient_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           provider_id TEXT NOT NULL CHECK(length(provider_id) BETWEEN 1 AND 64),
           peer_domain TEXT NOT NULL REFERENCES federation_peers(domain) ON DELETE CASCADE,
           owner_address TEXT NOT NULL CHECK(length(owner_address) BETWEEN 3 AND 255),
           sender_address TEXT NOT NULL CHECK(length(sender_address) BETWEEN 3 AND 255),
           name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 255),
           resource_type TEXT NOT NULL CHECK(resource_type IN ('file','folder')),
           remote_uri TEXT NOT NULL CHECK(length(remote_uri) BETWEEN 1 AND 512),
           permissions TEXT NOT NULL CHECK(permissions IN ('read','write')),
           secret_cipher BLOB NOT NULL,
           secret_nonce BLOB NOT NULL,
           state TEXT NOT NULL CHECK(state IN ('pending','accepted','declined')),
           created INTEGER NOT NULL,
           updated INTEGER NOT NULL,
           UNIQUE(peer_domain,provider_id)
         );
         CREATE INDEX federation_incoming_recipient_idx ON federation_incoming_shares(recipient_id,state,created DESC);
         CREATE TABLE federation_invites(
           id TEXT PRIMARY KEY CHECK(length(id) BETWEEN 8 AND 64),
           token_hash BLOB NOT NULL UNIQUE,
           creator_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           peer_domain TEXT NOT NULL REFERENCES federation_peers(domain) ON DELETE CASCADE,
           state TEXT NOT NULL CHECK(state IN ('open','accepted','revoked')),
           created INTEGER NOT NULL,
           expires INTEGER NOT NULL,
           accepted INTEGER NOT NULL DEFAULT 0,
           accepted_user TEXT,
           accepted_provider TEXT
         );
         CREATE INDEX federation_invites_creator_idx ON federation_invites(creator_id,state,created DESC);
         INSERT OR IGNORE INTO feature_flags(name,enabled) VALUES('federation',0);",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(62,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn migrate_71_to_72(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE security_budgets(
        bucket TEXT PRIMARY KEY CHECK(length(bucket)=64),
        hits INTEGER NOT NULL CHECK(hits>=0),
        reset_at INTEGER NOT NULL);
        CREATE INDEX security_budgets_expiry ON security_budgets(reset_at);",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(72,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

fn migrate_72_to_73(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch("ALTER TABLE catalog_directories ADD COLUMN item_count INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE catalog_directories ADD COLUMN folder_count INTEGER NOT NULL DEFAULT 0;
        UPDATE catalog_directories SET last_scan=0;
        CREATE INDEX catalog_terms_path_idx ON catalog_terms(namespace,path);
        CREATE INDEX file_catalog_seek_name ON file_catalog(namespace,parent,directory,name_fold,path) WHERE deleted=0;
        CREATE INDEX file_catalog_seek_size ON file_catalog(namespace,parent,directory,size,name_fold,path) WHERE deleted=0;
        CREATE INDEX file_catalog_seek_modified ON file_catalog(namespace,parent,directory,modified_ns,name_fold,path) WHERE deleted=0;
        CREATE INDEX file_catalog_seek_kind ON file_catalog(namespace,parent,directory,mime,name_fold,path) WHERE deleted=0;")?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(73,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

fn migrate_73_to_74(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(crate::security_stepup::MIGRATION_SQL)?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(74,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

fn migrate_76_to_77(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    crate::storage_backend::migrate_native_storage(&tx)?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(77,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}
fn migrate_77_to_78(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    crate::catalog::migrate_incremental(&tx)?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(78,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}
fn migrate_78_to_79(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema79_search.sql"))?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(79,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

fn migrate_79_to_80(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    crate::namespace_move::migrate_namespace_moves(&tx)?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(80,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}
fn migrate_80_to_81(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    crate::sync_feed::migrate(&tx)?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(81,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}
fn migrate_81_to_82(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema82_sync_scopes.sql"))?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(82,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

fn migrate_82_to_83(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema83_sync_bootstrap_completion.sql"))?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(83,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

/// Passwords for SFTP, in the form sshd knows. Off until an administrator turns it on.
fn migrate_98_to_99(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema99_sftp_keys.sql"))?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(99,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

fn migrate_97_to_98(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema98_sftp.sql"))?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(98,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

/// Where each photo was taken. The library reads all photos once more to find out.
fn migrate_96_to_97(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema97_places.sql"))?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(97,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

/// Locks of WebDAV that several programs share, that are for one folder only, and who holds them.
fn migrate_95_to_96(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema96_dav_locks.sql"))?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(96,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

/// Which file each open Office document belongs to.
fn migrate_94_to_95(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema95_office_sessions.sql"))?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(95,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

/// Folders shared over NFS and the addresses that may use them. Off until an administrator turns it on.
fn migrate_93_to_94(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema94_nfs.sql"))?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(94,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

/// The trash remembers everything that is known about a file, of everyone who uses its folder.
fn migrate_92_to_93(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema93_trash_owners.sql"))?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(93,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

/// What keeps the copies of a pool: Linux arrays (md), or Btrfs, which also repairs damaged blocks. The
/// level of a Btrfs pool is stored as raid1, because the list of levels in the table cannot be changed.
fn migrate_91_to_92(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(
        "ALTER TABLE storage_pools ADD COLUMN engine TEXT NOT NULL DEFAULT 'md' CHECK(engine IN ('md','btrfs'));",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(92,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

/// Whether the disks of a pool are encrypted. The key is never in the database.
fn migrate_90_to_91(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(
        "ALTER TABLE storage_pools ADD COLUMN encrypted INTEGER NOT NULL DEFAULT 0 CHECK(encrypted IN (0,1));",
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(91,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

/// Albums. A photo in the trash loses its row and gets it back with the same id, so `asset_id` does not
/// point at the row by a foreign key: the photo is in its albums again when it is restored. Leaving the
/// trash without a restore is what takes it out of them, whichever way the trash was emptied.
fn migrate_89_to_90(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch("CREATE TABLE albums(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,scope TEXT NOT NULL,name TEXT NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL);CREATE INDEX albums_scope_idx ON albums(scope,owner_id);CREATE TABLE album_photos(album_id TEXT NOT NULL REFERENCES albums(id) ON DELETE CASCADE,asset_id TEXT NOT NULL,added INTEGER NOT NULL,PRIMARY KEY(album_id,asset_id)) WITHOUT ROWID;CREATE INDEX album_photos_asset_idx ON album_photos(asset_id);CREATE INDEX trash_media_assets_id_idx ON trash_media_assets(id);CREATE TRIGGER album_photos_purged AFTER DELETE ON trash_media_assets WHEN NOT EXISTS(SELECT 1 FROM media_assets WHERE id=OLD.id) BEGIN DELETE FROM album_photos WHERE asset_id=OLD.id; END;")?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(90,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

/// The photo library knows which files it has read the date of, and finds photos by path and by date.
fn migrate_88_to_89(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch("ALTER TABLE media_assets ADD COLUMN dated INTEGER NOT NULL DEFAULT 0 CHECK(dated IN (0,1));CREATE INDEX media_assets_path_idx ON media_assets(scope,path);CREATE INDEX media_assets_taken_idx ON media_assets(scope,COALESCE(captured_at,created) DESC,id DESC);")?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(89,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

/// Passwords for the network drive (SMB): the hash it needs, encrypted. Off until an administrator turns it on.
fn migrate_87_to_88(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch("CREATE TABLE smb_passwords(owner_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,sealed BLOB NOT NULL,nonce BLOB NOT NULL CHECK(length(nonce)=12),created INTEGER NOT NULL);INSERT OR IGNORE INTO feature_flags(name,enabled) VALUES('network_drive',0);")?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(88,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

/// Snapshots that cannot be deleted before a date.
fn migrate_86_to_87(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch("ALTER TABLE snapshots ADD COLUMN locked_until INTEGER NOT NULL DEFAULT 0 CHECK(locked_until>=0);ALTER TABLE snapshot_schedules ADD COLUMN lock_days INTEGER NOT NULL DEFAULT 0 CHECK(lock_days BETWEEN 0 AND 365);")?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(87,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

/// Group storage quota: one shared ceiling across the members' personal storage.
fn migrate_85_to_86(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch("ALTER TABLE groups ADD COLUMN quota_bytes INTEGER NOT NULL DEFAULT 0 CHECK(quota_bytes>=0);")?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(86,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

fn migrate_84_to_85(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema85_ransomware.sql"))?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(85,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

fn migrate_83_to_84(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema84_audit_chain.sql"))?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(84,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

fn migrate_75_to_76(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    crate::jobs::migrate_scheduler(&tx)?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(76,strftime('%s','now'))", [])?;
    tx.commit()?;
    Ok(())
}

fn migrate_74_to_75(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema75_antivirus.sql"))?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(75,?)", params![crate::auth::now()])?;
    tx.commit()?;
    Ok(())
}

/// Refuses a database this version cannot open, before anything is built on it.
pub fn require_known_schema(conn: &Connection) -> Result<()> {
    let version: i64 = conn.query_row("SELECT COALESCE(MAX(version),0) FROM schema_migrations", [], |r| r.get(0))?;
    if !(BASE_SCHEMA_VERSION..=SCHEMA_VERSION).contains(&version) {
        bail!("unsupported-schema-version:{version}; expected:{SCHEMA_VERSION}")
    }
    Ok(())
}
fn apply_schema_migrations(conn: &mut Connection) -> Result<()> {
    let exists: i64 = conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'",
        [],
        |r| r.get(0),
    )?;
    if exists == 0 {
        return Ok(());
    }
    loop {
        let version: i64 =
            conn.query_row("SELECT COALESCE(MAX(version),0) FROM schema_migrations", [], |r| r.get(0))?;
        match version {
            SCHEMA_VERSION => return Ok(()),
            BASE_SCHEMA_VERSION => migrate_46_to_47(conn)?,
            47 => migrate_47_to_48(conn)?,
            48 => migrate_48_to_49(conn)?,
            49 => migrate_49_to_50(conn)?,
            50 => migrate_50_to_51(conn)?,
            51 => migrate_51_to_52(conn)?,
            52 => migrate_52_to_53(conn)?,
            53 => migrate_53_to_54(conn)?,
            54 => migrate_54_to_55(conn)?,
            55 => migrate_55_to_56(conn)?,
            56 => migrate_56_to_57(conn)?,
            57 => migrate_57_to_58(conn)?,
            58 => migrate_58_to_59(conn)?,
            59 => migrate_59_to_60(conn)?,
            60 => migrate_60_to_61(conn)?,
            61 => migrate_61_to_62(conn)?,
            62 => migrate_62_to_63(conn)?,
            63 => migrate_63_to_64(conn)?,
            64 => migrate_64_to_65(conn)?,
            65 => migrate_65_to_66(conn)?,
            66 => migrate_66_to_67(conn)?,
            67 => migrate_67_to_68(conn)?,
            68 => migrate_68_to_69(conn)?,
            69 => migrate_69_to_70(conn)?,
            70 => migrate_70_to_71(conn)?,
            71 => migrate_71_to_72(conn)?,
            72 => migrate_72_to_73(conn)?,
            73 => migrate_73_to_74(conn)?,
            74 => migrate_74_to_75(conn)?,
            75 => migrate_75_to_76(conn)?,
            76 => migrate_76_to_77(conn)?,
            77 => migrate_77_to_78(conn)?,
            78 => migrate_78_to_79(conn)?,
            79 => migrate_79_to_80(conn)?,
            80 => migrate_80_to_81(conn)?,
            81 => migrate_81_to_82(conn)?,
            82 => migrate_82_to_83(conn)?,
            83 => migrate_83_to_84(conn)?,
            84 => migrate_84_to_85(conn)?,
            85 => migrate_85_to_86(conn)?,
            86 => migrate_86_to_87(conn)?,
            87 => migrate_87_to_88(conn)?,
            88 => migrate_88_to_89(conn)?,
            89 => migrate_89_to_90(conn)?,
            90 => migrate_90_to_91(conn)?,
            91 => migrate_91_to_92(conn)?,
            92 => migrate_92_to_93(conn)?,
            93 => migrate_93_to_94(conn)?,
            94 => migrate_94_to_95(conn)?,
            95 => migrate_95_to_96(conn)?,
            96 => migrate_96_to_97(conn)?,
            97 => migrate_97_to_98(conn)?,
            98 => migrate_98_to_99(conn)?,
            value if value > SCHEMA_VERSION => bail!("unsupported-schema-version:{value}; expected:{SCHEMA_VERSION}"),
            value => bail!("unsupported-schema-version:{value}; migration-base:{BASE_SCHEMA_VERSION}"),
        }
    }
}

pub fn require_current_schema(conn: &Connection) -> Result<()> {
    let exists: i64 = conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'",
        [],
        |r| r.get(0),
    )?;
    if exists == 0 {
        bail!("fresh-schema-not-initialized");
    }
    let version: i64 = conn.query_row("SELECT COALESCE(MAX(version),0) FROM schema_migrations", [], |r| r.get(0))?;
    if version != SCHEMA_VERSION {
        bail!("unsupported-schema-version:{version}; expected:{SCHEMA_VERSION}");
    }
    Ok(())
}

// Install post-schema performance indexes idempotently for existing databases
// as well as fresh databases. This is intentionally not a schema-version
// migration: adding an index does not alter stored data or the schema contract.
fn ensure_backup_progress_catalog(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS backup_run_progress(
           run_id TEXT PRIMARY KEY REFERENCES backup_runs(id) ON DELETE CASCADE,
           phase TEXT NOT NULL CHECK(phase IN ('scanning','preparing','uploading','verifying','finalizing')),
           files_done INTEGER NOT NULL DEFAULT 0 CHECK(files_done>=0),
           files_total INTEGER CHECK(files_total IS NULL OR files_total>=0),
           bytes_done INTEGER NOT NULL DEFAULT 0 CHECK(bytes_done>=0),
           bytes_total INTEGER CHECK(bytes_total IS NULL OR bytes_total>=0),
           started INTEGER NOT NULL,
           updated INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS backup_run_progress_updated_idx ON backup_run_progress(updated,run_id);",
    )?;
    Ok(())
}

fn ensure_performance_indexes(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS encrypted_vault_items_listing_idx
           ON encrypted_vault_items(user_id,vault_id,state,updated DESC,id DESC);
         CREATE INDEX IF NOT EXISTS encrypted_vault_items_owner_updated_idx
           ON encrypted_vault_items(user_id,state,updated DESC,id DESC);
         CREATE UNIQUE INDEX IF NOT EXISTS sessions_active_device_idx
           ON sessions(user_id,device_id)
           WHERE revoked=0 AND device_id IS NOT NULL AND device_id<>'';
         CREATE UNIQUE INDEX IF NOT EXISTS devices_active_client_key_idx
           ON devices(user_id,client_key)
           WHERE revoked=0 AND client_key IS NOT NULL AND client_key<>'';
         CREATE INDEX IF NOT EXISTS devices_user_active_seen_idx
           ON devices(user_id,revoked,last_seen DESC);
         CREATE INDEX IF NOT EXISTS file_catalog_text_idx
           ON file_catalog(namespace,path) WHERE deleted=0 AND search_text_state='ready';
         -- The first repeats the primary key of its table. The second is covered by the
         -- partial file_catalog_seek_* indexes. Both were paid for on every indexed file.
         DROP INDEX IF EXISTS catalog_terms_lookup_idx;
         DROP INDEX IF EXISTS file_catalog_parent_idx;",
    )?;
    Ok(())
}

fn create_fresh_schema(conn: &mut Connection) -> Result<()> {
    let has_migrations: i64 = conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'",
        [],
        |r| r.get(0),
    )?;
    if has_migrations != 0 {
        return Ok(());
    }
    let objects: i64 = conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        [],
        |r| r.get(0),
    )?;
    if objects != 0 {
        bail!("legacy-schema-migration-required");
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema46.sql"))?;
    for version in 1..=BASE_SCHEMA_VERSION {
        tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(?,?)", params![version, now])?;
    }
    // A fresh NAS should upload, preview media, and keep a calendar out of
    // the box. Features that need an operator decision (backup targets, federation) start off.
    for name in FEATURE_NAMES {
        let enabled = i64::from(DEFAULT_ON.contains(&name));
        tx.execute("INSERT INTO feature_flags(name,enabled) VALUES(?,?)", params![name, enabled])?;
    }
    tx.commit()?;
    Ok(())
}

fn feature_value(name: &str) -> Result<Option<i64>> {
    let key = format!("NAS_FEATURE_{}", name.to_ascii_uppercase());
    let Ok(raw) = env::var(&key) else { return Ok(None) };
    let value = match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => 1,
        "0" | "false" | "no" | "off" => 0,
        _ => bail!("invalid-feature-flag:{name}"),
    };
    Ok(Some(value))
}

fn apply_feature_environment(conn: &mut Connection) -> Result<()> {
    let mut wanted = Vec::new();
    for name in FEATURE_NAMES {
        if let Some(enabled) = feature_value(name)? {
            wanted.push((name, enabled));
        }
    }
    if wanted.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction()?;
    for (name, enabled) in wanted {
        tx.execute(
            "INSERT INTO feature_flags(name,enabled) VALUES(?,?) ON CONFLICT(name) DO UPDATE SET enabled=excluded.enabled",
            params![name, enabled])?;
    }
    tx.commit()?;
    Ok(())
}

fn valid_username(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 || !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes[1..].iter().all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'.' | b'-'))
}

fn unexpected_fresh_root_entry(root: &Path) -> Result<Option<String>> {
    let reserved =
        [".shnas.db", ".shnas.db-wal", ".shnas.db-shm", ".shnas.db.migration.lock", "shared", "homes", ".provisioning"];
    // compose.yaml bind-mounts these, so Docker creates them before the first start.
    // Only an empty real directory counts: anything inside means the root was used before.
    let mount_points = [".shnas-rclone", ".media-artifacts", ".resource-limits", ".backup-batches"];
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if mount_points.contains(&name.as_str())
            && entry.file_type()?.is_dir()
            && fs::read_dir(entry.path()).is_ok_and(|mut inside| inside.next().is_none())
        {
            continue;
        }
        // compose.apps.yaml mounts a folder inside this one, which only ever holds the App Center's sockets.
        if name == ".app-center" && entry.file_type()?.is_dir() {
            continue;
        }
        if !reserved.contains(&name.as_str()) {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

fn bootstrap_if_empty(config: &Config, conn: &mut Connection) -> Result<()> {
    fs::create_dir_all(&config.root)?;
    fs::create_dir_all(config.root.join("shared"))?;
    fs::create_dir_all(config.root.join("homes"))?;
    let users: i64 = conn.query_row("SELECT count(*) FROM users", [], |r| r.get(0))?;
    if users == 0 {
        if unexpected_fresh_root_entry(&config.root)?.is_some() {
            bail!("migration-required");
        }
        let username = env::var("NAS_USER").unwrap_or_else(|_| "admin".into());
        if !valid_username(&username) {
            bail!("invalid-username");
        }
        let password =
            env::var("NAS_PASSWORD").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| security::random_token(32));
        let state = if username == "admin" || password == "admin" { "password_change_required" } else { "active" };
        let must_change = i64::from(state != "active");
        let uid = uuid::Uuid::new_v4().to_string();
        let verifier = security::password_hash(&password);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
        let provisioning = config.root.join(".provisioning");
        fs::create_dir_all(&provisioning)?;
        let stage = provisioning.join(&uid);
        let final_home = config.root.join("homes").join(&uid);
        if final_home.exists() {
            bail!("home-already-exists");
        }
        fs::create_dir(&stage)?;
        fs::set_permissions(&stage, fs::Permissions::from_mode(0o700))?;
        let tx = conn.transaction()?;
        if let Err(error) = tx.execute(
            "INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,?,?,?,?)",
            params![uid, username, "admin", verifier, i64::try_from(config.default_quota_admin).unwrap_or(i64::MAX), state, must_change, 0i64, now]) {
            let _ = fs::remove_dir_all(&stage);
            return Err(error.into());
        }
        // Links to a folder are for those who may change it. An older installation keeps what it had.
        tx.execute("INSERT OR IGNORE INTO settings(name,value) VALUES('links:who','writers')", [])?;
        // Nobody has files here yet, so the clean-up may run from the beginning.
        tx.execute("INSERT OR IGNORE INTO settings(name,value) VALUES('retention:auto','1')", [])?;
        if let Err(error) = fs::rename(&stage, &final_home) {
            let _ = fs::remove_dir_all(&stage);
            return Err(error.into());
        }
        if let Err(error) = tx.commit() {
            let _ = fs::remove_dir_all(&final_home);
            return Err(error.into());
        }
    }
    let mut statement = conn.prepare("SELECT id FROM users")?;
    let ids = statement.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    for id in ids {
        fs::create_dir_all(config.root.join("homes").join(id))?;
    }
    Ok(())
}

fn prepare(config: &Config, bootstrap: bool) -> Result<()> {
    let _lock = migration_lock(&config.db)?;
    let mut conn = open(&config.db)?;
    create_fresh_schema(&mut conn)?;
    apply_schema_migrations(&mut conn)?;
    require_current_schema(&conn)?;
    ensure_backup_progress_catalog(&conn)?;
    ensure_performance_indexes(&conn)?;
    if bootstrap {
        bootstrap_if_empty(config, &mut conn)?;
    }
    apply_feature_environment(&mut conn)?;
    private_sqlite_files(&config.db)?;
    Ok(())
}

pub fn ensure_current_schema(config: &Config) -> Result<()> {
    prepare(config, false)
}
pub fn initialize(config: &Config) -> Result<()> {
    prepare(config, true)
}

#[cfg(test)]
#[path = "db_temp_lifetime_tests.rs"]
mod temp_lifetime_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_waits_for_another_one_instead_of_failing() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("busy.db");
        open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE counters(id INTEGER PRIMARY KEY, n INTEGER); INSERT INTO counters VALUES(1,0)")
            .unwrap();
        // Reading first and writing afterwards is what most changes do.
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..50 {
                        let mut conn = open(&path).unwrap();
                        let tx = conn.transaction().unwrap();
                        let n: i64 = tx.query_row("SELECT n FROM counters WHERE id=1", [], |row| row.get(0)).unwrap();
                        tx.execute("UPDATE counters SET n=? WHERE id=1", [n + 1]).unwrap();
                        tx.commit().unwrap();
                    }
                });
            }
        });
        let mut conn = open_readonly(&path).unwrap();
        let tx = conn.transaction().unwrap();
        assert_eq!(tx.query_row("SELECT n FROM counters WHERE id=1", [], |row| row.get::<_, i64>(0)).unwrap(), 200);
    }

    fn schema46_connection() -> Connection {
        let conn = Connection::open_in_memory().expect("sqlite");
        conn.pragma_update(None, "foreign_keys", "ON").expect("foreign keys");
        conn.execute_batch(include_str!("schema46.sql")).expect("schema46");
        for version in 1..=46i64 {
            conn.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(?,1)", params![version])
                .expect("migration row");
        }
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('user-1','phase3','admin','x',0,'active',1)",[]).expect("user");
        conn
    }

    fn column_names(conn: &Connection, table: &str) -> Vec<String> {
        let mut statement = conn.prepare(&format!("PRAGMA table_info({table})")).expect("pragma");
        statement
            .query_map([], |row| row.get::<_, String>(1))
            .expect("columns")
            .collect::<rusqlite::Result<Vec<_>>>()
            .expect("column list")
    }

    #[test]
    fn fresh_root_accepts_empty_mount_points_but_not_existing_data() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for name in [".shnas-rclone", ".media-artifacts", ".app-center/gateway", "shared"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        assert_eq!(super::unexpected_fresh_root_entry(root).unwrap(), None);
        std::fs::write(root.join(".media-artifacts/used"), "x").unwrap();
        assert_eq!(super::unexpected_fresh_root_entry(root).unwrap().as_deref(), Some(".media-artifacts"));
        std::fs::remove_file(root.join(".media-artifacts/used")).unwrap();
        std::fs::write(root.join("photo.jpg"), "x").unwrap();
        assert_eq!(super::unexpected_fresh_root_entry(root).unwrap().as_deref(), Some("photo.jpg"));
    }

    #[test]
    fn root_leaves_the_database_to_the_owner_of_the_data_folder() {
        use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let config = crate::config::Config::test(tmp.path());
        let parent = config.db.parent().unwrap();
        let raw = std::ffi::CString::new(parent.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::chown(raw.as_ptr(), 1000, 1000) }, 0);
        super::ensure_current_schema(&config).unwrap();
        for path in [config.db.clone(), super::sidecar(&config.db, ".migration.lock")] {
            assert_eq!(std::fs::metadata(&path).unwrap().uid(), 1000, "{}", path.display());
        }
    }

    #[test]
    fn schema46_to_47_migrates_backup_catalog_and_is_idempotent() {
        let mut conn = schema46_connection();
        conn.execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,next_run,created,created_by) VALUES('sched-1','home','/backup',3600,7,1,100,1,'user-1')",[]).expect("schedule");
        conn.execute("INSERT INTO backup_runs(id,schedule_id,scope,target,state,detail,started,finished) VALUES('run-1','sched-1','home','/backup','succeeded','ok',1,2)",[]).expect("run");
        conn.execute("INSERT INTO restore_requests(id,target,snapshot_id,mode,keyring_env,kek_env,state,requested_by,created,updated) VALUES('restore-1','/backup','snap-1','verify','KR','KEK','queued','user-1',1,1)",[]).expect("restore");
        migrate_46_to_47(&mut conn).expect("migrate 47");
        let version: i64 =
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |row| row.get(0)).expect("version");
        assert_eq!(version, 47);
        let (repository, source_owner): (String, Option<String>) = conn
            .query_row("SELECT repository_id,source_owner_id FROM backup_schedules WHERE id='sched-1'", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .expect("repository");
        assert_eq!(repository, "repo-sched-1");
        assert_eq!(source_owner.as_deref(), Some("user-1"));
        let deleted: i64 = conn
            .query_row("SELECT deleted FROM backup_schedules WHERE id='sched-1'", [], |row| row.get(0))
            .expect("deleted");
        assert_eq!(deleted, 0);
        let run: (Option<String>, Option<String>, i64) = conn
            .query_row("SELECT repository_id,snapshot_id,pruned FROM backup_runs WHERE id='run-1'", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .expect("run v47");
        assert_eq!(run, (None, None, 0));
        let restore: (Option<String>, Option<String>, i64) = conn
            .query_row("SELECT repository_id,scope,finalized FROM restore_requests WHERE id='restore-1'", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .expect("restore v47");
        assert_eq!(restore, (None, None, 0));
        assert!(column_names(&conn, "backup_runs").contains(&"logical_bytes".to_owned()));
        let prune_table: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='backup_prune_jobs'",
                [],
                |row| row.get(0),
            )
            .expect("prune table");
        assert_eq!(prune_table, 1);
        let drill_table: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='backup_restore_drills'",
                [],
                |row| row.get(0),
            )
            .expect("drill table");
        assert_eq!(drill_table, 1);
        assert!(column_names(&conn, "backup_restore_drills").contains(&"rto_ms".to_owned()));
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM schema_migrations WHERE version=47", [], |row| row.get(0))
            .expect("migration count");
        assert_eq!(rows, 1);
        let duplicate=conn.execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,next_run,created,created_by,repository_id) VALUES('sched-2','home','/backup2',3600,7,1,100,1,'user-1','repo-sched-1')",[]);
        assert!(duplicate.is_err(), "repository id must be unique");
    }

    fn schema47_connection() -> Connection {
        let mut conn = schema46_connection();
        migrate_46_to_47(&mut conn).expect("schema47");
        conn
    }

    #[test]
    fn schema47_to_48_adds_sync_catalog_and_is_idempotent() {
        let mut conn = schema47_connection();
        migrate_47_to_48(&mut conn).expect("migrate 48");
        let version: i64 = conn.query_row("SELECT max(version) FROM schema_migrations", [], |row| row.get(0)).unwrap();
        assert_eq!(version, 48);
        for table in ["sync_objects", "sync_changes", "sync_feed_state"] {
            let rows: i64 = conn
                .query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?", params![table], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(rows, 1, "missing {table}");
        }
        let columns = column_names(&conn, "sync_objects");
        for name in ["file_id", "path", "revision", "mtime_ns", "ctime_ns", "device", "inode", "deleted"] {
            assert!(columns.contains(&name.to_owned()), "missing sync_objects.{name}");
        }
        let feed_columns = column_names(&conn, "sync_feed_state");
        for name in ["owner_id", "scope", "min_cursor", "updated"] {
            assert!(feed_columns.contains(&name.to_owned()), "missing sync_feed_state.{name}");
        }
        conn.execute("INSERT INTO sync_objects(owner_id,scope,file_id,path,revision,size,mtime_ns,ctime_ns,device,inode,deleted,updated) VALUES('user-1','home','f1','a.txt',1,1,1,1,1,1,0,1)",[]).unwrap();
        let duplicate=conn.execute("INSERT INTO sync_objects(owner_id,scope,file_id,path,revision,size,mtime_ns,ctime_ns,device,inode,deleted,updated) VALUES('user-1','home','f2','a.txt',1,1,1,1,2,2,0,1)",[]);
        assert!(duplicate.is_err(), "active path must be unique");
        migrate_47_to_48(&mut conn).expect_err("second direct migration must not duplicate schema");
        let rows: i64 =
            conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=48", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 1);
    }

    fn schema48_connection() -> Connection {
        let mut conn = schema47_connection();
        migrate_47_to_48(&mut conn).expect("schema48");
        conn
    }

    #[test]
    fn schema48_to_49_adds_media_identity_and_is_idempotent() {
        let mut conn = schema48_connection();
        migrate_48_to_49(&mut conn).expect("migrate 49");
        let version: i64 = conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get(0)).unwrap();
        assert_eq!(version, 49);
        for (table, names) in [
            ("upload_sessions", vec!["media_sha256", "media_captured_at", "media_mime"]),
            ("media_assets", vec!["content_sha256", "captured_at", "mime"]),
            ("media_index_outbox", vec!["content_sha256", "captured_at", "mime"]),
        ] {
            let columns = column_names(&conn, table);
            for name in names {
                assert!(columns.contains(&name.to_owned()), "missing {table}.{name}");
            }
        }
        let index: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='index' AND name='media_assets_content_idx'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(index, 1);
        apply_schema_migrations(&mut conn).expect("idempotent current");
        let rows: i64 =
            conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=49", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 1);
    }

    fn schema49_connection() -> Connection {
        let mut conn = schema48_connection();
        migrate_48_to_49(&mut conn).expect("schema49");
        conn
    }

    #[test]
    fn schema49_to_50_adds_scope_aware_quota_reservations() {
        let mut conn = schema49_connection();
        conn.execute(
            "INSERT INTO quota_reservations(id,user_id,bytes,created,expires) VALUES('r-shared','user-1',7,1,99)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,created,updated,expires,reservation_id,quota_owner_id) VALUES('up-shared','user-1','shared','a.bin','a.bin',7,0,'created',1,1,99,'r-shared','user-1')",[]).unwrap();
        migrate_49_to_50(&mut conn).expect("migrate 50");
        let version: i64 = conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get(0)).unwrap();
        assert_eq!(version, 50);
        let scope: String =
            conn.query_row("SELECT scope FROM quota_reservations WHERE id='r-shared'", [], |r| r.get(0)).unwrap();
        assert_eq!(scope, "shared");
        let index: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='index' AND name='quota_reservations_scope_idx'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(index, 1);
        apply_schema_migrations(&mut conn).expect("idempotent current");
        require_current_schema(&conn).expect("current schema");
        assert_eq!(
            conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=50", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    fn schema50_connection() -> Connection {
        let mut conn = schema49_connection();
        migrate_49_to_50(&mut conn).expect("schema50");
        conn
    }

    #[test]
    fn schema50_to_51_adds_stable_device_identity_and_retires_legacy_orphans() {
        let mut conn = schema50_connection();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
        conn.execute("INSERT INTO devices(id,user_id,label,created,last_seen,revoked) VALUES('live-device','user-1','Chrome · Linux',?,?,0)",params![now-10,now-10]).unwrap();
        conn.execute("INSERT INTO devices(id,user_id,label,created,last_seen,revoked) VALUES('orphan-device','user-1','Chrome · Linux',?,?,0)",params![now-20,now-20]).unwrap();
        conn.execute("INSERT INTO sessions(id,user_id,csrf,expires,epoch,revoked,restricted,created,device_id) VALUES('live-session','user-1','csrf',?,0,0,0,?,'live-device')",params![now+3600,now-10]).unwrap();
        conn.execute("INSERT INTO sessions(id,user_id,csrf,expires,epoch,revoked,restricted,created,device_id) VALUES('expired-session','user-1','csrf2',?,0,0,0,?,'orphan-device')",params![now-1,now-20]).unwrap();
        migrate_50_to_51(&mut conn).expect("migrate 51");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            51
        );
        assert!(column_names(&conn, "devices").contains(&"client_key".to_owned()));
        assert_eq!(
            conn.query_row("SELECT revoked FROM devices WHERE id='live-device'", [], |r| r.get::<_, i64>(0)).unwrap(),
            0
        );
        assert_eq!(
            conn.query_row("SELECT revoked FROM devices WHERE id='orphan-device'", [], |r| r.get::<_, i64>(0)).unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM sessions WHERE id='expired-session'", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        conn.execute("UPDATE devices SET client_key='client-a' WHERE id='live-device'", []).unwrap();
        conn.execute("INSERT INTO devices(id,user_id,label,created,last_seen,revoked,client_key) VALUES('other-revoked','user-1','Chrome · Linux',?,?,1,'client-a')",params![now,now]).unwrap();
        let duplicate=conn.execute("INSERT INTO devices(id,user_id,label,created,last_seen,revoked,client_key) VALUES('duplicate-active','user-1','Chrome · Linux',?,?,0,'client-a')",params![now,now]);
        assert!(duplicate.is_err(), "active client identity must be unique per user");
        apply_schema_migrations(&mut conn).expect("idempotent current");
        require_current_schema(&conn).expect("current schema");
    }

    fn schema51_connection() -> Connection {
        let mut conn = schema50_connection();
        migrate_50_to_51(&mut conn).expect("schema51");
        conn
    }

    #[test]
    fn schema51_to_52_adds_passkey_credentials() {
        let mut conn = schema51_connection();
        migrate_51_to_52(&mut conn).expect("migrate 52");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            52
        );
        let columns = column_names(&conn, "passkeys");
        for name in ["id", "user_id", "credential_id", "credential_json", "label", "created", "last_used", "revoked"] {
            assert!(columns.contains(&name.to_owned()), "missing passkeys.{name}");
        }
        let session_columns = column_names(&conn, "sessions");
        assert!(session_columns.contains(&"reauthenticated".to_owned()), "missing sessions.reauthenticated");
        conn.execute("INSERT INTO passkeys(id,user_id,credential_id,credential_json,label,created,last_used,revoked) VALUES('p1','user-1','cred-a','{}','Android',1,0,0)",[]).unwrap();
        let duplicate=conn.execute("INSERT INTO passkeys(id,user_id,credential_id,credential_json,label,created,last_used,revoked) VALUES('p2','user-1','cred-a','{}','Other',2,0,0)",[]);
        assert!(duplicate.is_err(), "credential id must be globally unique");
        apply_schema_migrations(&mut conn).expect("idempotent current");
        require_current_schema(&conn).expect("current schema");
        assert_eq!(
            conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=52", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    fn schema52_connection() -> Connection {
        let mut conn = schema51_connection();
        migrate_51_to_52(&mut conn).expect("schema52");
        conn
    }

    #[test]
    fn schema52_to_53_adds_content_catalog_and_event_core() {
        let mut conn = schema52_connection();
        migrate_52_to_53(&mut conn).expect("migrate 53");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            53
        );
        for table in ["content_identities", "file_catalog", "catalog_directories", "catalog_state", "core_events"] {
            let rows: i64 = conn
                .query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?", params![table], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(rows, 1, "missing {table}");
        }
        for name in ["namespace", "path", "device", "inode", "size", "mtime_ns", "ctime_ns", "sha256", "updated"] {
            assert!(
                column_names(&conn, "content_identities").contains(&name.to_owned()),
                "missing content_identities.{name}"
            );
        }
        for name in [
            "namespace",
            "path",
            "parent",
            "name",
            "name_fold",
            "directory",
            "size",
            "modified_ns",
            "ctime_ns",
            "device",
            "inode",
            "mime",
            "search_text",
            "deleted",
            "updated",
        ] {
            assert!(column_names(&conn, "file_catalog").contains(&name.to_owned()), "missing file_catalog.{name}");
        }
        apply_schema_migrations(&mut conn).expect("idempotent current");
        require_current_schema(&conn).expect("current schema");
        assert_eq!(
            conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=53", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn schema52_additive_backup_progress_catalog_is_idempotent() {
        let conn = schema52_connection();
        ensure_backup_progress_catalog(&conn).expect("create progress catalog");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            52
        );
        let columns = column_names(&conn, "backup_run_progress");
        for name in ["run_id", "phase", "files_done", "files_total", "bytes_done", "bytes_total", "started", "updated"]
        {
            assert!(columns.contains(&name.to_owned()), "missing backup_run_progress.{name}");
        }
        conn.execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,next_run,created,created_by,repository_id,source_owner_id,deleted) VALUES('progress-schedule','home','/backup',3600,7,1,100,1,'user-1','repo-progress','user-1',0)",[]).unwrap();
        conn.execute("INSERT INTO backup_runs(id,schedule_id,scope,target,state,detail,started,repository_id,snapshot_id,source_owner_id,owner,lease_expires,pruned) VALUES('progress-run','progress-schedule','home','/backup','running','',1,'repo-progress','snap-progress','user-1','worker',999,0)",[]).unwrap();
        conn.execute("INSERT INTO backup_run_progress(run_id,phase,files_done,files_total,bytes_done,bytes_total,started,updated) VALUES('progress-run','uploading',2,4,10,20,1,2)",[]).unwrap();
        let row: (String, i64, i64) = conn
            .query_row(
                "SELECT phase,files_done,bytes_done FROM backup_run_progress WHERE run_id='progress-run'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, ("uploading".to_owned(), 2, 10));
        ensure_backup_progress_catalog(&conn).expect("idempotent progress catalog");
        require_current_schema(&conn).expect_err("schema52 is intentionally behind the current schema");
        let mut conn = conn;
        apply_schema_migrations(&mut conn).expect("migrate current");
        require_current_schema(&conn).expect("schema current");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            SCHEMA_VERSION
        );
    }

    fn schema53_connection() -> Connection {
        let mut conn = schema52_connection();
        migrate_52_to_53(&mut conn).expect("schema53");
        conn
    }

    #[test]
    fn schema53_to_54_adds_upload_part_job_and_search_indexes() {
        let mut conn = schema53_connection();
        conn.execute("INSERT INTO worker_jobs(id,worker,state,payload,created,updated,result) VALUES('legacy-media','media','succeeded','{\"v\":1}',1,2,'{\"state\":\"succeeded\"}')",[]).unwrap();
        migrate_53_to_54(&mut conn).expect("migrate 54");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            54
        );
        for table in ["upload_parts", "core_jobs", "catalog_terms"] {
            let rows: i64 = conn
                .query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?", params![table], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(rows, 1, "missing {table}");
        }
        for name in ["upload_id", "part_index", "size", "durable_at"] {
            assert!(column_names(&conn, "upload_parts").contains(&name.to_owned()), "missing upload_parts.{name}");
        }
        for name in [
            "id",
            "kind",
            "dedupe_key",
            "submitter_id",
            "payload",
            "result",
            "state",
            "owner",
            "lease_expires",
            "lease_fence",
            "attempts",
            "max_attempts",
            "retry_at",
            "last_error",
            "created",
            "updated",
        ] {
            assert!(column_names(&conn, "core_jobs").contains(&name.to_owned()), "missing core_jobs.{name}");
        }
        let imported: (String, String, String) = conn
            .query_row("SELECT kind,state,result FROM core_jobs WHERE id='legacy-media'", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(imported.0, "media.derivative");
        assert_eq!(imported.1, "succeeded");
        assert!(imported.2.contains("succeeded"));
        apply_schema_migrations(&mut conn).expect("idempotent current");
        require_current_schema(&conn).expect("current schema");
        assert_eq!(
            conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=54", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=55", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=56", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=57", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    fn schema54_connection() -> Connection {
        let mut conn = schema53_connection();
        migrate_53_to_54(&mut conn).expect("schema54");
        conn
    }

    #[test]
    fn schema54_to_55_adds_file_comments_and_mentions() {
        let mut conn = schema54_connection();
        migrate_54_to_55(&mut conn).expect("migrate 55");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            55
        );
        for table in ["file_comments", "comment_mentions"] {
            let rows: i64 = conn
                .query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?", params![table], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(rows, 1, "missing {table}");
        }
        for (id, name) in [("comment-author", "comment_author"), ("comment-recipient", "comment_recipient")] {
            conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,'user','x',0,'active',1)",params![id,name]).unwrap();
        }
        conn.execute("INSERT INTO file_comments(id,namespace,path,target_device,target_inode,author_id,author_name,body,created,updated) VALUES('c1','shared','report.pdf',1,2,'comment-author','comment_author','hello',1,1)",[]).unwrap();
        conn.execute("INSERT INTO comment_mentions(comment_id,user_id,created) VALUES('c1','comment-recipient',1)", [])
            .unwrap();
        let duplicate = conn
            .execute("INSERT INTO comment_mentions(comment_id,user_id,created) VALUES('c1','comment-recipient',2)", []);
        assert!(duplicate.is_err(), "one mention per user and comment");
        conn.execute("UPDATE file_comments SET body=NULL,deleted=1 WHERE id='c1'", []).unwrap();
        conn.execute("DELETE FROM users WHERE id IN ('comment-author','comment-recipient')", []).unwrap();
        assert!(
            conn.query_row("SELECT author_id FROM file_comments WHERE id='c1'", [], |r| r.get::<_, Option<String>>(0))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM comment_mentions WHERE comment_id='c1'", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        apply_schema_migrations(&mut conn).expect("idempotent current");
        require_current_schema(&conn).expect("current schema");
    }

    fn schema55_connection() -> Connection {
        let mut conn = schema54_connection();
        migrate_54_to_55(&mut conn).expect("schema55");
        conn
    }

    #[test]
    fn schema55_to_56_adds_oidc_state_and_identity_constraints() {
        let mut conn = schema55_connection();
        migrate_55_to_56(&mut conn).expect("migrate 56");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            56
        );
        for table in ["oidc_login_states", "oidc_identities"] {
            assert_eq!(
                conn.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?",
                    params![table],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
                1,
                "missing {table}"
            )
        }
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('oidc-user','oidc_user','user','x',0,'active',1)",[]).unwrap();
        conn.execute("INSERT INTO oidc_identities(issuer,subject,user_id,created) VALUES('https://issuer.example','subject-1','oidc-user',1)",[]).unwrap();
        assert!(conn.execute("INSERT INTO oidc_identities(issuer,subject,user_id,created) VALUES('https://issuer.example','subject-2','oidc-user',1)",[]).is_err(),"one identity per issuer and user");
        assert!(conn.execute("INSERT INTO oidc_login_states(state_hash,nonce_hash,verifier_ciphertext,verifier_nonce,created,expires) VALUES(zeroblob(31),zeroblob(32),x'01',zeroblob(12),1,2)",[]).is_err(),"state hashes require 256 bits");
        conn.execute("DELETE FROM users WHERE id='oidc-user'", []).unwrap();
        assert_eq!(conn.query_row("SELECT count(*) FROM oidc_identities", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        apply_schema_migrations(&mut conn).expect("idempotent current");
        require_current_schema(&conn).expect("current schema");
    }

    fn schema56_connection() -> Connection {
        let mut conn = schema55_connection();
        migrate_55_to_56(&mut conn).expect("schema56");
        conn
    }

    #[test]
    fn schema56_to_57_adds_scoped_sync_tokens_and_cascade() {
        let mut conn = schema56_connection();
        migrate_56_to_57(&mut conn).expect("migrate 57");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            57
        );
        let columns = column_names(&conn, "sync_tokens");
        for name in [
            "id",
            "owner_id",
            "secret_hash",
            "name",
            "scope",
            "session_epoch",
            "created",
            "expires",
            "last_used",
            "revoked",
        ] {
            assert!(columns.contains(&name.to_owned()), "missing sync_tokens.{name}");
        }
        conn.execute("INSERT INTO sync_tokens(id,owner_id,secret_hash,name,session_epoch,created,expires) VALUES('01234567890123456789','user-1',zeroblob(32),'Laptop',0,1,2)",[]).unwrap();
        assert!(conn.execute("INSERT INTO sync_tokens(id,owner_id,secret_hash,name,scope,session_epoch,created,expires) VALUES('11234567890123456789','user-1',randomblob(32),'Bad','shared',0,1,2)",[]).is_err(),"scope must remain home-only");
        assert!(conn.execute("INSERT INTO sync_tokens(id,owner_id,secret_hash,name,session_epoch,created,expires) VALUES('21234567890123456789','user-1',zeroblob(31),'Bad hash',0,1,2)",[]).is_err(),"secret hashes require 256 bits");
        conn.execute("DELETE FROM users WHERE id='user-1'", []).unwrap();
        assert_eq!(conn.query_row("SELECT count(*) FROM sync_tokens", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        apply_schema_migrations(&mut conn).expect("idempotent current");
        require_current_schema(&conn).expect("current schema");
    }

    fn schema57_connection() -> Connection {
        let mut conn = schema56_connection();
        migrate_56_to_57(&mut conn).expect("schema57");
        conn
    }

    #[test]
    fn schema57_to_58_adds_transactional_fts5_catalog() {
        let mut conn = schema57_connection();
        migrate_57_to_58(&mut conn).expect("migrate 58");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            58
        );
        for table in ["fulltext_documents", "fulltext_fts"] {
            assert_eq!(
                conn.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?",
                    params![table],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
                1,
                "missing {table}"
            )
        }
        conn.execute("INSERT INTO file_catalog(namespace,path,parent,name,name_fold,directory,size,modified_ns,ctime_ns,device,inode,mime,search_text,deleted,updated) VALUES('home:user-1','report.txt','.','report.txt','report.txt',0,12,1,1,1,1,'text/plain','',0,1)",[]).unwrap();
        conn.execute("INSERT INTO fulltext_documents(namespace,path,name,size,modified_ns,ctime_ns,device,inode,mime,status,body,updated) VALUES('home:user-1','report.txt','report.txt',12,1,1,1,1,'text/plain','ready','transactional search needle',1)",[]).unwrap();
        let found: i64 = conn
            .query_row("SELECT count(*) FROM fulltext_fts WHERE fulltext_fts MATCH 'needle'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(found, 1, "FTS5 trigger must publish ready content");
        conn.execute("UPDATE fulltext_documents SET status='failed',body='',error_code='test' WHERE namespace='home:user-1' AND path='report.txt'",[]).unwrap();
        let removed: i64 = conn
            .query_row("SELECT count(*) FROM fulltext_fts WHERE fulltext_fts MATCH 'needle'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(removed, 0, "non-ready content must not remain searchable");
        conn.execute("DELETE FROM file_catalog WHERE namespace='home:user-1' AND path='report.txt'", []).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM fulltext_documents", [], |r| r.get::<_, i64>(0)).unwrap(),
            0,
            "catalog deletion must cascade"
        );
        conn.execute("INSERT INTO file_catalog(namespace,path,parent,name,name_fold,directory,size,modified_ns,ctime_ns,device,inode,mime,search_text,deleted,updated) VALUES('home:user-1','private.txt','.','private.txt','private.txt',0,6,1,1,1,2,'text/plain','',0,1)",[]).unwrap();
        conn.execute("INSERT INTO fulltext_documents(namespace,path,name,size,modified_ns,ctime_ns,device,inode,mime,status,body,updated) VALUES('home:user-1','private.txt','private.txt',6,1,1,1,2,'text/plain','ready','private needle',1)",[]).unwrap();
        conn.execute("DELETE FROM users WHERE id='user-1'", []).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM fulltext_documents", [], |r| r.get::<_, i64>(0)).unwrap(),
            0,
            "account purge must erase extracted text"
        );
        apply_schema_migrations(&mut conn).expect("idempotent current");
        require_current_schema(&conn).expect("current schema");
    }

    fn schema58_connection() -> Connection {
        let mut conn = schema57_connection();
        migrate_57_to_58(&mut conn).expect("schema58");
        conn
    }

    #[test]
    fn schema58_to_59_adds_stable_ldap_identity_constraints() {
        let mut conn = schema58_connection();
        migrate_58_to_59(&mut conn).expect("migrate 59");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            59
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='ldap_identities'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('ldap-u1','ldap_one','user','x',0,'active',1),('ldap-u2','ldap_two','user','x',0,'active',1)",[]).unwrap();
        conn.execute("INSERT INTO ldap_identities(directory_id,subject,user_id,dn_snapshot,created) VALUES('corp','c3RhYmxlLTE','ldap-u1','uid=one,dc=example,dc=org',1)",[]).unwrap();
        assert!(conn.execute("INSERT INTO ldap_identities(directory_id,subject,user_id,created) VALUES('corp','c3RhYmxlLTI','ldap-u1',1)",[]).is_err(),"one identity per directory and user");
        assert!(conn.execute("INSERT INTO ldap_identities(directory_id,subject,user_id,created) VALUES('corp','c3RhYmxlLTE','ldap-u2',1)",[]).is_err(),"stable subject cannot bind two users");
        conn.execute("DELETE FROM users WHERE id='ldap-u1'", []).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM ldap_identities", [], |r| r.get::<_, i64>(0)).unwrap(),
            0,
            "user purge cascades directory identity"
        );
        apply_schema_migrations(&mut conn).expect("idempotent current");
        require_current_schema(&conn).expect("current schema");
    }

    #[test]
    fn schema59_migration_failure_rolls_back_all_ddl() {
        let mut conn = schema58_connection();
        conn.execute_batch("CREATE TABLE ldap_identities(conflict TEXT);").expect("conflicting table");
        let error = apply_schema_migrations(&mut conn).expect_err("migration must fail closed");
        assert!(error.to_string().contains("ldap_identities"), "unexpected migration error: {error:#}");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            58
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='index' AND name='ldap_identities_user_idx'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }

    fn schema59_connection() -> Connection {
        let mut conn = schema58_connection();
        migrate_58_to_59(&mut conn).expect("schema59");
        conn
    }

    #[test]
    fn schema59_to_60_adds_fail_closed_sync_device_enrollment() {
        let mut conn = schema59_connection();
        migrate_59_to_60(&mut conn).expect("migrate 60");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |row| row.get::<_, i64>(0)).unwrap(),
            60
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='sync_device_enrollments'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('pair-u1','pair_one','user','x',0,'active',1)",[]).unwrap();
        conn.execute("INSERT INTO sync_device_enrollments(id,secret_challenge,user_code_hash,device_name,ttl_days,state,created,expires) VALUES('01234567890123456789',zeroblob(32),randomblob(32),'Laptop',90,'pending',1,2)",[]).unwrap();
        assert!(conn.execute("INSERT INTO sync_device_enrollments(id,secret_challenge,user_code_hash,device_name,ttl_days,state,owner_id,session_epoch,created,expires) VALUES('11234567890123456789',zeroblob(32),randomblob(32),'Bad',90,'delivered','pair-u1',0,1,2)",[]).is_err(),"delivered state requires encrypted token material");
        assert!(conn.execute("INSERT INTO sync_device_enrollments(id,secret_challenge,user_code_hash,device_name,ttl_days,state,owner_id,session_epoch,created,expires) VALUES('31234567890123456789',zeroblob(32),randomblob(32),'Bad',90,'acknowledged','pair-u1',0,1,2)",[]).is_err(),"acknowledged state requires an issued token reference");
        assert!(conn.execute("INSERT INTO sync_device_enrollments(id,secret_challenge,user_code_hash,device_name,ttl_days,state,created,expires) VALUES('21234567890123456789',zeroblob(31),randomblob(32),'Bad',90,'pending',1,2)",[]).is_err(),"client challenge must be 256 bits");
        apply_schema_migrations(&mut conn).expect("idempotent current");
        require_current_schema(&conn).expect("current schema");
    }

    #[test]
    fn schema60_migration_failure_rolls_back_all_ddl() {
        let mut conn = schema59_connection();
        conn.execute_batch("CREATE TABLE sync_device_enrollments(conflict TEXT);").expect("conflicting table");
        let error = apply_schema_migrations(&mut conn).expect_err("migration must fail closed");
        assert!(error.to_string().contains("sync_device_enrollments"), "unexpected migration error: {error:#}");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |row| row.get::<_, i64>(0)).unwrap(),
            59
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='index' AND name='sync_device_enrollments_expiry_idx'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }

    fn schema60_connection() -> Connection {
        let mut conn = schema59_connection();
        migrate_59_to_60(&mut conn).expect("schema60");
        conn
    }

    #[test]
    fn schema60_to_61_adds_personal_calendar_and_contacts_catalog() {
        let mut conn = schema60_connection();
        migrate_60_to_61(&mut conn).expect("migrate 61");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |row| row.get::<_, i64>(0)).unwrap(),
            61
        );
        for table in ["pim_collections", "pim_objects", "pim_changes"] {
            assert_eq!(
                conn.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?",
                    params![table],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
                1,
                "missing {table}"
            );
        }
        assert_eq!(
            conn.query_row("SELECT enabled FROM feature_flags WHERE name='pim'", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            0,
            "new protocol must be opt-in at migration time"
        );
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('pim-user','pim_user','user','x',0,'active',1)",[]).unwrap();
        conn.execute("INSERT INTO pim_collections(id,owner_id,kind,slug,display_name,created,updated) VALUES('01234567890123456789','pim-user','calendar','personal','Personal',1,1)",[]).unwrap();
        conn.execute("INSERT INTO pim_objects(id,collection_id,href,uid,component_type,content_type,payload,etag,revision,created,updated) VALUES('11234567890123456789','01234567890123456789','event.ics','uid-1','VEVENT','text/calendar','BEGIN:VCALENDAR','\"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"',1,1,1)",[]).unwrap();
        assert!(conn.execute("INSERT INTO pim_objects(id,collection_id,href,uid,component_type,content_type,payload,etag,revision,created,updated) VALUES('21234567890123456789','01234567890123456789','other.ics','uid-1','VEVENT','text/calendar','x','\"1123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"',2,1,1)",[]).is_err(),"active UID must be unique per collection");
        conn.execute("UPDATE pim_objects SET deleted=1 WHERE id='11234567890123456789'", []).unwrap();
        conn.execute("INSERT INTO pim_objects(id,collection_id,href,uid,component_type,content_type,payload,etag,revision,created,updated) VALUES('21234567890123456789','01234567890123456789','other.ics','uid-1','VEVENT','text/calendar','x','\"1123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"',2,1,1)",[]).unwrap();
        apply_schema_migrations(&mut conn).expect("idempotent current");
        require_current_schema(&conn).expect("current schema");
    }

    #[test]
    fn schema61_migration_failure_rolls_back_all_pim_ddl() {
        let mut conn = schema60_connection();
        conn.execute_batch("CREATE TABLE pim_objects(conflict TEXT);").expect("conflicting table");
        let error = apply_schema_migrations(&mut conn).expect_err("migration must fail closed");
        assert!(error.to_string().contains("pim_objects"), "unexpected migration error: {error:#}");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |row| row.get::<_, i64>(0)).unwrap(),
            60
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='pim_collections'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM feature_flags WHERE name='pim'", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    fn schema61_connection() -> Connection {
        let mut conn = schema60_connection();
        migrate_60_to_61(&mut conn).expect("schema61");
        conn
    }

    #[test]
    fn schema61_to_62_adds_federation_catalog_disabled_by_default() {
        let mut conn = schema61_connection();
        migrate_61_to_62(&mut conn).expect("migrate 62");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |row| row.get::<_, i64>(0)).unwrap(),
            62
        );
        for table in
            ["federation_peers", "federation_outgoing_shares", "federation_incoming_shares", "federation_invites"]
        {
            assert_eq!(
                conn.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?",
                    params![table],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
                1,
                "missing {table}"
            );
        }
        // Server-to-server sharing must never switch itself on during an upgrade.
        assert_eq!(
            conn.query_row("SELECT enabled FROM feature_flags WHERE name='federation'", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            0,
            "federation must be opt-in at migration time"
        );
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('fed-user','fed_user','user','x',0,'active',1)",[]).unwrap();
        conn.execute("INSERT INTO federation_peers(domain,end_point,created) VALUES('peer.example','https://peer.example/ocm',1)",[]).unwrap();
        // A share must reference a registered peer: the allowlist is enforced in the schema too.
        assert!(conn.execute("INSERT INTO federation_outgoing_shares(id,owner_id,scope,path,name,resource_type,share_with,peer_domain,permissions,secret_verifier,state,created,updated) VALUES('out12345','fed-user','home','a/b.txt','b.txt','file','bob@other.example','other.example','read','v','sent',1,1)",[]).is_err(),"unregistered peer must be refused");
        conn.execute("INSERT INTO federation_outgoing_shares(id,owner_id,scope,path,name,resource_type,share_with,peer_domain,permissions,secret_verifier,state,created,updated) VALUES('out12345','fed-user','home','a/b.txt','b.txt','file','bob@peer.example','peer.example','read','v','sent',1,1)",[]).unwrap();
        conn.execute("INSERT INTO federation_incoming_shares(id,recipient_id,provider_id,peer_domain,owner_address,sender_address,name,resource_type,remote_uri,permissions,secret_cipher,secret_nonce,state,created,updated) VALUES('in123456','fed-user','p-1','peer.example','a@peer.example','a@peer.example','doc.txt','file','https://peer.example/dav/','read',x'00',x'01','pending',1,1)",[]).unwrap();
        // The same remote share must not be able to land twice.
        assert!(conn.execute("INSERT INTO federation_incoming_shares(id,recipient_id,provider_id,peer_domain,owner_address,sender_address,name,resource_type,remote_uri,permissions,secret_cipher,secret_nonce,state,created,updated) VALUES('in999999','fed-user','p-1','peer.example','a@peer.example','a@peer.example','doc.txt','file','https://peer.example/dav/','read',x'00',x'01','pending',1,1)",[]).is_err(),"duplicate provider id per peer must be refused");
        // Removing a peer must not leave shares pointing at an unknown origin.
        conn.execute("DELETE FROM federation_peers WHERE domain='peer.example'", []).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM federation_outgoing_shares", [], |r| r.get::<_, i64>(0)).unwrap(),
            0,
            "peer removal must cascade"
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM federation_incoming_shares", [], |r| r.get::<_, i64>(0)).unwrap(),
            0,
            "peer removal must cascade"
        );
        apply_schema_migrations(&mut conn).expect("idempotent current");
        require_current_schema(&conn).expect("current schema");
    }

    #[test]
    fn schema62_migration_failure_rolls_back_all_federation_ddl() {
        let mut conn = schema61_connection();
        conn.execute_batch("CREATE TABLE federation_invites(conflict TEXT);").expect("conflicting table");
        let error = apply_schema_migrations(&mut conn).expect_err("migration must fail closed");
        assert!(error.to_string().contains("federation_invites"), "unexpected migration error: {error:#}");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |row| row.get::<_, i64>(0)).unwrap(),
            61
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='federation_peers'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM feature_flags WHERE name='federation'", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn schema58_migration_failure_rolls_back_fts_ddl() {
        let mut conn = schema57_connection();
        conn.execute_batch("CREATE TABLE fulltext_fts(conflict TEXT);").expect("conflicting table");
        let error = apply_schema_migrations(&mut conn).expect_err("migration must fail closed");
        assert!(error.to_string().contains("fulltext_fts"), "unexpected migration error: {error:#}");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            57
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='fulltext_documents'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0,
            "schema58 table must roll back"
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='trigger' AND name='fulltext_documents_ai'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0,
            "schema58 triggers must roll back"
        );
    }

    #[test]
    fn schema57_migration_failure_rolls_back_all_ddl() {
        let mut conn = schema56_connection();
        conn.execute_batch("CREATE TABLE sync_tokens(conflict TEXT);").expect("conflicting table");
        let error = apply_schema_migrations(&mut conn).expect_err("migration must fail closed");
        assert!(error.to_string().contains("sync_tokens"), "unexpected migration error: {error:#}");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            56
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='index' AND name='sync_tokens_expiry_idx'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0,
            "schema57 DDL must roll back"
        );
    }

    #[test]
    fn schema56_migration_failure_rolls_back_all_ddl() {
        let mut conn = schema55_connection();
        conn.execute_batch("CREATE TABLE oidc_identities(conflict TEXT);").expect("conflicting table");
        let error = apply_schema_migrations(&mut conn).expect_err("migration must fail closed");
        assert!(error.to_string().contains("oidc_identities"), "unexpected migration error: {error:#}");
        assert_eq!(
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get::<_, i64>(0)).unwrap(),
            55
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='oidc_login_states'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0,
            "earlier schema56 DDL must roll back"
        );
    }

    #[test]
    fn schema49_migration_failure_rolls_back_all_ddl() {
        let mut conn = schema48_connection();
        conn.execute_batch("CREATE INDEX media_assets_content_idx ON media_assets(owner_id);").unwrap();
        let error = apply_schema_migrations(&mut conn).expect_err("migration must fail closed");
        assert!(error.to_string().contains("media_assets_content_idx"), "unexpected: {error:#}");
        let version: i64 = conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get(0)).unwrap();
        assert_eq!(version, 48);
        assert!(
            !column_names(&conn, "upload_sessions").contains(&"media_sha256".to_owned()),
            "schema49 ALTER TABLE must roll back"
        );
    }

    #[test]
    fn schema48_migration_failure_rolls_back_all_ddl() {
        let mut conn = schema47_connection();
        conn.execute_batch("CREATE TABLE sync_changes(seq INTEGER PRIMARY KEY);").unwrap();
        let error = apply_schema_migrations(&mut conn).expect_err("migration must fail closed");
        assert!(error.to_string().contains("sync_changes"), "unexpected: {error:#}");
        let version: i64 = conn.query_row("SELECT max(version) FROM schema_migrations", [], |r| r.get(0)).unwrap();
        assert_eq!(version, 47);
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='sync_objects'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(rows, 0, "sync_objects DDL must roll back");
    }

    #[test]
    fn schema47_migration_failure_rolls_back_all_ddl() {
        let mut conn = schema46_connection();
        conn.execute_batch("CREATE TABLE backup_prune_jobs(id TEXT PRIMARY KEY);").expect("conflicting table");
        let error = apply_schema_migrations(&mut conn).expect_err("migration must fail closed");
        assert!(error.to_string().contains("backup_prune_jobs"), "unexpected migration error: {error:#}");
        let version: i64 =
            conn.query_row("SELECT max(version) FROM schema_migrations", [], |row| row.get(0)).expect("version");
        assert_eq!(version, 46);
        assert!(
            !column_names(&conn, "backup_schedules").contains(&"repository_id".to_owned()),
            "ALTER TABLE changes must roll back with the transaction"
        );
    }
}
