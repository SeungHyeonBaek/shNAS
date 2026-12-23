//! Runtime identity, worker progress checks and an authenticated readiness view.
use crate::{auth, config::Config, db};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicI64, Ordering},
    time::Duration,
};

const ROLES: &[&str] =
    &["notification-worker", "catalog-worker", "media-worker", "archive-dedup-worker", "maintenance", "webdav"];
static LAST_TICK: AtomicI64 = AtomicI64::new(0);
fn heartbeat_path(role: &str) -> Result<PathBuf> {
    if !ROLES.contains(&role) {
        bail!("invalid-healthcheck-role")
    }
    Ok(std::env::temp_dir().join(format!("shnas-progress-{role}")))
}

/// Invoked by the actual work loop, not by a detached 'always healthy' thread.
pub fn progress(role: &str) -> Result<()> {
    let now = auth::now();
    let previous = LAST_TICK.load(Ordering::Relaxed);
    if now - previous < 5 {
        return Ok(());
    }
    let path = heartbeat_path(role)?;
    let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?;
    write!(file, "{} {now}", std::process::id())?;
    fs::rename(&temp, &path)?;
    LAST_TICK.store(now, Ordering::Relaxed);
    Ok(())
}

pub fn healthcheck(role: &str) -> Result<()> {
    let content = fs::read_to_string(heartbeat_path(role)?)?;
    let mut values = content.split_whitespace();
    let pid = values.next().context("missing-health-pid")?.parse::<u32>()?;
    let at = values.next().context("missing-health-time")?.parse::<i64>()?;
    let max_age = std::env::var("NAS_WORKER_HEALTH_MAX_AGE_SECONDS")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(if role == "notification-worker" { 300 } else { 3600 })
        .clamp(30, 14_400);
    let age = auth::now() - at;
    if age < 0 || age > max_age || !Path::new(&format!("/proc/{pid}")).is_dir() {
        bail!("worker-progress-stale")
    }
    let db = std::env::var_os("NAS_DB").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("NAS_ROOT").unwrap_or_else(|| "/data".into())).join(".shnas.db")
    });
    let conn = db::open_readonly(&db)?;
    db::require_current_schema(&conn)?;
    println!("{}", json!({"role":role,"loop_progress_age_seconds":age,"schema":db::SCHEMA_VERSION}));
    Ok(())
}

