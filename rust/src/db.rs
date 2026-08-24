use crate::{config::Config, perf, security};
use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OpenFlags};
use std::{
    env,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    os::{fd::AsRawFd, unix::fs::{OpenOptionsExt, PermissionsExt}},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const BASE_SCHEMA_VERSION: i64 = 46;
pub const SCHEMA_VERSION: i64 = 53;
const FEATURE_NAMES: [&str; 7] = [
    "backup",
    "restore",
    "media",
    "smart_ingest",
    "webdav",
    "resumable_upload",
    "dedupe",
];

struct MigrationLock(File);
impl Drop for MigrationLock {
    fn drop(&mut self) {
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN); }
    }
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut value = OsString::from(path.as_os_str());
    value.push(suffix);
    PathBuf::from(value)
}

fn migration_lock(path: &Path) -> Result<MigrationLock> {
    if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
    let lock_path = sidecar(path, ".migration.lock");
    let file = OpenOptions::new().read(true).write(true).create(true).mode(0o600)
        .open(&lock_path).with_context(|| format!("open migration lock {}", lock_path.display()))?;
    fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o600))?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if rc != 0 { return Err(std::io::Error::last_os_error()).context("lock schema migration"); }
    Ok(MigrationLock(file))
}

fn private_sqlite_files(path: &Path) -> Result<()> {
    for candidate in [path.to_path_buf(), sidecar(path, "-wal"), sidecar(path, "-shm")] {
        match fs::set_permissions(&candidate, fs::Permissions::from_mode(0o600)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).with_context(|| format!("secure sqlite {}", candidate.display())),
        }
    }
    Ok(())
}

pub fn open(path: &Path) -> Result<Connection> {
    perf::db_open_rw();
    if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_FULL_MUTEX)
        .with_context(|| format!("open sqlite {}", path.display()))?;
    conn.busy_timeout(Duration::from_secs(15))?;
    conn.set_prepared_statement_cache_capacity(128);
    conn.pragma_update(None, "foreign_keys", "ON")?;
    let journal:String=conn.query_row("PRAGMA journal_mode",[],|r|r.get(0))?;
    if !journal.eq_ignore_ascii_case("wal"){conn.pragma_update(None, "journal_mode", "WAL")?;}
    conn.pragma_update(None, "secure_delete", "ON")?;
    Ok(conn)
}

pub fn open_readonly(path:&Path)->Result<Connection>{
    perf::db_open_ro();
    let conn=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_FULL_MUTEX)
        .with_context(||format!("open sqlite read-only {}",path.display()))?;
    conn.busy_timeout(Duration::from_secs(15))?;
    conn.set_prepared_statement_cache_capacity(128);
    conn.pragma_update(None,"foreign_keys","ON")?;
    conn.pragma_update(None,"query_only","ON")?;
    Ok(conn)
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
         );"
    )?;
    tx.execute("UPDATE backup_schedules SET repository_id='repo-'||id WHERE repository_id IS NULL OR repository_id=''", [])?;
    tx.execute("UPDATE backup_schedules SET source_owner_id=created_by WHERE source_owner_id IS NULL OR source_owner_id=''", [])?;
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
         );"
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
           WHERE content_sha256 IS NOT NULL AND content_sha256<>'';"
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
         CREATE INDEX quota_reservations_scope_idx ON quota_reservations(scope,expires);"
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
           ON devices(user_id,revoked,last_seen DESC);"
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
         ALTER TABLE sessions ADD COLUMN reauthenticated INTEGER NOT NULL DEFAULT 0;"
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
         CREATE INDEX core_events_namespace_seq_idx ON core_events(namespace,seq);"
    )?;
    tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(53,?)", params![now])?;
    tx.commit()?;
    Ok(())
}

