use crate::{auth, config::Config, db, perf, security};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    time::Duration,
};

/// Schema 76. Fairness is per job kind and tenant, so an unrelated queue cannot
/// reset another queue's dispatch position. The index selects a tenant first;
/// it never sorts/deserializes every pending payload while claiming one job.
pub fn migrate_scheduler(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    tx.execute_batch(r#"
        ALTER TABLE core_jobs ADD COLUMN tenant_key TEXT NOT NULL DEFAULT 'system';
        UPDATE core_jobs SET tenant_key=CASE
          WHEN submitter_id IS NOT NULL AND submitter_id<>'' THEN 'user:'||submitter_id
          WHEN json_valid(payload) THEN CASE WHEN json_type(payload,'$.namespace')='text' THEN 'namespace:'||json_extract(payload,'$.namespace') ELSE 'system' END
          ELSE 'system' END;
        CREATE TABLE core_job_dispatch(kind TEXT NOT NULL,tenant_key TEXT NOT NULL,last_served INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(kind,tenant_key));
        INSERT INTO core_job_dispatch(kind,tenant_key) SELECT DISTINCT kind,tenant_key FROM core_jobs;
        CREATE INDEX core_job_dispatch_turn_idx ON core_job_dispatch(kind,last_served,tenant_key);
        CREATE TABLE core_job_dispatch_clock(singleton INTEGER PRIMARY KEY CHECK(singleton=1),sequence INTEGER NOT NULL DEFAULT 0);
        INSERT INTO core_job_dispatch_clock(singleton,sequence) VALUES(1,0);
        CREATE INDEX core_jobs_tenant_ready_idx ON core_jobs(kind,tenant_key,state,created,id,retry_at);
        CREATE TRIGGER core_jobs_tenant_insert AFTER INSERT ON core_jobs BEGIN
          UPDATE core_jobs SET tenant_key=CASE
            WHEN NEW.submitter_id IS NOT NULL AND NEW.submitter_id<>'' THEN 'user:'||NEW.submitter_id
            WHEN json_valid(NEW.payload) THEN CASE WHEN json_type(NEW.payload,'$.namespace')='text' THEN 'namespace:'||json_extract(NEW.payload,'$.namespace') ELSE 'system' END
            ELSE 'system' END WHERE id=NEW.id;
          INSERT OR IGNORE INTO core_job_dispatch(kind,tenant_key) SELECT kind,tenant_key FROM core_jobs WHERE id=NEW.id;
        END;
        CREATE TRIGGER core_jobs_tenant_update AFTER UPDATE OF kind,submitter_id,payload ON core_jobs BEGIN
          UPDATE core_jobs SET tenant_key=CASE
            WHEN NEW.submitter_id IS NOT NULL AND NEW.submitter_id<>'' THEN 'user:'||NEW.submitter_id
            WHEN json_valid(NEW.payload) THEN CASE WHEN json_type(NEW.payload,'$.namespace')='text' THEN 'namespace:'||json_extract(NEW.payload,'$.namespace') ELSE 'system' END
            ELSE 'system' END WHERE id=NEW.id;
          INSERT OR IGNORE INTO core_job_dispatch(kind,tenant_key) SELECT kind,tenant_key FROM core_jobs WHERE id=NEW.id;
        END;
    "#)?;
    crate::resource_limits::migrate_work_budget(tx)?;
    Ok(())
}

fn signal_path(db: &Path) -> PathBuf {
    let mut path = db.as_os_str().to_os_string();
    path.push(".work-wake");
    PathBuf::from(path)
}

fn signal_file(db: &Path) -> io::Result<File> {
    let path = signal_path(db);
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(&path)?;
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    let owner = fs::symlink_metadata(db)?;
    if metadata.uid() != owner.uid() {
        if unsafe { libc::geteuid() } != 0 || metadata.uid() != 0 {
            return Err(io::Error::from_raw_os_error(libc::EPERM));
        }
        if unsafe { libc::fchown(file.as_raw_fd(), owner.uid(), owner.gid()) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

/// A wake is a non-durable hint. Call only after committing queue changes. Lost
/// hints, an unavailable inotify backend and old producers are covered by poll.
pub fn wake(config: &Config) {
    if let Ok(mut file) = signal_file(&config.db) {
        let _ = file.write_all(&[1]);
    }
}

pub fn fallback_poll() -> Duration {
    Duration::from_millis(
        std::env::var("NAS_WORKER_FALLBACK_POLL_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(500)
            .clamp(50, 1000),
    )
}

/// Register before checking the queue, then await only when that check found no
/// work. A commit between the check and wait remains readable on this FD.
pub struct WakeListener {
    #[cfg(target_os = "linux")]
    fd: Option<tokio::io::unix::AsyncFd<OwnedFd>>,
}

impl WakeListener {
    pub fn new(config: &Config) -> Self {
        #[cfg(target_os = "linux")]
        {
            let fd = (|| -> io::Result<_> {
                let _marker = signal_file(&config.db)?;
                let name = CString::new(signal_path(&config.db).as_os_str().as_bytes())
                    .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
                let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
                if raw < 0 {
                    return Err(io::Error::last_os_error());
                }
                let owned = unsafe { OwnedFd::from_raw_fd(raw) };
                if unsafe {
                    libc::inotify_add_watch(
                        owned.as_raw_fd(),
                        name.as_ptr(),
                        libc::IN_MODIFY | libc::IN_ATTRIB | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF,
                    )
                } < 0
                {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: `owned` holds the descriptor open for as long as the AsyncFd lives.
                unsafe { tokio::io::unix::AsyncFd::register(owned) }.map_err(io::Error::from)
            })()
            .ok();
            Self { fd }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = config;
            Self {}
        }
    }

    pub async fn wait(&mut self, maximum: Duration) {
        let wait = maximum.min(fallback_poll());
        #[cfg(target_os = "linux")]
        if let Some(fd) = &self.fd {
            let result = tokio::time::timeout(wait, async {
                loop {
                    let mut ready = fd.readable().await?;
                    match ready.try_io(|fd| {
                        let mut bytes = [0u8; 4096];
                        let n = unsafe { libc::read(fd.as_raw_fd(), bytes.as_mut_ptr().cast(), bytes.len()) };
                        if n < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
                    }) {
                        Ok(value) => return value,
                        Err(_) => continue,
                    }
                }
            })
            .await;
            if matches!(result, Ok(Err(_))) {
                self.fd = None;
            }
            return;
        }
        tokio::time::sleep(wait).await;
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: String,
    pub payload: Value,
    pub fence: i64,
}

/// Queue a job inside a transaction the caller already owns.
///
/// Callers that are already writing rows for the same logical change can fold
/// the job row into that write instead of paying a second commit, which under
/// WAL is a second fsync. Returns whether a new row was actually inserted so
/// the caller can keep the enqueue counter accurate after it commits.
pub fn enqueue_in(
    tx: &rusqlite::Transaction<'_>,
    kind: &str,
    dedupe_key: Option<&str>,
    payload: &Value,
    max_attempts: i64,
) -> Result<bool> {
    let now = auth::now();
    if let Some(key) = dedupe_key {
        if tx.query_row(
            "SELECT id FROM core_jobs WHERE kind=? AND dedupe_key=? AND state IN ('queued','running') ORDER BY created LIMIT 1",
            params![kind,key],|r|r.get::<_,String>(0),
        ).optional()?.is_some() { return Ok(false); }
    }
    let id = security::random_token(20);
    tx.execute(
        "INSERT INTO core_jobs(id,kind,dedupe_key,submitter_id,payload,result,state,owner,lease_expires,lease_fence,attempts,max_attempts,retry_at,last_error,created,updated)
         VALUES(?,?,?,NULL,?,NULL,'queued',NULL,0,0,0,?,0,NULL,?,?)",
        params![id,kind,dedupe_key,serde_json::to_string(payload)?,max_attempts.clamp(1,32),now,now],
    )?;
    Ok(true)
}

pub fn enqueue(
    config: &Config,
    kind: &str,
    dedupe_key: Option<&str>,
    payload: &Value,
    max_attempts: i64,
) -> Result<String> {
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if let Some(key) = dedupe_key {
        if let Some(existing)=tx.query_row(
            "SELECT id FROM core_jobs WHERE kind=? AND dedupe_key=? AND state IN ('queued','running') ORDER BY created LIMIT 1",
            params![kind,key],|r|r.get::<_,String>(0),
        ).optional()? { tx.commit()?; return Ok(existing); }
    }
    let id = security::random_token(20);
    tx.execute(
        "INSERT INTO core_jobs(id,kind,dedupe_key,submitter_id,payload,result,state,owner,lease_expires,lease_fence,attempts,max_attempts,retry_at,last_error,created,updated)
         VALUES(?,?,?,NULL,?,NULL,'queued',NULL,0,0,0,?,0,NULL,?,?)",
        params![id,kind,dedupe_key,serde_json::to_string(payload)?,max_attempts.clamp(1,32),now,now],
    )?;
    tx.commit()?;
    perf::job_enqueued();
    wake(config);
    Ok(id)
}

pub fn recover(config: &Config) -> Result<usize> {
    let now = auth::now();
    let conn = db::open(&config.db)?;
    let changed=conn.execute(
        "UPDATE core_jobs SET state=CASE WHEN attempts>=max_attempts THEN 'failed' ELSE 'queued' END,
         owner=NULL,lease_expires=0,retry_at=CASE WHEN attempts>=max_attempts THEN 0 ELSE ? END,
         last_error=CASE WHEN attempts>=max_attempts THEN COALESCE(last_error,'lease-expired') ELSE last_error END,updated=?
         WHERE state='running' AND lease_expires<=?",
        params![now+5,now,now],
    )?;
    if changed > 0 {
        perf::job_recovered(changed as u64);
        wake(config);
    }
    Ok(changed)
}

pub fn claim(config: &Config, kind: &str, owner: &str, lease_seconds: i64) -> Result<Option<Job>> {
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let tenant=tx.query_row(
        "SELECT d.tenant_key FROM core_job_dispatch d WHERE d.kind=? AND EXISTS(SELECT 1 FROM core_jobs j WHERE j.kind=d.kind AND j.tenant_key=d.tenant_key AND j.state='queued' AND j.retry_at<=? AND j.attempts<j.max_attempts) ORDER BY d.last_served,d.tenant_key LIMIT 1",
        params![kind,now],|r|r.get::<_,String>(0),
    ).optional()?;
    let Some(tenant) = tenant else {
        tx.commit()?;
        return Ok(None);
    };
    let row=tx.query_row(
        "SELECT id,payload,lease_fence FROM core_jobs WHERE kind=? AND tenant_key=? AND state='queued' AND retry_at<=? AND attempts<max_attempts ORDER BY created,id LIMIT 1",
        params![kind,tenant,now],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?)),
    ).optional()?;
    let Some((id, payload, fence0)) = row else {
        tx.commit()?;
        return Ok(None);
    };
    let Some(fence) = fence0.checked_add(1) else {
        tx.execute("UPDATE core_jobs SET state='failed',last_error='job-fence-exhausted',updated=? WHERE id=? AND state='queued'",params![now,id])?;
        tx.commit()?;
        anyhow::bail!("job-fence-exhausted");
    };
    let payload = match serde_json::from_str(&payload) {
        Ok(value) => value,
        Err(_) => {
            tx.execute("UPDATE core_jobs SET state='failed',last_error='invalid-core-job-payload',updated=? WHERE id=? AND state='queued'",params![now,id])?;
            tx.commit()?;
            anyhow::bail!("invalid-core-job-payload");
        }
    };
    let changed = tx.execute(
        "UPDATE core_jobs SET state='running',owner=?,lease_expires=?,lease_fence=?,attempts=attempts+1,updated=?
         WHERE id=? AND state='queued' AND lease_fence=?",
        params![owner, now + lease_seconds.clamp(10, 86_400), fence, now, id, fence0],
    )?;
    if changed == 1 {
        // Preserve order if a restored/imported DB has an exhausted clock.
        // Silent saturation would give alphabetically first tenants every turn.
        let sequence: i64 =
            tx.query_row("SELECT sequence FROM core_job_dispatch_clock WHERE singleton=1", [], |row| row.get(0))?;
        if sequence == i64::MAX {
            tx.execute_batch("WITH ranked AS MATERIALIZED (SELECT kind,tenant_key,dense_rank() OVER (ORDER BY last_served)-1 AS position FROM core_job_dispatch) UPDATE core_job_dispatch SET last_served=(SELECT position FROM ranked WHERE ranked.kind=core_job_dispatch.kind AND ranked.tenant_key=core_job_dispatch.tenant_key); UPDATE core_job_dispatch_clock SET sequence=COALESCE((SELECT max(last_served) FROM core_job_dispatch),0) WHERE singleton=1;")?;
        }
        tx.execute(
            "UPDATE core_job_dispatch_clock SET sequence=sequence+1 WHERE singleton=1 AND sequence<9223372036854775807",
            [],
        )?;
        tx.execute("UPDATE core_job_dispatch SET last_served=(SELECT sequence FROM core_job_dispatch_clock WHERE singleton=1) WHERE kind=? AND tenant_key=?",params![kind,tenant])?;
    }
    tx.commit()?;
    if changed != 1 {
        return Ok(None);
    }
    perf::job_claimed();
    Ok(Some(Job { id, payload, fence }))
}

pub fn heartbeat(config: &Config, job: &Job, owner: &str, lease_seconds: i64) -> Result<bool> {
    let now = auth::now();
    let conn = db::open(&config.db)?;
    Ok(conn.execute("UPDATE core_jobs SET lease_expires=?,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![now+lease_seconds.clamp(10,86_400),now,job.id,owner,job.fence,now])?==1)
}

pub fn succeed_with_result(config: &Config, job: &Job, owner: &str, result: Option<&Value>) -> Result<bool> {
    let now = auth::now();
    let conn = db::open(&config.db)?;
    let text = result.map(serde_json::to_string).transpose()?;
    let changed=conn.execute("UPDATE core_jobs SET state='succeeded',result=?,owner=NULL,lease_expires=0,retry_at=0,last_error=NULL,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![text,now,job.id,owner,job.fence,now])?==1;
    if changed {
        perf::job_succeeded()
    }
    Ok(changed)
}
#[cfg(test)]
pub fn succeed(config: &Config, job: &Job, owner: &str) -> Result<bool> {
    succeed_with_result(config, job, owner, None)
}

pub fn fail_with_result(
    config: &Config,
    job: &Job,
    owner: &str,
    error: &str,
    terminal_result: Option<&Value>,
) -> Result<String> {
    let now = auth::now();
    let conn = db::open(&config.db)?;
    let row=conn.query_row("SELECT attempts,max_attempts FROM core_jobs WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![job.id,owner,job.fence,now],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional()?;
    let Some((attempts, max_attempts)) = row else { return Ok("lost".into()) };
    let exhausted = attempts >= max_attempts;
    let state = if exhausted { "failed" } else { "queued" };
    let shift = ((attempts - 1).max(0) as u32).min(10);
    let delay = (5i64.saturating_mul(1i64 << shift)).min(3600);
    let safe = error.chars().take(256).collect::<String>();
    let result = if exhausted { terminal_result.map(serde_json::to_string).transpose()? } else { None };
    let changed=conn.execute("UPDATE core_jobs SET state=?,result=?,owner=NULL,lease_expires=0,retry_at=?,last_error=?,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![state,result,if exhausted{0}else{now+delay},safe,now,job.id,owner,job.fence,now])?;
    if changed != 0 {
        perf::job_failed(exhausted);
        if !exhausted {
            wake(config);
        }
    }
    Ok(if changed == 0 { "lost".into() } else { state.into() })
}
pub fn fail(config: &Config, job: &Job, owner: &str, error: &str) -> Result<String> {
    fail_with_result(config, job, owner, error, None)
}

pub fn prune(config: &Config) -> Result<usize> {
    let conn = db::open(&config.db)?;
    let now = auth::now();
    // The reason why something failed is looked for later than the news that it worked.
    Ok(conn.execute(
        "DELETE FROM core_jobs WHERE (state IN ('succeeded','cancelled') AND updated<?) OR (state='failed' AND updated<?)",
        params![now - 7 * 86_400, now - 30 * 86_400],
    )?)
}

pub fn snapshot(config: &Config) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let mut statement =
        conn.prepare("SELECT kind,state,count(*) FROM core_jobs GROUP BY kind,state ORDER BY kind,state")?;
    let rows = statement
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut map = serde_json::Map::new();
    for (kind, state, count) in rows {
        let entry = map.entry(kind).or_insert_with(|| json!({}));
        entry.as_object_mut().unwrap().insert(state, json!(count));
    }
    Ok(Value::Object(map))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Config) {
        let directory = tempfile::tempdir().unwrap();
        let config = Config::test(directory.path());
        db::initialize(&config).unwrap();
        (directory, config)
    }

    #[test]
    fn what_failed_is_kept_longer_than_what_worked_but_not_forever() {
        let (_directory, config) = fixture();
        let conn = db::open(&config.db).unwrap();
        for (state, days, kept) in [
            ("succeeded", 6, true),
            ("succeeded", 8, false),
            ("cancelled", 8, false),
            ("failed", 29, true),
            ("failed", 31, false),
            ("queued", 90, true),
        ] {
            let id = enqueue(&config, "catalog.reconcile", None, &json!({"namespace":state,"days":days}), 3).unwrap();
            let then = auth::now() - days * 86_400;
            conn.execute("UPDATE core_jobs SET state=?,updated=? WHERE id=?", params![state, then, id]).unwrap();
            prune(&config).unwrap();
            let left: i64 =
                conn.query_row("SELECT count(*) FROM core_jobs WHERE id=?", params![id], |r| r.get(0)).unwrap();
            assert_eq!(left == 1, kept, "{state} after {days} days");
        }
    }

    #[test]
    fn a_large_old_tenant_backlog_cannot_starve_peers_and_kinds_keep_their_turns() {
        let (_directory, config) = fixture();
        for namespace in ["home:a", "home:b", "home:c"] {
            for sequence in 0..if namespace == "home:a" { 12 } else { 3 } {
                let id =
                    enqueue(&config, "catalog.reconcile", None, &json!({"namespace":namespace,"sequence":sequence}), 3)
                        .unwrap();
                // The noisy tenant really has the oldest backlog, so FIFO alone
                // would dispatch all twelve before either peer receives work.
                db::open(&config.db)
                    .unwrap()
                    .execute(
                        "UPDATE core_jobs SET created=? WHERE id=?",
                        params![sequence + if namespace == "home:a" { 0 } else { 100 }, id],
                    )
                    .unwrap();
            }
            enqueue(&config, "fulltext.extract", None, &json!({"namespace":namespace}), 3).unwrap();
        }
        for turn in 0..3 {
            for namespace in ["home:a", "home:b", "home:c"] {
                let job = claim(&config, "catalog.reconcile", "catalog", 60).unwrap().unwrap();
                assert_eq!(job.payload["namespace"], namespace);
                assert_eq!(job.payload["sequence"], turn);
                // Every claim uses a fresh DB connection, including another
                // queue advancing the durable clock between catalog claims.
                if turn == 0 {
                    let other = claim(&config, "fulltext.extract", "extractor", 60).unwrap().unwrap();
                    assert_eq!(other.payload["namespace"], namespace);
                }
                assert!(succeed(&config, &job, "catalog").unwrap());
            }
        }
    }

    #[test]
    fn expired_owner_cannot_publish_or_renew_after_another_worker_recovers() {
        let (_directory, config) = fixture();
        let id = enqueue(&config, "media.derivative", None, &json!({"namespace":"home:a"}), 3).unwrap();
        let stale = claim(&config, "media.derivative", "old-worker", 60).unwrap().unwrap();
        db::open(&config.db).unwrap().execute("UPDATE core_jobs SET lease_expires=0 WHERE id=?", params![id]).unwrap();
        assert!(!heartbeat(&config, &stale, "old-worker", 60).unwrap());
        assert!(!succeed(&config, &stale, "old-worker").unwrap());
        assert_eq!(recover(&config).unwrap(), 1);
        assert!(
            claim(&config, "media.derivative", "new-worker", 60).unwrap().is_none(),
            "recovery backoff must be respected"
        );
        db::open(&config.db).unwrap().execute("UPDATE core_jobs SET retry_at=0 WHERE id=?", params![id]).unwrap();
        let current = claim(&config, "media.derivative", "new-worker", 60).unwrap().unwrap();
        assert!(current.fence > stale.fence);
        assert_eq!(fail(&config, &stale, "old-worker", "late failure").unwrap(), "lost");
        assert!(!succeed_with_result(&config, &stale, "old-worker", Some(&json!({"stale":true}))).unwrap());
        assert!(succeed_with_result(&config, &current, "new-worker", Some(&json!({"current":true}))).unwrap());
        let result: String = db::open(&config.db)
            .unwrap()
            .query_row("SELECT result FROM core_jobs WHERE id=?", params![id], |row| row.get(0))
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(&result).unwrap(), json!({"current":true}));
    }

    #[test]
    fn a_malformed_persistent_payload_is_retired_without_poisoning_the_next_job() {
        let (_directory, config) = fixture();
        let bad = enqueue(&config, "catalog.reconcile", None, &json!({}), 2).unwrap();
        db::open(&config.db)
            .unwrap()
            .execute("UPDATE core_jobs SET payload='{invalid',created=0 WHERE id=?", params![bad])
            .unwrap();
        assert!(claim(&config, "catalog.reconcile", "worker", 60).is_err());
        let good = enqueue(&config, "catalog.reconcile", None, &json!({}), 2).unwrap();
        assert_eq!(claim(&config, "catalog.reconcile", "worker", 60).unwrap().unwrap().id, good);
        let state: String = db::open(&config.db)
            .unwrap()
            .query_row("SELECT state FROM core_jobs WHERE id=?", params![bad], |row| row.get(0))
            .unwrap();
        assert_eq!(state, "failed");
    }

    #[tokio::test]
    async fn a_commit_between_empty_check_and_wait_wakes_without_waiting_for_poll() {
        let (_directory, config) = fixture();
        let mut listener = WakeListener::new(&config);
        #[cfg(target_os = "linux")]
        assert!(listener.fd.is_some(), "Linux wake backend must register in the real test environment");
        assert!(claim(&config, "catalog.reconcile", "worker", 60).unwrap().is_none());
        let id = enqueue(&config, "catalog.reconcile", None, &json!({"namespace":"home:a"}), 2).unwrap();
        // The commit and notification deliberately occur before wait starts.
        tokio::time::timeout(Duration::from_millis(200), listener.wait(Duration::from_secs(5)))
            .await
            .expect("lost commit wake");
        assert_eq!(claim(&config, "catalog.reconcile", "worker", 60).unwrap().unwrap().id, id);
    }

    #[tokio::test]
    async fn another_process_can_wake_an_idle_worker_and_missing_hints_have_a_bound() {
        let (_directory, config) = fixture();
        let mut listener = WakeListener::new(&config);
        let mut child = tokio::process::Command::new("/bin/sh");
        child.args(["-c", "printf x > \"$1\"", "wake-test"]).arg(signal_path(&config.db));
        assert!(child.status().await.unwrap().success());
        tokio::time::timeout(Duration::from_millis(200), listener.wait(Duration::from_secs(5)))
            .await
            .expect("cross-process wake was lost");
        // Backend failure and old producers still discover committed jobs via a
        // bounded fallback. No environment mutations or global clocks are used.
        #[cfg(target_os = "linux")]
        {
            listener.fd = None;
        }
        let started = tokio::time::Instant::now();
        listener.wait(Duration::from_millis(40)).await;
        assert!(started.elapsed() >= Duration::from_millis(30));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn rolled_back_enqueues_do_not_signal_or_become_claimable() {
        let (_directory, config) = fixture();
        let mut listener = WakeListener::new(&config);
        let mut connection = db::open(&config.db).unwrap();
        let transaction = connection.transaction().unwrap();
        assert!(enqueue_in(&transaction, "catalog.reconcile", None, &json!({"namespace":"home:a"}), 2).unwrap());
        transaction.rollback().unwrap();
        let started = tokio::time::Instant::now();
        listener.wait(Duration::from_millis(40)).await;
        assert!(started.elapsed() >= Duration::from_millis(30), "an uncommitted enqueue emitted a hint");
        assert!(claim(&config, "catalog.reconcile", "worker", 60).unwrap().is_none());
    }

    #[test]
    fn dedupe_lease_retry_and_terminal_state_are_durable() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        let first = enqueue(&config, "catalog.reconcile", Some("home:u1"), &json!({"namespace":"home:u1"}), 2).unwrap();
        let second =
            enqueue(&config, "catalog.reconcile", Some("home:u1"), &json!({"namespace":"home:u1"}), 2).unwrap();
        assert_eq!(first, second);
        let job = claim(&config, "catalog.reconcile", "w1", 60).unwrap().unwrap();
        assert_eq!(job.id, first);
        assert!(heartbeat(&config, &job, "w1", 60).unwrap());
        assert_eq!(fail(&config, &job, "w1", "transient").unwrap(), "queued");
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE core_jobs SET retry_at=0 WHERE id=?", params![first]).unwrap();
        drop(conn);
        let retry = claim(&config, "catalog.reconcile", "w2", 60).unwrap().unwrap();
        assert_eq!(retry.id, first);
        assert_eq!(fail(&config, &retry, "w2", "again").unwrap(), "failed");
        assert!(claim(&config, "catalog.reconcile", "w3", 60).unwrap().is_none());
    }
}
