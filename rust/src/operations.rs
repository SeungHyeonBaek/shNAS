//! Runtime identity, worker progress checks and an authenticated readiness view.
use crate::{auth,config::Config,db};
use anyhow::{bail,Context,Result};
use serde_json::{json,Value};
use std::{fs,io::Write,os::unix::fs::OpenOptionsExt,path::{Path,PathBuf},sync::atomic::{AtomicI64,Ordering},time::Duration};

const ROLES:&[&str]=&["notification-worker","catalog-worker","media-worker","archive-dedup-worker","maintenance","webdav"];
static LAST_TICK:AtomicI64=AtomicI64::new(0);
fn heartbeat_path(role:&str)->Result<PathBuf>{
    if !ROLES.contains(&role){bail!("invalid-healthcheck-role")}
    Ok(std::env::temp_dir().join(format!("shnas-progress-{role}")))
}

/// Invoked by the actual work loop, not by a detached 'always healthy' thread.
pub fn progress(role:&str)->Result<()> {
    let now=auth::now();let previous=LAST_TICK.load(Ordering::Relaxed);
    if now-previous<5{return Ok(())}
    let path=heartbeat_path(role)?;
    let temp=path.with_extension(format!("{}.tmp",uuid::Uuid::new_v4().simple()));
    let mut file=fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?;
    write!(file,"{} {now}",std::process::id())?;
    fs::rename(&temp,&path)?;
    LAST_TICK.store(now,Ordering::Relaxed);
    Ok(())
}

pub fn healthcheck(role:&str)->Result<()> {
    let content=fs::read_to_string(heartbeat_path(role)?)?;
    let mut values=content.split_whitespace();
    let pid=values.next().context("missing-health-pid")?.parse::<u32>()?;
    let at=values.next().context("missing-health-time")?.parse::<i64>()?;
    let max_age=std::env::var("NAS_WORKER_HEALTH_MAX_AGE_SECONDS").ok().and_then(|v|v.parse::<i64>().ok()).unwrap_or(if role=="notification-worker"{300}else{3600}).clamp(30,14_400);
    let age=auth::now()-at;
    if age<0||age>max_age||!Path::new(&format!("/proc/{pid}")).is_dir(){bail!("worker-progress-stale")}
    let db=std::env::var_os("NAS_DB").map(PathBuf::from).unwrap_or_else(||PathBuf::from(std::env::var_os("NAS_ROOT").unwrap_or_else(||"/data".into())).join(".shnas.db"));
    let conn=db::open_readonly(&db)?;
    db::require_current_schema(&conn)?;
    println!("{}",json!({"role":role,"loop_progress_age_seconds":age,"schema":db::SCHEMA_VERSION}));
    Ok(())
}

pub fn quota_check(config:&Config)->Result<Value>{
    let started=std::time::Instant::now();let conn=db::open_readonly(&config.db)?;
    let ids={let mut statement=conn.prepare("SELECT id FROM users WHERE state='active'")?;statement.query_map([],|row|row.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?};
    let mut unavailable=0usize;
    for id in &ids{
        if crate::files::checked_quota_usage(&config.root.join("homes").join(id)).is_err(){unavailable+=1;}
        if crate::files::enforcement_vault_usage(config,id)==u64::MAX{unavailable+=1;}
    }
    let total=crate::files::enforcement_total_usage_with_connection(config,&conn)?;
    Ok(json!({"v":1,"active_user_scopes":ids.len(),"unavailable_scopes":unavailable,"total_accounted_bytes":total,"elapsed_ms":started.elapsed().as_millis()}))
}

pub fn version()->Value {
    json!({"version":env!("CARGO_PKG_VERSION"),"release":"r204-performance","schema":db::SCHEMA_VERSION,
        "sqlite":rusqlite::version(),"source_revision":option_env!("SHNAS_SOURCE_REVISION").unwrap_or("uncommitted-candidate")})
}

pub fn readiness(config:&Config)->Result<Value>{
    let conn=db::open_readonly(&config.db)?;let now=auth::now();let mut warnings=Vec::<String>::new();
    let active:i64=conn.query_row("SELECT count(*) FROM backup_schedules WHERE enabled=1 AND deleted=0",[],|r|r.get(0))?;
    let failed:i64=conn.query_row("SELECT count(*) FROM backup_schedules WHERE enabled=1 AND deleted=0 AND last_state='failed'",[],|r|r.get(0))?;
    let stale:i64=conn.query_row("SELECT count(*) FROM backup_schedules s WHERE enabled=1 AND deleted=0 AND COALESCE((SELECT max(finished) FROM backup_runs r WHERE r.schedule_id=s.id AND r.state='succeeded'),0)<?-max(interval_seconds*2,86400)",[now],|r|r.get(0))?;
    let latest:Option<i64>=conn.query_row("SELECT max(finished) FROM backup_runs WHERE state='succeeded'",[],|r|r.get(0))?;
    if failed>0{warnings.push("backup-failed".into())}if stale>0{warnings.push("backup-recovery-point-stale".into())}
    let notification_failed:i64=conn.query_row("SELECT count(*) FROM notification_events WHERE state='failed' AND updated>?",[now-86400],|r|r.get(0))?;
    let configured_admins:i64=conn.query_row("SELECT count(*) FROM notification_config c JOIN users u ON u.id=c.user_id WHERE c.enabled=1 AND u.role='admin' AND u.state='active'",[],|r|r.get(0))?;
    if active>0&&configured_admins==0{warnings.push("operator-notifications-unconfigured".into())}
    if notification_failed>0{warnings.push("notification-delivery-failed".into())}
    let stale_jobs:i64=conn.query_row("SELECT count(*) FROM core_jobs WHERE (state='running' AND lease_expires<?) OR (state='queued' AND created<?)",rusqlite::params![now,now-3600],|r|r.get(0))?;
    if stale_jobs>0{warnings.push("jobs-not-progressing".into())}
    let mut stat=std::mem::MaybeUninit::<libc::statvfs>::uninit();
    use std::os::unix::ffi::OsStrExt;
    let path=std::ffi::CString::new(config.root.as_os_str().as_bytes())?;
    let disk=if unsafe{libc::statvfs(path.as_ptr(),stat.as_mut_ptr())}==0{
        let s=unsafe{stat.assume_init()};let total=(s.f_blocks as u64).saturating_mul(s.f_frsize as u64);let free=(s.f_bavail as u64).saturating_mul(s.f_frsize as u64);
        let percent=if total==0{100}else{(total-free)*100/total};
        if percent>=80{warnings.push("disk-space-low".into())}
        json!({"total_bytes":total,"available_bytes":free,"used_percent":percent})
    }else{warnings.push("disk-status-unavailable".into());Value::Null};
    Ok(json!({"v":1,"status":if warnings.is_empty(){"ready"}else{"degraded"},"warnings":warnings,"runtime":version(),"checked_at":now,
        "backups":{"active":active,"failed":failed,"stale":stale,"last_success":latest},
        "notifications":{"configured_admins":configured_admins,"failed_last_day":notification_failed},"stale_jobs":stale_jobs,"disk":disk}))
}

// WebDAV is request driven. This pulse checks the async executor; its separate
// HTTP smoke tests verify actual protocol/authentication behavior.
pub fn start_dav_pulse(){tokio::spawn(async{loop{let _=progress("webdav");tokio::time::sleep(Duration::from_secs(5)).await;}});}