fn apply_schema_migrations(conn: &mut Connection) -> Result<()> {
    let exists: i64 = conn.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'", [], |r| r.get(0))?;
    if exists == 0 { return Ok(()); }
    loop {
        let version: i64 = conn.query_row("SELECT COALESCE(MAX(version),0) FROM schema_migrations", [], |r| r.get(0))?;
        match version {
            SCHEMA_VERSION => return Ok(()),
            BASE_SCHEMA_VERSION => migrate_46_to_47(conn)?,
            47 => migrate_47_to_48(conn)?,
            48 => migrate_48_to_49(conn)?,
            49 => migrate_49_to_50(conn)?,
            50 => migrate_50_to_51(conn)?,
            51 => migrate_51_to_52(conn)?,
            52 => migrate_52_to_53(conn)?,
            value if value > SCHEMA_VERSION => bail!("unsupported-schema-version:{value}; expected:{SCHEMA_VERSION}"),
            value => bail!("unsupported-schema-version:{value}; migration-base:{BASE_SCHEMA_VERSION}"),
        }
    }
}

pub fn require_current_schema(conn: &Connection) -> Result<()> {
    let exists: i64 = conn.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'", [], |r| r.get(0))?;
    if exists == 0 { bail!("fresh-schema-not-initialized"); }
    let version: i64 = conn.query_row("SELECT COALESCE(MAX(version),0) FROM schema_migrations", [], |r| r.get(0))?;
    if version != SCHEMA_VERSION { bail!("unsupported-schema-version:{version}; expected:{SCHEMA_VERSION}"); }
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
         CREATE INDEX IF NOT EXISTS backup_run_progress_updated_idx ON backup_run_progress(updated,run_id);"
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
           ON devices(user_id,revoked,last_seen DESC);",
    )?;
    Ok(())
}

fn create_fresh_schema(conn: &mut Connection) -> Result<()> {
    let has_migrations: i64 = conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'",
        [], |r| r.get(0))?;
    if has_migrations != 0 { return Ok(()); }
    let objects: i64 = conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        [], |r| r.get(0))?;
    if objects != 0 { bail!("legacy-schema-migration-required"); }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tx = conn.transaction()?;
    tx.execute_batch(include_str!("schema46.sql"))?;
    for version in 1..=BASE_SCHEMA_VERSION {
        tx.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(?,?)", params![version, now])?;
    }
    for name in FEATURE_NAMES {
        tx.execute("INSERT INTO feature_flags(name,enabled) VALUES(?,0)", params![name])?;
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
        if let Some(enabled) = feature_value(name)? { wanted.push((name, enabled)); }
    }
    if wanted.is_empty() { return Ok(()); }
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
    if bytes.is_empty() || bytes.len() > 64 || !bytes[0].is_ascii_alphanumeric() { return false; }
    bytes[1..].iter().all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'.' | b'-'))
}

fn unexpected_fresh_root_entry(root: &Path) -> Result<Option<String>> {
    let reserved = [
        ".shnas.db", ".shnas.db-wal", ".shnas.db-shm", ".shnas.db.migration.lock",
        "shared", "homes", ".provisioning",
    ];
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !reserved.contains(&name.as_str()) { return Ok(Some(name)); }
    }
    Ok(None)
}

