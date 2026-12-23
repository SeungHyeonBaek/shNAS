use crate::{config::Config, db, maintenance};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const STATE_DIR: &str = ".recovery";
const MARKER: &str = "emergency-read-only.json";
const MAX_MARKER_BYTES: u64 = 4096;
/// The last complete check of the database, with the file it was made on.
struct DbCheck {
    path: PathBuf,
    file: (u64, u64),
    at: Instant,
    took: Duration,
    ok: bool,
    value: Value,
    running: bool,
}
type LastCheck = Mutex<Option<DbCheck>>;
static DB_CHECK: LastCheck = Mutex::new(None);
const FULL_CHECK_EVERY: Duration = Duration::from_secs(3600);

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}
fn state_dir(root: &Path) -> PathBuf {
    root.join(STATE_DIR)
}
fn marker_path(root: &Path) -> PathBuf {
    state_dir(root).join(MARKER)
}
fn fsync_dir(path: &Path) -> Result<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}
fn inherit_root_owner(root: &Path, path: &Path) -> Result<()> {
    let root_meta = fs::symlink_metadata(root)?;
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        bail!("invalid-recovery-state-owner")
    }
    if meta.uid() == root_meta.uid() && meta.gid() == root_meta.gid() {
        return Ok(());
    }
    if unsafe { libc::geteuid() } != 0 {
        bail!("invalid-recovery-state-owner")
    }
    let raw = CString::new(path.as_os_str().as_bytes()).context("invalid-recovery-state-owner")?;
    if unsafe { libc::chown(raw.as_ptr(), root_meta.uid(), root_meta.gid()) } != 0 {
        return Err(std::io::Error::last_os_error()).context("chown recovery state");
    }
    let current = fs::symlink_metadata(path)?;
    if current.uid() != root_meta.uid() || current.gid() != root_meta.gid() {
        bail!("invalid-recovery-state-owner")
    }
    Ok(())
}

fn ensure_state_dir(root: &Path) -> Result<PathBuf> {
    let dir = state_dir(root);
    fs::create_dir_all(&dir)?;
    let meta = fs::symlink_metadata(&dir)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        bail!("invalid-recovery-state-dir")
    }
    inherit_root_owner(root, &dir)?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

fn filesystem_read_only(root: &Path) -> Result<bool> {
    let raw = CString::new(root.as_os_str().as_bytes()).context("invalid-recovery-root")?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(raw.as_ptr(), &mut stat) } != 0 {
        return Err(std::io::Error::last_os_error()).context("statvfs recovery root");
    }
    Ok((stat.f_flag as libc::c_ulong & libc::ST_RDONLY as libc::c_ulong) != 0)
}