pub fn quota_check(config: &Config) -> Result<Value> {
    let started = std::time::Instant::now();
    let conn = db::open_readonly(&config.db)?;
    let ids = {
        let mut statement = conn.prepare("SELECT id FROM users WHERE state='active'")?;
        statement.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut unavailable = 0usize;
    for id in &ids {
        if crate::files::checked_quota_usage(&config.root.join("homes").join(id)).is_err() {
            unavailable += 1;
        }
        if crate::files::enforcement_vault_usage(config, id) == u64::MAX {
            unavailable += 1;
        }
    }
    let total = crate::files::enforcement_total_usage_with_connection(config, &conn)?;
    Ok(
        json!({"v":1,"active_user_scopes":ids.len(),"unavailable_scopes":unavailable,"total_accounted_bytes":total,"elapsed_ms":started.elapsed().as_millis()}),
    )
}

pub fn version() -> Value {
    // The image names it (see Dockerfile); a binary built by hand may have it compiled in.
    let revision = std::env::var("SHNAS_SOURCE_REVISION")
        .ok()
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 64
                && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
        .unwrap_or_else(|| option_env!("SHNAS_SOURCE_REVISION").unwrap_or("uncommitted-candidate").to_owned());
    json!({"version":env!("CARGO_PKG_VERSION"),"release":env!("CARGO_PKG_VERSION"),"schema":db::SCHEMA_VERSION,
        "sqlite":rusqlite::version(),"source_revision":revision})
}

pub fn readiness(config: &Config) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let now = auth::now();
    let mut warnings = Vec::<String>::new();
    let recovery = crate::recovery_evidence::report(config)?;
    let summary = &recovery["summary"];
    let active = summary["active"].as_i64().unwrap_or(0);
    let failed = summary["failed"].as_i64().unwrap_or(0);
    let stale = summary["stale"].as_i64().unwrap_or(0);
    let unverified = summary["unverified"].as_i64().unwrap_or(0);
    let latest = summary["last_success"].clone();
    if failed > 0 {
        warnings.push("backup-failed".into())
    }
    if stale > 0 {
        warnings.push("backup-recovery-point-stale".into())
    }
    if unverified > 0 {
        warnings.push("backup-restore-not-tested".into())
    }
    // Only the stable error code leaves the server, never provider output.
    let last_error = if failed > 0 {
        use rusqlite::OptionalExtension;
        conn.query_row("SELECT r.detail FROM backup_runs r JOIN backup_schedules s ON s.id=r.schedule_id WHERE r.state='failed' AND s.enabled=1 AND s.deleted=0 AND s.last_state='failed' ORDER BY r.started DESC,r.id DESC LIMIT 1",[],|r|r.get::<_,String>(0)).optional()?
            .and_then(|detail|detail.split(':').next().map(str::to_owned)).filter(|code|!code.is_empty()&&code.len()<=96&&code.bytes().all(|b|b.is_ascii_lowercase()||b==b'-'))
    } else {
        None
    };
    if recovery["truncated"] == true {
        warnings.push("recovery-evidence-incomplete".into())
    }
    let notification_failed: i64 = conn.query_row(
        "SELECT count(*) FROM notification_events WHERE state='failed' AND updated>?",
        [now - 86400],
        |r| r.get(0),
    )?;
    let configured_admins:i64=conn.query_row("SELECT count(*) FROM notification_config c JOIN users u ON u.id=c.user_id WHERE c.enabled=1 AND u.role='admin' AND u.state='active'",[],|r|r.get(0))?;
    if active > 0 && configured_admins == 0 {
        warnings.push("operator-notifications-unconfigured".into())
    }
    if notification_failed > 0 {
        warnings.push("notification-delivery-failed".into())
    }
    let stale_jobs: i64 = conn.query_row(
        "SELECT count(*) FROM core_jobs WHERE (state='running' AND lease_expires<?) OR (state='queued' AND created<?)",
        rusqlite::params![now, now - 3600],
        |r| r.get(0),
    )?;
    if stale_jobs > 0 {
        warnings.push("jobs-not-progressing".into())
    }
    // Name the stuck kinds so the UI can say which worker is missing.
    let stale_job_kinds = {
        let mut statement=conn.prepare("SELECT kind,count(*) FROM core_jobs WHERE (state='running' AND lease_expires<?1) OR (state='queued' AND created<?2) GROUP BY kind ORDER BY kind LIMIT 16")?;
        let rows = statement
            .query_map(rusqlite::params![now, now - 3600], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut map = serde_json::Map::new();
        for (kind, count) in rows {
            map.insert(kind, json!(count));
        }
        Value::Object(map)
    };
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(config.root.as_os_str().as_bytes())?;
    let disk = if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } == 0 {
        let s = unsafe { stat.assume_init() };
        let total = (s.f_blocks as u64).saturating_mul(s.f_frsize as u64);
        let free = (s.f_bavail as u64).saturating_mul(s.f_frsize as u64);
        let percent = if total == 0 { 100 } else { (total - free) * 100 / total };
        if percent >= 80 {
            warnings.push("disk-space-low".into())
        }
        json!({"total_bytes":total,"available_bytes":free,"used_percent":percent})
    } else {
        warnings.push("disk-status-unavailable".into());
        Value::Null
    };
    Ok(
        json!({"v":1,"status":if warnings.is_empty(){"ready"}else{"degraded"},"warnings":warnings,"runtime":version(),"checked_at":now,
        "backups":{"active":active,"failed":failed,"stale":stale,"last_success":latest,"last_error":last_error,"unverified":unverified},
        "notifications":{"configured_admins":configured_admins,"failed_last_day":notification_failed},"stale_jobs":stale_jobs,"stale_job_kinds":stale_job_kinds,"disk":disk}),
    )
}

// WebDAV is request driven. This pulse checks the async executor; its separate
// HTTP smoke tests verify actual protocol/authentication behavior.
pub fn start_dav_pulse() {
    tokio::spawn(async {
        loop {
            let _ = progress("webdav");
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
}