fn bootstrap_if_empty(config: &Config, conn: &mut Connection) -> Result<()> {
    fs::create_dir_all(&config.root)?;
    fs::create_dir_all(config.root.join("shared"))?;
    fs::create_dir_all(config.root.join("homes"))?;
    let users: i64 = conn.query_row("SELECT count(*) FROM users", [], |r| r.get(0))?;
    if users == 0 {
        if unexpected_fresh_root_entry(&config.root)?.is_some() { bail!("migration-required"); }
        let username = env::var("NAS_USER").unwrap_or_else(|_| "admin".into());
        if !valid_username(&username) { bail!("invalid-username"); }
        let password = env::var("NAS_PASSWORD").ok().filter(|v| !v.is_empty())
            .unwrap_or_else(|| security::random_token(32));
        let state = if username == "admin" || password == "admin" { "password_change_required" } else { "active" };
        let must_change = i64::from(state != "active");
        let uid = uuid::Uuid::new_v4().to_string();
        let verifier = security::password_hash(&password);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
        let provisioning = config.root.join(".provisioning");
        fs::create_dir_all(&provisioning)?;
        let stage = provisioning.join(&uid);
        let final_home = config.root.join("homes").join(&uid);
        if final_home.exists() { bail!("home-already-exists"); }
        fs::create_dir(&stage)?;
        fs::set_permissions(&stage, fs::Permissions::from_mode(0o700))?;
        let tx = conn.transaction()?;
        if let Err(error) = tx.execute(
            "INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,?,?,?,?)",
            params![uid, username, "admin", verifier, i64::try_from(config.default_quota_admin).unwrap_or(i64::MAX), state, must_change, 0i64, now]) {
            let _ = fs::remove_dir_all(&stage);
            return Err(error.into());
        }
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
    if bootstrap { bootstrap_if_empty(config, &mut conn)?; }
    apply_feature_environment(&mut conn)?;
    private_sqlite_files(&config.db)?;
    Ok(())
}

pub fn ensure_current_schema(config: &Config) -> Result<()> { prepare(config, false) }
pub fn initialize(config: &Config) -> Result<()> { prepare(config, true) }

#[cfg(test)]
mod tests {
    use super::*;

    fn schema46_connection() -> Connection {
        let conn=Connection::open_in_memory().expect("sqlite");conn.pragma_update(None,"foreign_keys","ON").expect("foreign keys");conn.execute_batch(include_str!("schema46.sql")).expect("schema46");
        for version in 1..=46i64{conn.execute("INSERT INTO schema_migrations(version,applied_at) VALUES(?,1)",params![version]).expect("migration row");}
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('user-1','phase3','admin','x',0,'active',1)",[]).expect("user");
        conn
    }

    fn column_names(conn:&Connection,table:&str)->Vec<String>{let mut statement=conn.prepare(&format!("PRAGMA table_info({table})")).expect("pragma");statement.query_map([],|row|row.get::<_,String>(1)).expect("columns").collect::<rusqlite::Result<Vec<_>>>().expect("column list")}

    #[test]
    fn schema46_to_47_migrates_backup_catalog_and_is_idempotent() {
        let mut conn=schema46_connection();conn.execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,next_run,created,created_by) VALUES('sched-1','home','/backup',3600,7,1,100,1,'user-1')",[]).expect("schedule");conn.execute("INSERT INTO backup_runs(id,schedule_id,scope,target,state,detail,started,finished) VALUES('run-1','sched-1','home','/backup','succeeded','ok',1,2)",[]).expect("run");conn.execute("INSERT INTO restore_requests(id,target,snapshot_id,mode,keyring_env,kek_env,state,requested_by,created,updated) VALUES('restore-1','/backup','snap-1','verify','KR','KEK','queued','user-1',1,1)",[]).expect("restore");
        migrate_46_to_47(&mut conn).expect("migrate 47");
        let version:i64=conn.query_row("SELECT max(version) FROM schema_migrations",[],|row|row.get(0)).expect("version");assert_eq!(version,47);let(repository,source_owner):(String,Option<String>)=conn.query_row("SELECT repository_id,source_owner_id FROM backup_schedules WHERE id='sched-1'",[],|row|Ok((row.get(0)?,row.get(1)?))).expect("repository");assert_eq!(repository,"repo-sched-1");assert_eq!(source_owner.as_deref(),Some("user-1"));let deleted:i64=conn.query_row("SELECT deleted FROM backup_schedules WHERE id='sched-1'",[],|row|row.get(0)).expect("deleted");assert_eq!(deleted,0);
        let run:(Option<String>,Option<String>,i64)=conn.query_row("SELECT repository_id,snapshot_id,pruned FROM backup_runs WHERE id='run-1'",[],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))).expect("run v47");assert_eq!(run,(None,None,0));let restore:(Option<String>,Option<String>,i64)=conn.query_row("SELECT repository_id,scope,finalized FROM restore_requests WHERE id='restore-1'",[],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))).expect("restore v47");assert_eq!(restore,(None,None,0));
        assert!(column_names(&conn,"backup_runs").contains(&"logical_bytes".to_owned()));let prune_table:i64=conn.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='backup_prune_jobs'",[],|row|row.get(0)).expect("prune table");assert_eq!(prune_table,1);let drill_table:i64=conn.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='backup_restore_drills'",[],|row|row.get(0)).expect("drill table");assert_eq!(drill_table,1);assert!(column_names(&conn,"backup_restore_drills").contains(&"rto_ms".to_owned()));
        let rows:i64=conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=47",[],|row|row.get(0)).expect("migration count");assert_eq!(rows,1);
        let duplicate=conn.execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,next_run,created,created_by,repository_id) VALUES('sched-2','home','/backup2',3600,7,1,100,1,'user-1','repo-sched-1')",[]);assert!(duplicate.is_err(),"repository id must be unique");
    }


    fn schema47_connection() -> Connection {
        let mut conn=schema46_connection();migrate_46_to_47(&mut conn).expect("schema47");conn
    }

    #[test]
    fn schema47_to_48_adds_sync_catalog_and_is_idempotent() {
        let mut conn=schema47_connection();
        migrate_47_to_48(&mut conn).expect("migrate 48");
        let version:i64=conn.query_row("SELECT max(version) FROM schema_migrations",[],|row|row.get(0)).unwrap();assert_eq!(version,48);
        for table in ["sync_objects","sync_changes","sync_feed_state"]{let rows:i64=conn.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?",params![table],|r|r.get(0)).unwrap();assert_eq!(rows,1,"missing {table}");}
        let columns=column_names(&conn,"sync_objects");for name in ["file_id","path","revision","mtime_ns","ctime_ns","device","inode","deleted"]{assert!(columns.contains(&name.to_owned()),"missing sync_objects.{name}");}let feed_columns=column_names(&conn,"sync_feed_state");for name in ["owner_id","scope","min_cursor","updated"]{assert!(feed_columns.contains(&name.to_owned()),"missing sync_feed_state.{name}");}
        conn.execute("INSERT INTO sync_objects(owner_id,scope,file_id,path,revision,size,mtime_ns,ctime_ns,device,inode,deleted,updated) VALUES('user-1','home','f1','a.txt',1,1,1,1,1,1,0,1)",[]).unwrap();
        let duplicate=conn.execute("INSERT INTO sync_objects(owner_id,scope,file_id,path,revision,size,mtime_ns,ctime_ns,device,inode,deleted,updated) VALUES('user-1','home','f2','a.txt',1,1,1,1,2,2,0,1)",[]);assert!(duplicate.is_err(),"active path must be unique");
        migrate_47_to_48(&mut conn).expect_err("second direct migration must not duplicate schema");let rows:i64=conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=48",[],|r|r.get(0)).unwrap();assert_eq!(rows,1);
    }

    fn schema48_connection() -> Connection {
        let mut conn=schema47_connection();migrate_47_to_48(&mut conn).expect("schema48");conn
    }

    #[test]
    fn schema48_to_49_adds_media_identity_and_is_idempotent() {
        let mut conn=schema48_connection();migrate_48_to_49(&mut conn).expect("migrate 49");
        let version:i64=conn.query_row("SELECT max(version) FROM schema_migrations",[],|r|r.get(0)).unwrap();assert_eq!(version,49);
        for (table,names) in [("upload_sessions",vec!["media_sha256","media_captured_at","media_mime"]),("media_assets",vec!["content_sha256","captured_at","mime"]),("media_index_outbox",vec!["content_sha256","captured_at","mime"])]{let columns=column_names(&conn,table);for name in names{assert!(columns.contains(&name.to_owned()),"missing {table}.{name}");}}
        let index:i64=conn.query_row("SELECT count(*) FROM sqlite_master WHERE type='index' AND name='media_assets_content_idx'",[],|r|r.get(0)).unwrap();assert_eq!(index,1);
        apply_schema_migrations(&mut conn).expect("idempotent current");let rows:i64=conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=49",[],|r|r.get(0)).unwrap();assert_eq!(rows,1);
    }

    fn schema49_connection() -> Connection {
        let mut conn=schema48_connection();migrate_48_to_49(&mut conn).expect("schema49");conn
    }

    #[test]
    fn schema49_to_50_adds_scope_aware_quota_reservations() {
        let mut conn=schema49_connection();
        conn.execute("INSERT INTO quota_reservations(id,user_id,bytes,created,expires) VALUES('r-shared','user-1',7,1,99)",[]).unwrap();
        conn.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,created,updated,expires,reservation_id,quota_owner_id) VALUES('up-shared','user-1','shared','a.bin','a.bin',7,0,'created',1,1,99,'r-shared','user-1')",[]).unwrap();
        migrate_49_to_50(&mut conn).expect("migrate 50");
        let version:i64=conn.query_row("SELECT max(version) FROM schema_migrations",[],|r|r.get(0)).unwrap();assert_eq!(version,50);
        let scope:String=conn.query_row("SELECT scope FROM quota_reservations WHERE id='r-shared'",[],|r|r.get(0)).unwrap();assert_eq!(scope,"shared");
        let index:i64=conn.query_row("SELECT count(*) FROM sqlite_master WHERE type='index' AND name='quota_reservations_scope_idx'",[],|r|r.get(0)).unwrap();assert_eq!(index,1);
        apply_schema_migrations(&mut conn).expect("idempotent current");require_current_schema(&conn).expect("current schema");
        assert_eq!(conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=50",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    }

    fn schema50_connection() -> Connection {
        let mut conn=schema49_connection();migrate_49_to_50(&mut conn).expect("schema50");conn
    }

    #[test]
    fn schema50_to_51_adds_stable_device_identity_and_retires_legacy_orphans() {
        let mut conn=schema50_connection();
        let now=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
        conn.execute("INSERT INTO devices(id,user_id,label,created,last_seen,revoked) VALUES('live-device','user-1','Chrome · Linux',?,?,0)",params![now-10,now-10]).unwrap();
        conn.execute("INSERT INTO devices(id,user_id,label,created,last_seen,revoked) VALUES('orphan-device','user-1','Chrome · Linux',?,?,0)",params![now-20,now-20]).unwrap();
        conn.execute("INSERT INTO sessions(id,user_id,csrf,expires,epoch,revoked,restricted,created,device_id) VALUES('live-session','user-1','csrf',?,0,0,0,?,'live-device')",params![now+3600,now-10]).unwrap();
        conn.execute("INSERT INTO sessions(id,user_id,csrf,expires,epoch,revoked,restricted,created,device_id) VALUES('expired-session','user-1','csrf2',?,0,0,0,?,'orphan-device')",params![now-1,now-20]).unwrap();
        migrate_50_to_51(&mut conn).expect("migrate 51");
        assert_eq!(conn.query_row("SELECT max(version) FROM schema_migrations",[],|r|r.get::<_,i64>(0)).unwrap(),51);
        assert!(column_names(&conn,"devices").contains(&"client_key".to_owned()));
        assert_eq!(conn.query_row("SELECT revoked FROM devices WHERE id='live-device'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        assert_eq!(conn.query_row("SELECT revoked FROM devices WHERE id='orphan-device'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(conn.query_row("SELECT count(*) FROM sessions WHERE id='expired-session'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        conn.execute("UPDATE devices SET client_key='client-a' WHERE id='live-device'",[]).unwrap();
        conn.execute("INSERT INTO devices(id,user_id,label,created,last_seen,revoked,client_key) VALUES('other-revoked','user-1','Chrome · Linux',?,?,1,'client-a')",params![now,now]).unwrap();
        let duplicate=conn.execute("INSERT INTO devices(id,user_id,label,created,last_seen,revoked,client_key) VALUES('duplicate-active','user-1','Chrome · Linux',?,?,0,'client-a')",params![now,now]);
        assert!(duplicate.is_err(),"active client identity must be unique per user");
        apply_schema_migrations(&mut conn).expect("idempotent current");require_current_schema(&conn).expect("current schema");
    }

    fn schema51_connection() -> Connection {
        let mut conn=schema50_connection();migrate_50_to_51(&mut conn).expect("schema51");conn
    }

    #[test]
    fn schema51_to_52_adds_passkey_credentials() {
        let mut conn=schema51_connection();
        migrate_51_to_52(&mut conn).expect("migrate 52");
        assert_eq!(conn.query_row("SELECT max(version) FROM schema_migrations",[],|r|r.get::<_,i64>(0)).unwrap(),52);
        let columns=column_names(&conn,"passkeys");for name in ["id","user_id","credential_id","credential_json","label","created","last_used","revoked"]{assert!(columns.contains(&name.to_owned()),"missing passkeys.{name}");}let session_columns=column_names(&conn,"sessions");assert!(session_columns.contains(&"reauthenticated".to_owned()),"missing sessions.reauthenticated");
        conn.execute("INSERT INTO passkeys(id,user_id,credential_id,credential_json,label,created,last_used,revoked) VALUES('p1','user-1','cred-a','{}','Android',1,0,0)",[]).unwrap();
        let duplicate=conn.execute("INSERT INTO passkeys(id,user_id,credential_id,credential_json,label,created,last_used,revoked) VALUES('p2','user-1','cred-a','{}','Other',2,0,0)",[]);
        assert!(duplicate.is_err(),"credential id must be globally unique");
        apply_schema_migrations(&mut conn).expect("idempotent current");require_current_schema(&conn).expect("current schema");
        assert_eq!(conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=52",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    }

    fn schema52_connection() -> Connection {
        let mut conn=schema51_connection();migrate_51_to_52(&mut conn).expect("schema52");conn
    }

    #[test]
    fn schema52_to_53_adds_content_catalog_and_event_core() {
        let mut conn=schema52_connection();
        migrate_52_to_53(&mut conn).expect("migrate 53");
        assert_eq!(conn.query_row("SELECT max(version) FROM schema_migrations",[],|r|r.get::<_,i64>(0)).unwrap(),53);
        for table in ["content_identities","file_catalog","catalog_directories","catalog_state","core_events"] { let rows:i64=conn.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?",params![table],|r|r.get(0)).unwrap(); assert_eq!(rows,1,"missing {table}"); }
        for name in ["namespace","path","device","inode","size","mtime_ns","ctime_ns","sha256","updated"] { assert!(column_names(&conn,"content_identities").contains(&name.to_owned()),"missing content_identities.{name}"); }
        for name in ["namespace","path","parent","name","name_fold","directory","size","modified_ns","ctime_ns","device","inode","mime","search_text","deleted","updated"] { assert!(column_names(&conn,"file_catalog").contains(&name.to_owned()),"missing file_catalog.{name}"); }
        apply_schema_migrations(&mut conn).expect("idempotent current");require_current_schema(&conn).expect("current schema");
        assert_eq!(conn.query_row("SELECT count(*) FROM schema_migrations WHERE version=53",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    }

    #[test]
    fn schema52_additive_backup_progress_catalog_is_idempotent() {
        let conn=schema52_connection();
        ensure_backup_progress_catalog(&conn).expect("create progress catalog");
        assert_eq!(conn.query_row("SELECT max(version) FROM schema_migrations",[],|r|r.get::<_,i64>(0)).unwrap(),52);
        let columns=column_names(&conn,"backup_run_progress");
        for name in ["run_id","phase","files_done","files_total","bytes_done","bytes_total","started","updated"]{assert!(columns.contains(&name.to_owned()),"missing backup_run_progress.{name}");}
        conn.execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,next_run,created,created_by,repository_id,source_owner_id,deleted) VALUES('progress-schedule','home','/backup',3600,7,1,100,1,'user-1','repo-progress','user-1',0)",[]).unwrap();
        conn.execute("INSERT INTO backup_runs(id,schedule_id,scope,target,state,detail,started,repository_id,snapshot_id,source_owner_id,owner,lease_expires,pruned) VALUES('progress-run','progress-schedule','home','/backup','running','',1,'repo-progress','snap-progress','user-1','worker',999,0)",[]).unwrap();
        conn.execute("INSERT INTO backup_run_progress(run_id,phase,files_done,files_total,bytes_done,bytes_total,started,updated) VALUES('progress-run','uploading',2,4,10,20,1,2)",[]).unwrap();
        let row:(String,i64,i64)=conn.query_row("SELECT phase,files_done,bytes_done FROM backup_run_progress WHERE run_id='progress-run'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();assert_eq!(row,("uploading".to_owned(),2,10));
        ensure_backup_progress_catalog(&conn).expect("idempotent progress catalog");
        require_current_schema(&conn).expect_err("schema52 is intentionally one migration behind current schema53");
        let mut conn=conn;apply_schema_migrations(&mut conn).expect("migrate current");require_current_schema(&conn).expect("schema current");
        assert_eq!(conn.query_row("SELECT max(version) FROM schema_migrations",[],|r|r.get::<_,i64>(0)).unwrap(),53);
    }

    #[test]
    fn schema49_migration_failure_rolls_back_all_ddl() {
        let mut conn=schema48_connection();conn.execute_batch("CREATE INDEX media_assets_content_idx ON media_assets(owner_id);").unwrap();
        let error=apply_schema_migrations(&mut conn).expect_err("migration must fail closed");assert!(error.to_string().contains("media_assets_content_idx"),"unexpected: {error:#}");
        let version:i64=conn.query_row("SELECT max(version) FROM schema_migrations",[],|r|r.get(0)).unwrap();assert_eq!(version,48);
        assert!(!column_names(&conn,"upload_sessions").contains(&"media_sha256".to_owned()),"schema49 ALTER TABLE must roll back");
    }

    #[test]
    fn schema48_migration_failure_rolls_back_all_ddl() {
        let mut conn=schema47_connection();conn.execute_batch("CREATE TABLE sync_changes(seq INTEGER PRIMARY KEY);").unwrap();
        let error=apply_schema_migrations(&mut conn).expect_err("migration must fail closed");assert!(error.to_string().contains("sync_changes"),"unexpected: {error:#}");
        let version:i64=conn.query_row("SELECT max(version) FROM schema_migrations",[],|r|r.get(0)).unwrap();assert_eq!(version,47);
        let rows:i64=conn.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='sync_objects'",[],|r|r.get(0)).unwrap();assert_eq!(rows,0,"sync_objects DDL must roll back");
    }

    #[test]
    fn schema47_migration_failure_rolls_back_all_ddl() {
        let mut conn=schema46_connection();conn.execute_batch("CREATE TABLE backup_prune_jobs(id TEXT PRIMARY KEY);").expect("conflicting table");let error=apply_schema_migrations(&mut conn).expect_err("migration must fail closed");assert!(error.to_string().contains("backup_prune_jobs"),"unexpected migration error: {error:#}");let version:i64=conn.query_row("SELECT max(version) FROM schema_migrations",[],|row|row.get(0)).expect("version");assert_eq!(version,46);assert!(!column_names(&conn,"backup_schedules").contains(&"repository_id".to_owned()),"ALTER TABLE changes must roll back with the transaction");
    }
}
