use crate::{config::Config, security};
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

pub const SCHEMA_VERSION: i64 = 46;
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
    if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_FULL_MUTEX)
        .with_context(|| format!("open sqlite {}", path.display()))?;
    conn.busy_timeout(Duration::from_secs(15))?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "secure_delete", "ON")?;
    Ok(conn)
}

pub fn require_current_schema(conn: &Connection) -> Result<()> {
    let exists: i64 = conn.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'", [], |r| r.get(0))?;
    if exists == 0 { bail!("fresh-schema-not-initialized"); }
    let version: i64 = conn.query_row("SELECT COALESCE(MAX(version),0) FROM schema_migrations", [], |r| r.get(0))?;
    if version != SCHEMA_VERSION { bail!("unsupported-schema-version:{version}; expected:{SCHEMA_VERSION}"); }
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
    for version in 1..=SCHEMA_VERSION {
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
    require_current_schema(&conn)?;
    if bootstrap { bootstrap_if_empty(config, &mut conn)?; }
    apply_feature_environment(&mut conn)?;
    private_sqlite_files(&config.db)?;
    Ok(())
}

pub fn ensure_current_schema(config: &Config) -> Result<()> { prepare(config, false) }
pub fn initialize(config: &Config) -> Result<()> { prepare(config, true) }