fn read_marker(root: &Path) -> Result<Option<Value>> {
    let path = marker_path(root);
    let meta = match fs::symlink_metadata(&path) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_MARKER_BYTES {
        bail!("invalid-recovery-marker")
    }
    let mut raw = Vec::new();
    File::open(&path)?.take(MAX_MARKER_BYTES + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_MARKER_BYTES {
        bail!("invalid-recovery-marker")
    }
    let value: Value = serde_json::from_slice(&raw).map_err(|_| anyhow::anyhow!("invalid-recovery-marker"))?;
    let obj = value.as_object().ok_or_else(|| anyhow::anyhow!("invalid-recovery-marker"))?;
    if obj.len() != 5 || value["v"].as_i64() != Some(1) || value["read_only"].as_bool() != Some(true) {
        bail!("invalid-recovery-marker")
    }
    let source = value["source"].as_str().unwrap_or("");
    let reason = value["reason"].as_str().unwrap_or("");
    if source.is_empty()
        || source.len() > 64
        || reason.is_empty()
        || reason.len() > 128
        || !source.is_ascii()
        || !reason.is_ascii()
    {
        bail!("invalid-recovery-marker")
    }
    Ok(Some(value))
}

fn valid_label(v: &str, max: usize) -> bool {
    !v.is_empty()
        && v.len() <= max
        && v.is_ascii()
        && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

fn write_marker(root: &Path, source: &str, reason: &str) -> Result<Value> {
    if !valid_label(source, 64) || !valid_label(reason, 128) {
        bail!("invalid-recovery-marker")
    }
    let dir = ensure_state_dir(root)?;
    let path = marker_path(root);
    let value = json!({"v":1,"read_only":true,"source":source,"reason":reason,"updated":now()});
    let tmp = dir.join(format!(".{MARKER}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)?;
    f.write_all(&serde_json::to_vec(&value)?)?;
    f.sync_all()?;
    drop(f);
    inherit_root_owner(root, &tmp)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    fs::rename(&tmp, &path)?;
    fsync_dir(&dir)?;
    Ok(value)
}

fn clear_marker(root: &Path) -> Result<bool> {
    let path = marker_path(root);
    let meta = match fs::symlink_metadata(&path) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        bail!("invalid-recovery-marker")
    }
    fs::remove_file(&path)?;
    if let Some(parent) = path.parent() {
        fsync_dir(parent)?
    }
    Ok(true)
}

fn quick_check(path: &Path) -> Result<Vec<String>> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_FULL_MUTEX)
        .with_context(|| format!("open sqlite readonly {}", path.display()))?;
    conn.busy_timeout(std::time::Duration::from_secs(15))?;
    let mut stmt = conn.prepare("PRAGMA quick_check(20)")?;
    Ok(stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)
}
#[cfg(test)]
fn quick_ok(path: &Path) -> Result<bool> {
    let rows = quick_check(path)?;
    Ok(rows.len() == 1 && rows[0].eq_ignore_ascii_case("ok"))
}
fn db_file(path: &Path) -> (u64, u64) {
    fs::metadata(path).map(|meta| (meta.dev(), meta.ino())).unwrap_or_default()
}
fn full_check(path: &Path) -> DbCheck {
    let (started, file) = (Instant::now(), db_file(path));
    let rows = quick_check(path);
    let ok = rows.as_ref().is_ok_and(|values| values.len() == 1 && values[0].eq_ignore_ascii_case("ok"));
    let value = if ok { json!("ok") } else { rows.map(Value::from).unwrap_or_else(|_| json!("unavailable")) };
    DbCheck { path: path.to_path_buf(), file, at: Instant::now(), took: started.elapsed(), ok, value, running: false }
}
/// Check now and let the next status calls use the result.
fn check_db_now(last: &LastCheck, path: &Path) -> bool {
    let done = full_check(path);
    let ok = done.ok;
    *last.lock().unwrap_or_else(|error| error.into_inner()) = Some(done);
    ok
}
fn readable(path: &Path) -> Result<()> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_FULL_MUTEX)?;
    conn.busy_timeout(Duration::from_secs(15))?;
    conn.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get::<_, i64>(0))?;
    Ok(())
}
/// A complete check reads the whole database, and anyone may ask for the health of the server.
/// So each call only proves that the database can be read, and the complete check is repeated
/// in the background: once an hour, less often when it takes long. A bad result or another
/// file in its place is checked again right away.
fn status_db_state(last: &'static LastCheck, path: &Path, every: Duration) -> (bool, Value) {
    let retry = Duration::from_millis(
        std::env::var("NAS_HEALTH_DB_CHECK_TTL_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(1000)
            .clamp(100, 10_000),
    );
    // Whoever finds nothing usable checks while holding the lock, so others wait instead of checking too.
    let mut guard = last.lock().unwrap_or_else(|error| error.into_inner());
    let usable = guard
        .as_ref()
        .is_some_and(|done| done.path == path && done.file == db_file(path) && (done.ok || done.at.elapsed() < retry));
    if !usable {
        *guard = Some(full_check(path));
    }
    let done = guard.as_mut().expect("just checked");
    if !done.ok {
        return (false, done.value.clone());
    }
    if !done.running && done.at.elapsed() >= every.max(done.took.saturating_mul(200)) {
        let path = path.to_path_buf();
        done.running = std::thread::Builder::new()
            .name("shnas-db-check".into())
            .spawn(move || {
                if !check_db_now(last, &path) {
                    eprintln!("database-check-failed")
                }
            })
            .is_ok();
    }
    drop(guard);
    if readable(path).is_err() {
        return (false, json!("unavailable"));
    }
    (true, json!("ok"))
}

pub fn is_read_only(config: &Config) -> bool {
    if filesystem_read_only(&config.root).unwrap_or(true) {
        return true;
    }
    match read_marker(&config.root) {
        Ok(None) => false,
        Ok(Some(_)) | Err(_) => true,
    }
}

pub fn require_writable(config: &Config) -> Result<()> {
    if is_read_only(config) {
        bail!("emergency-read-only")
    }
    Ok(())
}

pub fn needs_external_quiesce(config: &Config) -> bool {
    if filesystem_read_only(&config.root).unwrap_or(true) {
        return true;
    }
    match read_marker(&config.root) {
        Ok(Some(v)) => v["source"].as_str() != Some("shutdown-clean"),
        Ok(None) => false,
        Err(_) => true,
    }
}

pub fn activate(config: &Config, source: &str, reason: &str) -> Result<Value> {
    write_marker(&config.root, source, reason)
}

pub fn clear_if_safe(config: &Config) -> Result<Value> {
    if filesystem_read_only(&config.root)? {
        bail!("filesystem-read-only")
    }
    if !check_db_now(&DB_CHECK, &config.db) {
        bail!("sqlite-integrity-failed")
    }
    let cleared = clear_marker(&config.root)?;
    Ok(json!({"v":1,"read_only":false,"cleared":cleared,"db_quick_check":"ok"}))
}

pub fn status(config: &Config) -> Value {
    let fs_ro = filesystem_read_only(&config.root).unwrap_or(true);
    let (marker, marker_invalid) = match read_marker(&config.root) {
        Ok(v) => (v, false),
        Err(_) => (
            Some(
                json!({"v":1,"read_only":true,"source":"invalid-marker","reason":"invalid-recovery-marker","updated":Value::Null}),
            ),
            true,
        ),
    };
    let (db_ok, db_quick_check) = status_db_state(&DB_CHECK, &config.db, FULL_CHECK_EVERY);
    let read_only = fs_ro || marker.is_some() || marker_invalid || !db_ok;
    json!({"v":1,"read_only":read_only,"filesystem_read_only":fs_ro,"db_quick_check":db_quick_check,"marker":marker})
}

pub fn boot_check(config: &Config) -> Result<Value> {
    let fs_ro = filesystem_read_only(&config.root)?;
    if fs_ro {
        return Ok(status(config));
    }
    if !check_db_now(&DB_CHECK, &config.db) {
        let _ = write_marker(&config.root, "boot-health", "sqlite-integrity-failed");
        return Ok(status(config));
    }
    if let Ok(Some(marker)) = read_marker(&config.root) {
        if marker["source"].as_str() == Some("shutdown-clean") {
            let _ = clear_marker(&config.root)?;
        }
    }
    Ok(status(config))
}

fn sync_file(path: &Path) -> Result<()> {
    match OpenOptions::new().read(true).open(path) {
        Ok(f) => {
            f.sync_all()?;
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub fn quiesce_for_shutdown(config: &Config, reason: &str) -> Result<Value> {
    if !valid_label(reason, 128) {
        bail!("invalid-shutdown-reason")
    }
    require_writable(config)?;
    let mut guard = maintenance::Guard::acquire(&config.root, "shutdown-coordinator")?;
    let conn = db::open(&config.db)?;
    let checkpoint: (i64, i64, i64) =
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    drop(conn);
    if !check_db_now(&DB_CHECK, &config.db) {
        bail!("sqlite-integrity-failed")
    }
    sync_file(&config.db)?;
    sync_file(&PathBuf::from(format!("{}-wal", config.db.display())))?;
    sync_file(&PathBuf::from(format!("{}-shm", config.db.display())))?;
    if let Some(parent) = config.db.parent() {
        fsync_dir(parent)?
    }
    let marker = write_marker(&config.root, "shutdown-clean", reason)?;
    guard.renew()?;
    let proof = guard.leave_quiesced()?;
    Ok(
        json!({"v":1,"state":"quiesced","reason":reason,"checkpoint":{"busy":checkpoint.0,"log":checkpoint.1,"checkpointed":checkpoint.2},"marker":marker,"maintenance_proof":proof}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::{IpAddr, Ipv4Addr},
        sync::Arc,
    };
    use tempfile::tempdir;
    fn cfg(root: &Path, db: PathBuf) -> Config {
        Config {
            root: root.to_path_buf(),
            db,
            static_root: root.join("web"),
            host: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            secret: Arc::new(b"test-secret-not-production".to_vec()),
            session_ttl: 3600,
            device_ttl: 86400,
            max_upload: 1024,
            default_quota_admin: 1024,
            default_quota_user: 1024,
            total_quota_bytes: 4096,
            trusted_proxies: Arc::new(vec![]),
            bootstrap_token: Arc::new(String::new()),
            totp_keyring: Arc::new(String::new()),
            totp_active_version: 1,
            password_max_age: 0,
            trash_ttl_days: 30,
            version_keep: 10,
            version_ttl_days: 90,
            shared_ttl_max: 86400,
            shared_ttl_default: 1800,
            upload_publish_attempts: 4,
            upload_public_base: Arc::new(String::new()),
            share_unlock_ttl: 1800,
            share_rate_limit: 5,
            share_failed_max_keys: 100,
            oidc: None,
            ldap: None,
        }
    }
    #[test]
    fn marker_is_private_and_fail_closed() {
        let t = tempdir().unwrap();
        let root = t.path();
        let v = write_marker(root, "manual", "test").unwrap();
        assert_eq!(v["read_only"], true);
        let p = marker_path(root);
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(read_marker(root).unwrap().is_some());
        fs::write(&p, b"{}").unwrap();
        assert!(read_marker(root).is_err());
    }
    #[test]
    fn recovery_state_inherits_data_root_owner() {
        let t = tempdir().unwrap();
        let root = t.path();
        if unsafe { libc::geteuid() } == 0 {
            let raw = CString::new(root.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::chown(raw.as_ptr(), 1000, 1000) }, 0);
        }
        write_marker(root, "manual", "owner-test").unwrap();
        let root_meta = fs::symlink_metadata(root).unwrap();
        let dir_meta = fs::symlink_metadata(state_dir(root)).unwrap();
        let marker_meta = fs::symlink_metadata(marker_path(root)).unwrap();
        assert_eq!((dir_meta.uid(), dir_meta.gid()), (root_meta.uid(), root_meta.gid()));
        assert_eq!((marker_meta.uid(), marker_meta.gid()), (root_meta.uid(), root_meta.gid()));
        assert_eq!(dir_meta.permissions().mode() & 0o777, 0o700);
        assert_eq!(marker_meta.permissions().mode() & 0o777, 0o600);
    }
    #[test]
    fn quick_check_and_safe_clear() {
        let t = tempdir().unwrap();
        let db = t.path().join("state.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute("CREATE TABLE t(v INTEGER)", []).unwrap();
        drop(conn);
        assert!(quick_ok(&db).unwrap());
        write_marker(t.path(), "manual", "repair-test").unwrap();
        assert!(clear_marker(t.path()).unwrap());
        assert!(read_marker(t.path()).unwrap().is_none());
    }
    #[test]
    fn status_repeats_the_complete_check_rarely_and_notices_a_lost_or_replaced_database() {
        static LAST: LastCheck = Mutex::new(None);
        let hour = FULL_CHECK_EVERY;
        let t = tempdir().unwrap();
        let db = t.path().join("state.db");
        let make = |path: &Path| {
            let c = Connection::open(path).unwrap();
            c.execute("CREATE TABLE t(v INTEGER)", []).unwrap();
        };
        make(&db);
        let checked = || LAST.lock().unwrap().as_ref().unwrap().at;
        assert_eq!(status_db_state(&LAST, &db, hour), (true, json!("ok")));
        let first = checked();
        assert!(status_db_state(&LAST, &db, hour).0);
        assert_eq!(checked(), first, "a second call must not read everything again");
        LAST.lock().unwrap().as_mut().unwrap().took = Duration::ZERO;
        assert!(status_db_state(&LAST, &db, Duration::ZERO).0);
        for _ in 0..200 {
            if checked() != first {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_ne!(checked(), first, "an old check is repeated in the background");
        let other = t.path().join("other.db");
        fs::write(&other, b"broken-sqlite").unwrap();
        fs::rename(&other, &db).unwrap();
        assert!(!status_db_state(&LAST, &db, hour).0, "a replaced file is checked at once");
        fs::remove_file(&db).unwrap();
        assert!(!status_db_state(&LAST, &db, hour).0);
        make(&db);
        std::thread::sleep(Duration::from_millis(1100));
        assert!(status_db_state(&LAST, &db, hour).0, "a repaired database is noticed soon");
    }
    #[test]
    fn corrupt_db_never_reports_ok() {
        let t = tempdir().unwrap();
        let db = t.path().join("bad.db");
        fs::write(&db, b"not-a-sqlite-database").unwrap();
        assert!(quick_ok(&db).is_err());
    }
    #[test]
    fn write_gate_tracks_manual_marker() {
        let t = tempdir().unwrap();
        let db = t.path().join("state.db");
        let c = Connection::open(&db).unwrap();
        c.execute("CREATE TABLE t(v INTEGER)", []).unwrap();
        drop(c);
        let config = cfg(t.path(), db);
        assert!(require_writable(&config).is_ok());
        activate(&config, "manual", "test").unwrap();
        assert!(require_writable(&config).is_err());
        clear_if_safe(&config).unwrap();
        assert!(require_writable(&config).is_ok());
    }
    #[test]
    fn manual_marker_survives_healthy_boot() {
        let t = tempdir().unwrap();
        let db = t.path().join("state.db");
        let c = Connection::open(&db).unwrap();
        c.execute("CREATE TABLE t(v INTEGER)", []).unwrap();
        drop(c);
        let config = cfg(t.path(), db);
        activate(&config, "manual", "test").unwrap();
        let st = boot_check(&config).unwrap();
        assert_eq!(st["read_only"], true);
        assert!(read_marker(t.path()).unwrap().is_some());
    }
    #[test]
    fn clean_shutdown_marker_clears_on_healthy_boot() {
        let t = tempdir().unwrap();
        let db = t.path().join("state.db");
        let c = Connection::open(&db).unwrap();
        c.execute("CREATE TABLE t(v INTEGER)", []).unwrap();
        drop(c);
        let config = cfg(t.path(), db);
        write_marker(t.path(), "shutdown-clean", "ups-low-battery").unwrap();
        let st = boot_check(&config).unwrap();
        assert_eq!(st["read_only"], false);
        assert!(read_marker(t.path()).unwrap().is_none());
    }
    #[test]
    fn corrupt_boot_sets_fail_closed_marker() {
        let t = tempdir().unwrap();
        let db = t.path().join("state.db");
        fs::write(&db, b"broken-sqlite").unwrap();
        let config = cfg(t.path(), db);
        let st = boot_check(&config).unwrap();
        assert_eq!(st["read_only"], true);
        let m = read_marker(t.path()).unwrap().unwrap();
        assert_eq!(m["source"], "boot-health");
        assert_eq!(m["reason"], "sqlite-integrity-failed");
    }
}
