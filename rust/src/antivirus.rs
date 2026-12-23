//! Version-bound scanning with a durable, fenced queue.
//!
//! clamd scans a private, read-only copy. Source size/device/inode/mtime/ctime
//! are checked during copying and again before publishing a verdict. Strict
//! public access requires that verdict plus its retained private artifact.
//!
//! Quarantine is an isolated evidence copy. The live source is retained and
//! reported as such: rename/unlink cannot compare-and-remove an expected inode
//! while noncooperating SMB writers replace its name. Never rename a live path
//! on the basis of a prior metadata check.
//!
//! Byte/count reservations bound staging and retained copies. Obsolete, failed,
//! and crashed work is reclaimed before draining. Capacity pressure evicts only
//! inactive clean copies, with 30-second sampled access times and shared FD locks.
//! Evicted paths require an on-demand rescan. Quarantine evidence is never
//! automatically evicted, even after a later scan replaces its current verdict.
//! Evidence/pinned-FD saturation fails closed; no missing artifact grants access.
use crate::{apps, auth, catalog, config::Config, db, paths, perf, security};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    net::{TcpStream, ToSocketAddrs},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Component, Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

const INSTREAM_CHUNK: usize = 32 * 1024;
const COPY_CHUNK: usize = 1024 * 1024;
const MAX_ATTEMPTS: i64 = 3;
fn scan_max_bytes() -> u64 {
    std::env::var("NAS_AV_MAX_BYTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2 * 1024 * 1024 * 1024)
        .clamp(1024 * 1024, 64 * 1024 * 1024 * 1024)
}
fn scan_timeout() -> Duration {
    Duration::from_secs(
        std::env::var("NAS_AV_TIMEOUT_SECONDS").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(120).clamp(5, 3600),
    )
}
fn lease_seconds() -> i64 {
    scan_timeout().as_secs() as i64 + 60
}
/// Finalizers may spend one scan deadline creating/checking the private copy
/// and one equally bounded deadline copying it into the destination filesystem.
/// The caller must fence publication on its still-live lease after either step.
pub fn upload_lease_seconds() -> i64 {
    2 * scan_timeout().as_secs() as i64 + 60
}
fn queue_batch() -> usize {
    std::env::var("NAS_AV_QUEUE_BATCH").ok().and_then(|v| v.parse().ok()).unwrap_or(512).clamp(16, 20_000)
}
fn storage_max_bytes() -> u64 {
    std::env::var("NAS_AV_STORAGE_MAX_BYTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8 * 1024 * 1024 * 1024)
        .clamp(16 * 1024 * 1024, 1024 * 1024 * 1024 * 1024)
}
fn storage_max_artifacts() -> u64 {
    std::env::var("NAS_AV_STORAGE_MAX_ARTIFACTS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20_000)
        .clamp(16, 1_000_000)
}
fn max_concurrent_scans() -> u64 {
    std::env::var("NAS_AV_MAX_CONCURRENT").ok().and_then(|v| v.parse().ok()).unwrap_or(4).clamp(1, 32)
}
pub fn enabled(config: &Config) -> bool {
    apps::endpoint_for(config, "scan.files").is_some()
}
fn require_scanner(config: &Config) -> Result<String> {
    apps::endpoint_for(config, "scan.files").context("antivirus-scanner-not-installed")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Clean,
    Infected { signature: String },
    Skipped { reason: String },
}
#[derive(Clone, Debug)]
struct Target {
    namespace: String,
    path: String,
    size: i64,
    device: i64,
    inode: i64,
    modified_ns: i64,
    ctime_ns: i64,
}
fn ns_time(seconds: i64, nanos: i64) -> Result<i64> {
    i64::try_from(i128::from(seconds) * 1_000_000_000 + i128::from(nanos)).context("antivirus-file-time-out-of-range")
}
impl Target {
    fn from_metadata(namespace: &str, path: &str, meta: &fs::Metadata) -> Result<Self> {
        if !meta.is_file() {
            bail!("antivirus-not-a-file")
        }
        Ok(Self {
            namespace: namespace.into(),
            path: path.into(),
            size: i64::try_from(meta.len())?,
            device: i64::try_from(meta.dev())?,
            inode: i64::try_from(meta.ino())?,
            modified_ns: ns_time(meta.mtime(), meta.mtime_nsec())?,
            ctime_ns: ns_time(meta.ctime(), meta.ctime_nsec())?,
        })
    }
}
fn identity_matches(target: &Target, meta: &fs::Metadata) -> bool {
    meta.is_file()
        && !meta.file_type().is_symlink()
        && i64::try_from(meta.len()).ok() == Some(target.size)
        && i64::try_from(meta.dev()).ok() == Some(target.device)
        && i64::try_from(meta.ino()).ok() == Some(target.inode)
        && ns_time(meta.mtime(), meta.mtime_nsec()).ok() == Some(target.modified_ns)
        && ns_time(meta.ctime(), meta.ctime_nsec()).ok() == Some(target.ctime_ns)
}
/// Open every user-controlled component relative to a retained directory FD.
/// O_NONBLOCK keeps a FIFO from hanging the scanner before the file-type check.
fn open_source(root: &Path, raw: &str) -> Result<File> {
    let decoded = paths::decode_path(raw)?;
    if decoded.contains('\0') {
        bail!("invalid-path")
    }
    open_relative_source(root, Path::new(&decoded))
}
fn open_relative_source(root: &Path, path: &Path) -> Result<File> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(CString::new(part.as_bytes())?),
            Component::CurDir => {}
            _ => bail!("invalid-path"),
        }
    }
    if parts.is_empty() {
        bail!("antivirus-not-a-file")
    }
    let mut current = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(root)?;
    let last = parts.len() - 1;
    for (index, part) in parts.iter().enumerate() {
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | if index == last { libc::O_NONBLOCK } else { libc::O_DIRECTORY };
        // SAFETY: parent FD and NUL-terminated component remain live for openat;
        // each successful descriptor is transferred exactly once to File.
        let fd = unsafe { libc::openat(current.as_raw_fd(), part.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        current = unsafe { File::from_raw_fd(fd) };
    }
    if !current.metadata()?.is_file() {
        bail!("antivirus-not-a-file")
    }
    Ok(current)
}
fn open_absolute_source(path: &Path) -> Result<File> {
    let relative = path.strip_prefix(Path::new("/")).context("antivirus-upload-path-invalid")?;
    open_relative_source(Path::new("/"), relative)
}
fn source_matches(config: &Config, target: &Target, retained: &File) -> Result<bool> {
    if !identity_matches(target, &retained.metadata()?) {
        return Ok(false);
    }
    let root = catalog::namespace_root(config, &target.namespace)?;
    Ok(open_source(&root, &target.path)
        .and_then(|file| Ok(identity_matches(target, &file.metadata()?)))
        .unwrap_or(false))
}

#[derive(Clone, Debug)]
struct Claim {
    id: i64,
    namespace: String,
    path: String,
    generation: i64,
    fence: i64,
    owner: String,
    attempts: i64,
}
fn valid_reason(reason: &str) -> Result<()> {
    if !matches!(reason, "upload" | "rescan" | "manual" | "signature-update") {
        bail!("invalid-antivirus-reason")
    }
    Ok(())
}
fn enqueue_connection(
    conn: &Connection,
    namespace: &str,
    path: &str,
    reason: &str,
    now: i64,
    replace: bool,
) -> Result<()> {
    valid_reason(reason)?;
    if replace {
        conn.execute(
            "INSERT INTO antivirus_queue(namespace,path,reason,attempts,enqueued) VALUES(?,?,?,0,?)
            ON CONFLICT(namespace,path) DO UPDATE SET reason=excluded.reason,enqueued=excluded.enqueued,
            generation=antivirus_queue.generation+1,attempts=0,state='queued',owner='',lease_expires=0,retry_at=0",
            params![namespace, path, reason, now],
        )?;
    } else {
        conn.execute(
            "INSERT INTO antivirus_queue(namespace,path,reason,attempts,enqueued) VALUES(?,?,?,0,?)
            ON CONFLICT(namespace,path) DO NOTHING",
            params![namespace, path, reason, now],
        )?;
    }
    Ok(())
}
/// A new write supersedes previous claims for the same path.
pub fn enqueue(config: &Config, namespace: &str, path: &str, reason: &str) -> Result<()> {
    valid_reason(reason)?;
    if !enabled(config) {
        return Ok(());
    }
    let conn = db::open(&config.db)?;
    enqueue_connection(&conn, namespace, path, reason, auth::now(), true)
}
/// Retried downloads must not continually invalidate a running scan.
pub fn enqueue_if_absent(config: &Config, namespace: &str, path: &str, reason: &str) -> Result<()> {
    valid_reason(reason)?;
    if !enabled(config) {
        return Ok(());
    }
    let conn = db::open(&config.db)?;
    enqueue_connection(&conn, namespace, path, reason, auth::now(), false)
}
pub fn enqueue_in(tx: &Transaction<'_>, namespace: &str, path: &str, reason: &str, now: i64) -> Result<()> {
    enqueue_connection(tx, namespace, path, reason, now, true)
}
pub fn schedule_namespace(config: &Config, namespace: &str) -> Result<usize> {
    if !enabled(config) {
        return Ok(0);
    }
    let conn = db::open(&config.db)?;
    let paths = {
        let mut stmt=conn.prepare("SELECT f.path FROM file_catalog f LEFT JOIN antivirus_scans s
            ON s.namespace=f.namespace AND s.path=f.path WHERE f.namespace=? AND f.deleted=0 AND f.directory=0
            AND NOT EXISTS(SELECT 1 FROM antivirus_queue q WHERE q.namespace=f.namespace AND q.path=f.path)
            AND (s.id IS NULL OR s.size<>f.size OR s.inode<>f.inode OR s.device<>f.device
              OR s.modified_ns<>f.modified_ns OR s.ctime_ns<>f.ctime_ns OR (s.verdict='clean' AND s.blob_id='' AND s.detail<>'artifact-evicted')) LIMIT ?")?;
        stmt.query_map(params![namespace, queue_batch() as i64], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for path in &paths {
        enqueue_connection(&conn, namespace, path, "rescan", auth::now(), false)?;
    }
    Ok(paths.len())
}
fn owns(conn: &Connection, claim: &Claim, now: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM antivirus_queue WHERE id=? AND generation=? AND state='running'
        AND owner=? AND lease_fence=? AND lease_expires>MAX(?,CAST(strftime('%s','now') AS INTEGER)))",
        params![claim.id, claim.generation, claim.owner, claim.fence, now],
        |r| r.get(0),
    )?)
}
fn claim_next(config: &Config, only: Option<(&str, &str)>) -> Result<Option<Claim>> {
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row = tx
        .query_row(
            "SELECT id,namespace,path,generation,lease_fence,attempts FROM antivirus_queue
        WHERE ((state='queued' AND retry_at<=?) OR (state='running' AND lease_expires<=?))
        AND (? IS NULL OR (namespace=? AND path=?)) ORDER BY enqueued,id LIMIT 1",
            params![now, now, only.map(|v| v.0), only.map(|v| v.0), only.map(|v| v.1)],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((id, namespace, path, generation, old_fence, attempts)) = row else {
        tx.commit()?;
        return Ok(None);
    };
    let fence = old_fence.checked_add(1).context("antivirus-fence-exhausted")?;
    let owner = security::random_token(24);
    let changed = tx.execute(
        "UPDATE antivirus_queue SET state='running',owner=?,lease_fence=?,lease_expires=?
        WHERE id=? AND generation=? AND lease_fence=?",
        params![owner, fence, now + lease_seconds(), id, generation, old_fence],
    )?;
    tx.commit()?;
    Ok((changed == 1).then_some(Claim { id, namespace, path, generation, fence, owner, attempts }))
}
fn retire(tx: &Transaction<'_>, claim: &Claim, now: i64) -> Result<bool> {
    Ok(tx.execute(
        "DELETE FROM antivirus_queue WHERE id=? AND generation=? AND state='running'
        AND owner=? AND lease_fence=? AND lease_expires>MAX(?,CAST(strftime('%s','now') AS INTEGER))",
        params![claim.id, claim.generation, claim.owner, claim.fence, now],
    )? == 1)
}
fn defer(config: &Config, claim: &Claim, changed: bool, delay: i64) -> Result<()> {
    let now = auth::now();
    let conn = db::open(&config.db)?;
    conn.execute("UPDATE antivirus_queue SET state='queued',owner='',lease_expires=0,retry_at=?,enqueued=?,
        generation=generation+?,attempts=CASE WHEN ? THEN 0 ELSE attempts END WHERE id=? AND generation=?
        AND state='running' AND owner=? AND lease_fence=? AND lease_expires>MAX(?,CAST(strftime('%s','now') AS INTEGER))",
        params![now+delay,now,changed as i64,changed,claim.id,claim.generation,claim.owner,claim.fence,now])?;
    Ok(())
}
fn failed(config: &Config, claim: &Claim, error: &str) -> Result<()> {
    let now = auth::now();
    if error.contains("unavailable") || error.contains("storage-capacity") || error.contains("scan-busy") {
        return defer(config, claim, false, 30);
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !owns(&tx, claim, now)? {
        return Ok(());
    }
    if claim.attempts + 1 >= MAX_ATTEMPTS {
        tx.execute(
            "INSERT INTO antivirus_scans(namespace,path,verdict,scanned,detail,source_retained)
            VALUES(?,?,'error',?,?,1) ON CONFLICT(namespace,path) DO UPDATE SET verdict='error',detail=excluded.detail,
            scanned=excluded.scanned,blob_id='',digest='',quarantined=0,quarantine_path='',source_retained=1",
            params![claim.namespace, claim.path, now, error.chars().take(500).collect::<String>()],
        )?;
        retire(&tx, claim, now)?;
    } else {
        tx.execute("UPDATE antivirus_queue SET state='queued',owner='',lease_expires=0,retry_at=?,attempts=attempts+1
            WHERE id=? AND generation=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>MAX(?,CAST(strftime('%s','now') AS INTEGER))",
            params![now+5*(1i64<<claim.attempts.min(10)),claim.id,claim.generation,claim.owner,claim.fence,now])?;
    }
    tx.commit()?;
    Ok(())
}

fn private_root(config: &Config) -> PathBuf {
    config.root.join(".antivirus")
}
fn ensure_private_root(config: &Config) -> Result<PathBuf> {
    let root = private_root(config);
    match fs::DirBuilder::new().mode(0o700).create(&root) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&root)?;
    dir.set_permissions(fs::Permissions::from_mode(0o700))?;
    Ok(root)
}
fn blob_path(config: &Config, id: &str) -> Result<PathBuf> {
    if id.len() != 48 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("antivirus-artifact-invalid")
    }
    Ok(private_root(config).join(id))
}
fn try_blob_lock(file: &File, exclusive: bool) -> Result<bool> {
    // SAFETY: flock changes only the advisory lock on this live descriptor.
    // All private artifact writers/readers/GC cooperate; live SMB files do not.
    let operation = if exclusive { libc::LOCK_EX } else { libc::LOCK_SH };
    if unsafe { libc::flock(file.as_raw_fd(), operation | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::WouldBlock {
        return Ok(false);
    }
    Err(error.into())
}
fn cleanup_blob(config: &Config, id: &str) -> Result<bool> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let referenced:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM antivirus_scans WHERE blob_id=?) OR EXISTS(SELECT 1 FROM antivirus_blobs WHERE id=? AND retention_class='evidence')",params![id,id],|r|r.get(0))?;
    if referenced {
        return Ok(false);
    }
    let path = blob_path(config, id)?;
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(&path)
    {
        Ok(file) => Some(file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    if let Some(file) = file.as_ref() {
        if !try_blob_lock(file, true)? {
            return Ok(false);
        }
    }
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    // Persist unlink before releasing its durable byte reservation. A retained
    // response FD holds a shared lock, so physical bytes stay accounted for.
    if let Ok(dir) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(private_root(config))
    {
        dir.sync_all()?;
    }
    let changed = tx.execute("DELETE FROM antivirus_blobs WHERE id=?", params![id])?;
    tx.commit()?;
    Ok(changed == 1)
}
/// Reclaim only unreferenced artifacts with no live matching scan claim.
/// The reservation is released after the file is gone, including after restart.
pub fn cleanup_artifacts(config: &Config) -> Result<usize> {
    let conn = db::open(&config.db)?;
    let ids = {
        let mut stmt=conn.prepare("SELECT b.id FROM antivirus_blobs b WHERE b.retention_class<>'evidence' AND
            NOT EXISTS(SELECT 1 FROM antivirus_scans s WHERE s.blob_id=b.id) AND NOT (b.queue_id=0 AND b.expires>?) AND
            NOT EXISTS(SELECT 1 FROM antivirus_queue q WHERE q.id=b.queue_id AND q.generation=b.generation
              AND q.lease_fence=b.lease_fence AND q.owner=b.owner AND q.state='running' AND q.lease_expires>?) LIMIT 128")?;
        stmt.query_map(params![auth::now(), auth::now()], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    drop(conn);
    let mut removed = 0;
    for id in ids {
        if cleanup_blob(config, &id)? {
            removed += 1;
        }
    }
    Ok(removed)
}
/// Reclaim a current clean cache entry only while no response holds its FD. The
/// clean verdict remains historical evidence of the earlier scan, but the empty
/// artifact reference makes public access pending until an on-demand rescan.
fn evict_clean_blob(config: &Config, id: &str, observed_access: i64) -> Result<Option<u64>> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row=tx.query_row("SELECT size,device,inode,modified_ns,ctime_ns FROM antivirus_blobs b WHERE id=? AND state='ready' AND retention_class='clean' AND updated=? AND NOT EXISTS(SELECT 1 FROM antivirus_scans s WHERE s.blob_id=b.id AND s.verdict<>'clean')",params![id,observed_access],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,i64>(1)?,row.get::<_,i64>(2)?,row.get::<_,i64>(3)?,row.get::<_,i64>(4)?))).optional()?;
    let Some((size, device, inode, modified, ctime)) = row else { return Ok(None) };
    let path = blob_path(config, id)?;
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(&path)
    {
        Ok(file) => Some(file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    if let Some(file) = &file {
        if !try_blob_lock(file, true)? {
            return Ok(None);
        }
        let meta = file.metadata()?;
        let target = Target {
            namespace: "artifact".into(),
            path: id.into(),
            size,
            device,
            inode,
            modified_ns: modified,
            ctime_ns: ctime,
        };
        if !identity_matches(&target, &meta) || meta.nlink() != 1 || meta.mode() & 0o222 != 0 {
            bail!("antivirus-artifact-invalid")
        }
    }
    tx.execute(
        "UPDATE antivirus_scans SET blob_id='',detail='artifact-evicted' WHERE blob_id=? AND verdict='clean'",
        params![id],
    )?;
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(private_root(config))?;
    directory.sync_all()?;
    tx.execute("DELETE FROM antivirus_blobs WHERE id=? AND retention_class='clean'", params![id])?;
    tx.commit()?;
    Ok(Some(u64::try_from(size)?))
}
fn storage_usage(config: &Config) -> Result<(u64, u64)> {
    let conn = db::open_readonly(&config.db)?;
    let (used, count) = conn.query_row("SELECT COALESCE(SUM(size),0),COUNT(*) FROM antivirus_blobs", [], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
    })?;
    Ok((u64::try_from(used)?, u64::try_from(count)?))
}
fn storage_fits(used: u64, count: u64, bytes: u64, max_bytes: u64, max_artifacts: u64) -> bool {
    used.checked_add(bytes).is_some_and(|total| total <= max_bytes) && count < max_artifacts
}
fn make_storage_room(config: &Config, bytes: u64, max_bytes: u64, max_artifacts: u64) -> Result<usize> {
    if bytes > max_bytes || max_artifacts == 0 {
        bail!("antivirus-storage-capacity")
    }
    let mut removed = cleanup_artifacts(config)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut after = (i64::MIN, String::new());
    let mut tried = std::collections::HashSet::new();
    loop {
        let (mut used, mut count) = storage_usage(config)?;
        if storage_fits(used, count, bytes, max_bytes, max_artifacts) || Instant::now() >= deadline {
            return Ok(removed);
        }
        let conn = db::open_readonly(&config.db)?;
        let candidates = {
            let mut statement=conn.prepare("SELECT id,updated FROM antivirus_blobs WHERE state='ready' AND retention_class='clean' AND (updated>? OR (updated=? AND id>?)) ORDER BY updated,id LIMIT 128")?;
            statement
                .query_map(params![after.0, after.0, after.1], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        drop(conn);
        if candidates.is_empty() {
            return Ok(removed);
        }
        for (id, accessed) in candidates {
            after = (accessed, id.clone());
            if !tried.insert(id.clone()) {
                continue;
            }
            if let Some(size) = evict_clean_blob(config, &id, accessed)? {
                used = used.saturating_sub(size);
                count = count.saturating_sub(1);
                removed += 1;
            }
            if storage_fits(used, count, bytes, max_bytes, max_artifacts) || Instant::now() >= deadline {
                break;
            }
        }
    }
}

struct BlobGuard {
    config: Config,
    id: String,
    path: PathBuf,
    published: bool,
}
impl Drop for BlobGuard {
    fn drop(&mut self) {
        if !self.published {
            let _ = cleanup_blob(&self.config, &self.id);
        }
    }
}
fn reserve_blob(config: &Config, claim: &Claim, bytes: u64) -> Result<BlobGuard> {
    reserve_blob_inner(config, Some(claim), bytes)
}
fn reserve_blob_inner(config: &Config, claim: Option<&Claim>, bytes: u64) -> Result<BlobGuard> {
    reserve_blob_bounded(config, claim, bytes, storage_max_bytes(), storage_max_artifacts())
}
fn reserve_blob_bounded(
    config: &Config,
    claim: Option<&Claim>,
    bytes: u64,
    max_bytes: u64,
    max_artifacts: u64,
) -> Result<BlobGuard> {
    if bytes > max_bytes {
        bail!("antivirus-storage-capacity")
    }
    let root = ensure_private_root(config)?;
    for _ in 0..3 {
        let now = auth::now();
        let mut conn = db::open(&config.db)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(claim) = claim {
            if !owns(&tx, claim, now)? {
                bail!("antivirus-job-lease-lost")
            }
        }
        let (used, count): (i64, i64) =
            tx.query_row("SELECT COALESCE(SUM(size),0),COUNT(*) FROM antivirus_blobs", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        let (used, count) = (u64::try_from(used)?, u64::try_from(count)?);
        if !storage_fits(used, count, bytes, max_bytes, max_artifacts) {
            drop(tx);
            drop(conn);
            if make_storage_room(config, bytes, max_bytes, max_artifacts)? == 0 {
                bail!("antivirus-storage-capacity")
            }
            continue;
        }
        let active: i64 =
            tx.query_row("SELECT COUNT(*) FROM antivirus_blobs WHERE state='staging'", [], |r| r.get(0))?;
        if u64::try_from(active)? >= max_concurrent_scans() {
            bail!("antivirus-scan-busy")
        }
        let id = hex::encode(rand::random::<[u8; 24]>());
        let standalone_owner = security::random_token(24);
        tx.execute("INSERT INTO antivirus_blobs(id,size,queue_id,generation,lease_fence,owner,expires,created,updated) VALUES(?,?,?,?,?,?,?,?,?)",
        params![id,i64::try_from(bytes)?,claim.map(|v|v.id).unwrap_or(0),claim.map(|v|v.generation).unwrap_or(1),
            claim.map(|v|v.fence).unwrap_or(1),claim.map(|v|v.owner.as_str()).unwrap_or(&standalone_owner),now+lease_seconds(),now,now])?;
        tx.commit()?;
        return Ok(BlobGuard { config: config.clone(), path: root.join(&id), id, published: false });
    }
    bail!("antivirus-storage-capacity")
}
fn remaining(deadline: Instant) -> Result<Duration> {
    deadline.checked_duration_since(Instant::now()).filter(|duration| !duration.is_zero()).context("antivirus-timeout")
}
fn private_copy(
    config: &Config,
    claim: &Claim,
    target: &Target,
    source: &File,
    deadline: Instant,
) -> Result<(BlobGuard, File, String)> {
    let blob = reserve_blob(config, claim, u64::try_from(target.size)?)?;
    let (copy, digest) =
        copy_bytes(config, &blob, target, source, deadline, || source_matches(config, target, source))?;
    Ok((blob, copy, digest))
}
fn copy_bytes<F>(
    config: &Config,
    blob: &BlobGuard,
    target: &Target,
    source: &File,
    deadline: Instant,
    source_is_current: F,
) -> Result<(File, String)>
where
    F: Fn() -> Result<bool>,
{
    let mut output = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&blob.path)?;
    if !try_blob_lock(&output, false)? {
        bail!("antivirus-artifact-invalid")
    }
    let mut input = source.try_clone()?;
    input.seek(SeekFrom::Start(0))?;
    let mut buffer = vec![0; COPY_CHUNK];
    let mut digest = Sha256::new();
    let mut copied = 0u64;
    loop {
        remaining(deadline)?;
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        copied = copied.checked_add(count as u64).context("antivirus-source-changed")?;
        if copied > target.size as u64 {
            bail!("antivirus-source-changed")
        }
        output.write_all(&buffer[..count])?;
        digest.update(&buffer[..count]);
    }
    if copied != target.size as u64 || !source_is_current()? {
        bail!("antivirus-source-changed")
    }
    output.flush()?;
    output.set_permissions(fs::Permissions::from_mode(0o400))?;
    output.sync_all()?;
    // No writable descriptor survives into the scanning/publication phase.
    drop(output);
    let copy = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&blob.path)?;
    if !try_blob_lock(&copy, false)? {
        bail!("antivirus-artifact-invalid")
    }
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(private_root(config))?;
    dir.sync_all()?;
    Ok((copy, hex::encode(digest.finalize())))
}

/// An absolute deadline bounds transmission and response together. clamd sees
/// only the read-only private copy, never a still-writable live inode.
fn instream(endpoint: &str, mut file: File, deadline: Instant) -> Result<Verdict> {
    let mut socket = None;
    for address in endpoint.to_socket_addrs().context("antivirus-unavailable")? {
        if let Ok(stream) = TcpStream::connect_timeout(&address, remaining(deadline)?.min(Duration::from_secs(5))) {
            socket = Some(stream);
            break;
        }
    }
    let mut stream = socket.context("antivirus-unavailable")?;
    stream.set_write_timeout(Some(remaining(deadline)?))?;
    stream.write_all(b"zINSTREAM\0")?;
    let mut buffer = vec![0; INSTREAM_CHUNK];
    loop {
        let timeout = remaining(deadline)?;
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        stream.set_write_timeout(Some(timeout))?;
        stream.write_all(&(count as u32).to_be_bytes())?;
        stream.write_all(&buffer[..count])?;
    }
    stream.set_write_timeout(Some(remaining(deadline)?))?;
    stream.write_all(&0u32.to_be_bytes())?;
    stream.flush()?;
    let mut reply = Vec::new();
    loop {
        stream.set_read_timeout(Some(remaining(deadline)?))?;
        let mut byte = [0];
        if stream.read(&mut byte)? == 0 || byte[0] == 0 {
            break;
        }
        if reply.len() >= 4096 {
            bail!("antivirus-protocol-error")
        }
        reply.push(byte[0]);
    }
    let reply = std::str::from_utf8(&reply).context("antivirus-protocol-error")?.trim();
    if reply == "stream: OK" {
        Ok(Verdict::Clean)
    } else if let Some(signature) = reply.strip_prefix("stream: ").and_then(|value| value.strip_suffix(" FOUND")) {
        Ok(Verdict::Infected { signature: signature.trim().chars().take(200).collect() })
    } else if reply.contains("size limit exceeded") {
        Ok(Verdict::Skipped { reason: "engine-size-limit".into() })
    } else {
        bail!("antivirus-protocol-error")
    }
}

fn record(
    config: &Config,
    claim: &Claim,
    target: &Target,
    source: &File,
    verdict: &Verdict,
    blob: Option<(&BlobGuard, &File, &str)>,
) -> Result<bool> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !owns(&tx, claim, auth::now())? {
        return Ok(false);
    }
    if !source_matches(config, target, source)? {
        bail!("antivirus-source-changed")
    }
    let now = auth::now();
    if !owns(&tx, claim, now)? {
        return Ok(false);
    }
    let (kind, signature, detail) = match verdict {
        Verdict::Clean => ("clean", "", ""),
        Verdict::Infected { signature } => ("infected", signature.as_str(), "live-source-retained"),
        Verdict::Skipped { reason } => ("skipped", "", reason.as_str()),
    };
    if matches!(verdict, Verdict::Clean) && blob.is_none() {
        bail!("antivirus-artifact-required")
    }
    let (blob_id, digest) = if let Some((guard, file, digest)) = blob {
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 || meta.len() != target.size as u64 || meta.mode() & 0o222 != 0 {
            bail!("antivirus-artifact-invalid")
        }
        let changed=tx.execute("UPDATE antivirus_blobs SET state='ready',retention_class=?,digest=?,device=?,inode=?,modified_ns=?,ctime_ns=?,updated=?
            WHERE id=? AND queue_id=? AND generation=? AND lease_fence=? AND owner=?",
            params![if matches!(verdict,Verdict::Infected{..}){"evidence"}else{"clean"},digest,i64::try_from(meta.dev())?,i64::try_from(meta.ino())?,ns_time(meta.mtime(),meta.mtime_nsec())?,
                ns_time(meta.ctime(),meta.ctime_nsec())?,now,guard.id,claim.id,claim.generation,claim.fence,claim.owner])?;
        if changed != 1 {
            bail!("antivirus-artifact-invalid")
        }
        (guard.id.as_str(), digest)
    } else {
        ("", "")
    };
    let quarantined = matches!(verdict, Verdict::Infected { .. }) && !blob_id.is_empty();
    let quarantine_path =
        if quarantined { blob_path(config, blob_id)?.to_string_lossy().into_owned() } else { String::new() };
    if quarantined {
        tx.execute("INSERT INTO antivirus_evidence(blob_id,namespace,path,signature,source_device,source_inode,source_modified_ns,source_ctime_ns,scanned) VALUES(?,?,?,?,?,?,?,?,?)",params![blob_id,target.namespace,target.path,signature,target.device,target.inode,target.modified_ns,target.ctime_ns,now])?;
    }
    tx.execute("INSERT INTO antivirus_scans(namespace,path,size,device,inode,modified_ns,ctime_ns,digest,verdict,signature,engine,
        quarantined,quarantine_path,detail,scanned,blob_id,source_retained) VALUES(?,?,?,?,?,?,?,?,?,?,'clamav',?,?,?,?,?,1)
        ON CONFLICT(namespace,path) DO UPDATE SET size=excluded.size,device=excluded.device,inode=excluded.inode,
        modified_ns=excluded.modified_ns,ctime_ns=excluded.ctime_ns,digest=excluded.digest,verdict=excluded.verdict,
        signature=excluded.signature,engine=excluded.engine,quarantined=excluded.quarantined,quarantine_path=excluded.quarantine_path,
        detail=excluded.detail,scanned=excluded.scanned,blob_id=excluded.blob_id,source_retained=1",
        params![target.namespace,target.path,target.size,target.device,target.inode,target.modified_ns,target.ctime_ns,
            digest,kind,signature,quarantined as i64,quarantine_path,detail,now,blob_id])?;
    if !retire(&tx, claim, now)? {
        bail!("antivirus-job-lease-lost")
    }
    tx.commit()?;
    Ok(true)
}
fn scan_claimed(config: &Config, claim: &Claim) -> Result<Verdict> {
    let endpoint = require_scanner(config)?;
    let deadline = Instant::now() + scan_timeout();
    let root = catalog::namespace_root(config, &claim.namespace)?;
    let source = match open_source(&root, &claim.path) {
        Ok(file) => file,
        Err(error) => {
            if error.downcast_ref::<io::Error>().is_some_and(|e| e.kind() == io::ErrorKind::NotFound) {
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                retire(&tx, claim, auth::now())?;
                tx.commit()?;
                return Ok(Verdict::Skipped { reason: "gone".into() });
            }
            return Err(error.context("antivirus-source-unreadable"));
        }
    };
    let target = Target::from_metadata(&claim.namespace, &claim.path, &source.metadata()?)?;
    if target.size as u64 > scan_max_bytes() {
        let verdict = Verdict::Skipped { reason: "too-large".into() };
        if !record(config, claim, &target, &source, &verdict, None)? {
            bail!("antivirus-job-lease-lost")
        }
        return Ok(verdict);
    }
    let (mut blob, copy, digest) = private_copy(config, claim, &target, &source, deadline)?;
    let verdict = instream(&endpoint, copy.try_clone()?, deadline)?;
    remaining(deadline)?;
    let retain = matches!(verdict, Verdict::Clean)
        || (matches!(verdict, Verdict::Infected { .. })
            && std::env::var("NAS_AV_QUARANTINE").map(|value| value != "0").unwrap_or(true));
    let artifact = retain.then_some((&blob, &copy, digest.as_str()));
    if !record(config, claim, &target, &source, &verdict, artifact)? {
        bail!("antivirus-job-lease-lost")
    }
    blob.published = retain;
    perf::antivirus_scanned();
    if matches!(verdict, Verdict::Infected { .. }) {
        perf::antivirus_infected();
    }
    Ok(verdict)
}
async fn run_claim(config: &Config, claim: &Claim) -> Result<Verdict> {
    let owned = config.clone();
    let job = claim.clone();
    let outcome =
        tokio::task::spawn_blocking(move || scan_claimed(&owned, &job)).await.context("antivirus-worker-failed")?;
    match outcome {
        Ok(verdict) => Ok(verdict),
        Err(error) if error.to_string() == "antivirus-source-changed" => {
            defer(config, claim, true, 1)?;
            Ok(Verdict::Skipped { reason: "changed-during-scan".into() })
        }
        Err(error) if error.to_string() == "antivirus-job-lease-lost" => {
            Ok(Verdict::Skipped { reason: "superseded".into() })
        }
        Err(error) => {
            failed(config, claim, &error.to_string())?;
            Err(error)
        }
    }
}
/// Explicit scanning enters the same queue; it cannot bypass fencing.
#[cfg(test)]
pub async fn scan_one(config: &Config, namespace: &str, path: &str) -> Result<Verdict> {
    require_scanner(config)?;
    cleanup_artifacts(config)?;
    enqueue(config, namespace, path, "manual")?;
    let claim = claim_next(config, Some((namespace, path)))?.context("antivirus-scan-pending")?;
    run_claim(config, &claim).await
}
pub async fn process_queue(config: &Config, limit: usize) -> Result<usize> {
    if !enabled(config) {
        return Ok(0);
    }
    cleanup_artifacts(config)?;
    let mut done = 0;
    while done < limit {
        let Some(claim) = claim_next(config, None)? else { break };
        match run_claim(config, &claim).await {
            Ok(_) => {}
            Err(error)
                if error.to_string().contains("unavailable")
                    || error.to_string().contains("storage-capacity")
                    || error.to_string().contains("scan-busy") =>
            {
                break;
            }
            Err(_) => {}
        }
        done += 1;
    }
    Ok(done)
}

/// Validate an exclusively owned, unpublished upload before its caller publishes
/// it. Run in spawn_blocking. The caller must hold the finalizing upload lease
/// (or own its private create-new temporary file) through checking and publishing.
/// A mutable live user file is not a valid input to this API.
///
/// The upload is never renamed or removed here. Only a Clean result succeeds.
/// Private copies use the same byte/count/concurrency budget as background scans
/// and are released on success, error, and recovered process interruption.
#[cfg(test)]
pub fn require_clean_upload(config: &Config, path: &Path) -> Result<()> {
    scan_private_source_inner(config, path, false).map(|_| ()).map_err(|error| {
        if error.to_string().starts_with("antivirus-") { error } else { error.context("antivirus-scan-unavailable") }
    })
}
/// Scan an owned staging input and retain the exact clean bytes for publication
/// or a bounded bearer capability. Use the returned file, never reopen `path`.
/// The shared artifact lock keeps its durable storage reservation alive until
/// the last response/renderer releases the descriptor. Run in spawn_blocking.
pub fn scan_private_source(config: &Config, path: &Path) -> Result<CleanArtifact> {
    scan_private_source_inner(config, path, true)
        .and_then(|artifact| artifact.context("antivirus-artifact-required"))
        .map_err(|error| {
            if error.to_string().starts_with("antivirus-") {
                error
            } else {
                error.context("antivirus-scan-unavailable")
            }
        })
}
fn scan_private_source_inner(config: &Config, path: &Path, retain: bool) -> Result<Option<CleanArtifact>> {
    let endpoint = require_scanner(config).map_err(|_| anyhow::anyhow!("antivirus-scan-unavailable"))?;
    cleanup_artifacts(config)?;
    let deadline = Instant::now() + scan_timeout();
    let source = open_absolute_source(path).map_err(|_| anyhow::anyhow!("antivirus-source-changed"))?;
    let original_metadata = source.metadata()?;
    let target = Target::from_metadata("upload", "private-upload", &original_metadata)?;
    if target.size as u64 > scan_max_bytes() {
        bail!("antivirus-upload-too-large")
    }
    let current = || -> Result<bool> {
        if !identity_matches(&target, &source.metadata()?) {
            return Ok(false);
        }
        Ok(open_absolute_source(path)
            .and_then(|file| Ok(identity_matches(&target, &file.metadata()?)))
            .unwrap_or(false))
    };
    let mut blob = reserve_blob_inner(config, None, u64::try_from(target.size)?)?;
    let (mut copy, digest) = copy_bytes(config, &blob, &target, &source, deadline, &current)?;
    let verdict = instream(&endpoint, copy.try_clone()?, deadline)?;
    remaining(deadline)?;
    if !current()? {
        bail!("antivirus-source-changed")
    }
    match verdict {
        Verdict::Clean => {}
        Verdict::Infected { .. } => bail!("antivirus-infected"),
        Verdict::Skipped { .. } => bail!("antivirus-upload-unsupported"),
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let meta = copy.metadata()?;
    let changed=tx.execute("UPDATE antivirus_blobs SET state='ready',retention_class='ephemeral',digest=?,device=?,inode=?,modified_ns=?,ctime_ns=?,updated=?,expires=0
        WHERE id=? AND queue_id=0 AND state='staging' AND expires>MAX(?,CAST(strftime('%s','now') AS INTEGER))",
        params![digest,i64::try_from(meta.dev())?,i64::try_from(meta.ino())?,ns_time(meta.mtime(),meta.mtime_nsec())?,
            ns_time(meta.ctime(),meta.ctime_nsec())?,auth::now(),blob.id,auth::now()])?;
    if changed != 1 {
        bail!("antivirus-scan-unavailable")
    }
    tx.commit()?;
    if !retain {
        drop(copy);
        return Ok(None);
    }
    copy.seek(SeekFrom::Start(0))?;
    blob.published = true;
    Ok(Some(CleanArtifact { file: copy, size: target.size as u64, modified: original_metadata.modified()?, digest }))
}

/// Keep this descriptor for the complete response. Reopening the live user
/// path, including via nginx offload, would discard the version guarantee.
#[derive(Debug)]
pub struct CleanArtifact {
    pub file: File,
    pub size: u64,
    pub modified: SystemTime,
    pub digest: String,
}
impl CleanArtifact {
    /// Open a fresh file description of our retained private inode. `dup` and
    /// File::try_clone share a seek cursor and are unsafe for concurrent ranges.
    /// /proc/self/fd is kernel-owned; this intentionally follows that one link,
    /// without reopening a user-controlled name. The original FD remains live.
    pub fn independent_reader(&self) -> Result<Self> {
        let before = self.file.metadata()?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC)
            .open(format!("/proc/self/fd/{}", self.file.as_raw_fd()))?;
        if !try_blob_lock(&file, false)? {
            bail!("antivirus-artifact-invalid")
        }
        let after = file.metadata()?;
        let expected = Target::from_metadata("artifact", "retained", &before)?;
        if !identity_matches(&expected, &after) || after.mode() & 0o222 != 0 || after.len() != self.size {
            bail!("antivirus-artifact-invalid")
        }
        Ok(Self { file, size: self.size, modified: self.modified, digest: self.digest.clone() })
    }
}
pub fn open_clean_artifact(config: &Config, namespace: &str, path: &str) -> Result<CleanArtifact> {
    if !enabled(config) {
        bail!("antivirus-scan-unavailable")
    }
    let mut conn = db::open_readonly(&config.db)?;
    let tx = conn.transaction()?;
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM antivirus_queue WHERE namespace=? AND path=?)",
        params![namespace, path],
        |r| r.get::<_, bool>(0),
    )? {
        bail!("antivirus-scan-pending")
    }
    let row = tx
        .query_row(
            "SELECT s.size,s.device,s.inode,s.modified_ns,s.ctime_ns,s.verdict,s.digest,s.blob_id,
        b.device,b.inode,b.modified_ns,b.ctime_ns,b.state,b.digest,b.size,b.updated
        FROM antivirus_scans s LEFT JOIN antivirus_blobs b ON b.id=s.blob_id WHERE s.namespace=? AND s.path=?",
            params![namespace, path],
            |r| {
                Ok((
                    Target {
                        namespace: namespace.into(),
                        path: path.into(),
                        size: r.get(0)?,
                        device: r.get(1)?,
                        inode: r.get(2)?,
                        modified_ns: r.get(3)?,
                        ctime_ns: r.get(4)?,
                    },
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, Option<i64>>(8)?,
                    r.get::<_, Option<i64>>(9)?,
                    r.get::<_, Option<i64>>(10)?,
                    r.get::<_, Option<i64>>(11)?,
                    r.get::<_, Option<String>>(12)?,
                    r.get::<_, Option<String>>(13)?,
                    r.get::<_, Option<i64>>(14)?,
                    r.get::<_, Option<i64>>(15)?,
                ))
            },
        )
        .optional()?
        .context("antivirus-scan-pending")?;
    let root = catalog::namespace_root(config, namespace)?;
    let source = open_source(&root, path).map_err(|_| anyhow::anyhow!("antivirus-source-changed"))?;
    let metadata = source.metadata()?;
    if !identity_matches(&row.0, &metadata) {
        bail!("antivirus-source-changed")
    }
    match row.1.as_str() {
        "infected" => bail!("antivirus-infected"),
        "clean" => {}
        _ => bail!("antivirus-scan-unavailable"),
    }
    if row.2.len() != 64
        || !row.2.bytes().all(|b| b.is_ascii_hexdigit())
        || row.3.is_empty()
        || row.8.as_deref() != Some("ready")
        || row.9.as_deref() != Some(row.2.as_str())
        || row.10 != Some(row.0.size)
    {
        bail!("antivirus-scan-pending")
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(blob_path(config, &row.3)?)
        .map_err(|_| anyhow::anyhow!("antivirus-scan-pending"))?;
    if !try_blob_lock(&file, false)? {
        bail!("antivirus-scan-pending")
    }
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.mode() & 0o222 != 0
        || i64::try_from(meta.len()).ok() != Some(row.0.size)
        || i64::try_from(meta.dev()).ok() != row.4
        || i64::try_from(meta.ino()).ok() != row.5
        || ns_time(meta.mtime(), meta.mtime_nsec()).ok() != row.6
        || ns_time(meta.ctime(), meta.ctime_nsec()).ok() != row.7
    {
        bail!("antivirus-scan-pending")
    }
    tx.commit()?;
    drop(conn);
    // Sample LRU recency rather than adding a write/fsync to every range/HEAD.
    // The live shared descriptor itself protects even an unsampled active read.
    let now = auth::now();
    if row.11.unwrap_or(0) < now - 30 {
        if let Ok(conn) = db::open(&config.db) {
            let _ = conn.execute(
                "UPDATE antivirus_blobs SET updated=? WHERE id=? AND retention_class='clean' AND updated<?",
                params![now, row.3, now - 30],
            );
        }
    }
    Ok(CleanArtifact { file, size: u64::try_from(row.0.size)?, modified: metadata.modified()?, digest: row.2 })
}
pub fn status(config: &Config) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let mut counts = serde_json::Map::new();
    {
        // Queue state and evicted/missing database references supersede a
        // historical clean result. No filesystem walk is needed for status.
        let mut stmt=conn.prepare("SELECT effective_verdict,count(*) FROM (
            SELECT CASE WHEN EXISTS(SELECT 1 FROM antivirus_queue q WHERE q.namespace=s.namespace AND q.path=s.path)
                OR (s.verdict='clean' AND NOT EXISTS(SELECT 1 FROM antivirus_blobs b WHERE b.id=s.blob_id AND b.state='ready' AND b.retention_class='clean'))
                THEN 'pending' ELSE s.verdict END AS effective_verdict FROM antivirus_scans s
            UNION ALL SELECT 'pending' FROM antivirus_queue q WHERE NOT EXISTS(SELECT 1 FROM antivirus_scans s WHERE s.namespace=q.namespace AND s.path=q.path)
            ) GROUP BY effective_verdict ORDER BY effective_verdict")?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (key, value) = row?;
            counts.insert(key, json!(value));
        }
    }
    let queued: i64 = conn.query_row("SELECT count(*) FROM antivirus_queue", [], |r| r.get(0))?;
    let quarantined: i64 =
        conn.query_row("SELECT count(*) FROM antivirus_scans WHERE quarantined=1", [], |r| r.get(0))?;
    let (reserved_bytes, artifacts): (i64, i64) =
        conn.query_row("SELECT COALESCE(SUM(size),0),COUNT(*) FROM antivirus_blobs", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let mut retention = serde_json::Map::new();
    {
        let mut statement = conn.prepare(
            "SELECT retention_class,COALESCE(SUM(size),0),COUNT(*) FROM antivirus_blobs GROUP BY retention_class",
        )?;
        for row in statement
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?)))?
        {
            let (class, bytes, count) = row?;
            retention.insert(class, json!({"bytes":bytes,"artifacts":count}));
        }
    }
    let infected = {
        let mut stmt=conn.prepare("SELECT namespace,path,signature,quarantined,quarantine_path,scanned,source_retained FROM antivirus_scans WHERE verdict='infected' ORDER BY scanned DESC LIMIT 50")?;
        stmt.query_map([],|r|Ok(json!({"namespace":r.get::<_,String>(0)?,"path":r.get::<_,String>(1)?,"signature":r.get::<_,String>(2)?,
            "quarantined":r.get::<_,i64>(3)?!=0,"quarantine_path":r.get::<_,String>(4)?,"scanned":r.get::<_,i64>(5)?,"source_retained":r.get::<_,i64>(6)?!=0})))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let evidence = {
        let mut statement=conn.prepare("SELECT e.blob_id,e.namespace,e.path,e.signature,e.scanned,b.size,b.digest FROM antivirus_evidence e JOIN antivirus_blobs b ON b.id=e.blob_id ORDER BY e.scanned DESC,e.blob_id LIMIT 50")?;
        statement.query_map([],|row|Ok(json!({"blob_id":row.get::<_,String>(0)?,"namespace":row.get::<_,String>(1)?,"path":row.get::<_,String>(2)?,"signature":row.get::<_,String>(3)?,"scanned":row.get::<_,i64>(4)?,"size":row.get::<_,i64>(5)?,"digest":row.get::<_,String>(6)?,"source_retained":true})))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    Ok(
        json!({"v":1,"enabled":enabled(config),"engine":apps::endpoint_for(config,"scan.files").unwrap_or_default(),"counts":counts,
        "queued":queued,"quarantined":quarantined,"recent":infected.clone(),"infected":infected,"retained_evidence":evidence,"quarantine_mode":"isolated-copy-source-retained",
        "storage":{"reserved_bytes":reserved_bytes,"artifacts":artifacts,"retention":retention,"max_bytes":storage_max_bytes(),"max_artifacts":storage_max_artifacts(),"max_concurrent_scans":max_concurrent_scans(),"clean_retention":"inactive-lru-on-pressure","evidence_retention":"manual-only-no-automatic-deletion","access_sample_seconds":30}}),
    )
}
/// Historical metadata cannot badge replacement bytes as clean or infected.
pub fn verdict_for(config: &Config, namespace: &str, path: &str) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM antivirus_queue WHERE namespace=? AND path=?)",
        params![namespace, path],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(json!({"verdict":"pending"}));
    }
    let row=conn.query_row("SELECT size,device,inode,modified_ns,ctime_ns,verdict,signature,quarantined,scanned,source_retained,blob_id,detail
        FROM antivirus_scans WHERE namespace=? AND path=?",params![namespace,path],|r|Ok((
        Target{namespace:namespace.into(),path:path.into(),size:r.get(0)?,device:r.get(1)?,inode:r.get(2)?,modified_ns:r.get(3)?,ctime_ns:r.get(4)?},
        r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,i64>(7)?!=0,r.get::<_,i64>(8)?,r.get::<_,i64>(9)?!=0,r.get::<_,String>(10)?,r.get::<_,String>(11)?
    ))).optional()?;
    let Some((target, verdict, signature, quarantined, scanned, source_retained, blob_id, detail)) = row else {
        return Ok(json!({"verdict":"unscanned"}));
    };
    let root = catalog::namespace_root(config, namespace)?;
    if !open_source(&root, path).and_then(|file| Ok(identity_matches(&target, &file.metadata()?))).unwrap_or(false) {
        return Ok(json!({"verdict":"unscanned","reason":"source-changed"}));
    }
    if verdict == "clean" && blob_id.is_empty() {
        return Ok(
            json!({"verdict":"pending","reason":if detail=="artifact-evicted"{"artifact-evicted"}else{"artifact-required"}}),
        );
    }
    Ok(
        json!({"verdict":verdict,"signature":signature,"quarantined":quarantined,"scanned":scanned,"source_retained":source_retained,"detail":detail}),
    )
}

#[cfg(test)]
pub(crate) use tests::{fake_clamd, fake_clamd_action};
#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    const SAMPLE: &[u8] = b"harmless payload";
    const CHANGED: &[u8] = b"modified payload";

    fn fixture() -> (tempfile::TempDir, Config, String) {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        let namespace = "home:u1".to_owned();
        let root = config.root.join("homes/u1");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("sample.bin"), SAMPLE).unwrap();
        let meta = fs::metadata(root.join("sample.bin")).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('u1','u1','user','x',0,'active',1)",[]).unwrap();
        conn.execute("INSERT INTO file_catalog(namespace,path,parent,name,name_fold,directory,size,modified_ns,ctime_ns,device,inode,mime,search_text,deleted,updated)
            VALUES(?,'sample.bin','','sample.bin','sample.bin',0,?,?,?,?,?,'application/octet-stream','',0,?)",
            params![namespace,meta.len() as i64,ns_time(meta.mtime(),meta.mtime_nsec()).unwrap(),ns_time(meta.ctime(),meta.ctime_nsec()).unwrap(),
                meta.dev() as i64,meta.ino() as i64,auth::now()]).unwrap();
        (dir, config, namespace)
    }
    fn source(config: &Config) -> PathBuf {
        config.root.join("homes/u1/sample.bin")
    }
    fn count(config: &Config, table: &str) -> i64 {
        assert!(matches!(table, "antivirus_queue" | "antivirus_scans" | "antivirus_blobs"));
        db::open_readonly(&config.db)
            .unwrap()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }
    /// The callback runs after the exact INSTREAM payload has arrived but before
    /// the verdict is released. No sleeps or timing guesses control these races.
    pub(crate) fn fake_clamd_action<F>(reply: &'static str, action: F) -> String
    where
        F: FnOnce(Vec<u8>) + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            stream.set_write_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut command = [0u8; 10];
            stream.read_exact(&mut command).unwrap();
            assert_eq!(&command, b"zINSTREAM\0");
            let mut bytes = Vec::new();
            loop {
                let mut length = [0; 4];
                stream.read_exact(&mut length).unwrap();
                let length = u32::from_be_bytes(length) as usize;
                if length == 0 {
                    break;
                }
                assert!(length <= INSTREAM_CHUNK);
                let mut chunk = vec![0; length];
                stream.read_exact(&mut chunk).unwrap();
                bytes.extend_from_slice(&chunk);
            }
            action(bytes);
            stream.write_all(reply.as_bytes()).unwrap();
            stream.flush().unwrap();
        });
        endpoint
    }
    pub(crate) fn fake_clamd(reply: &'static str) -> String {
        fake_clamd_action(reply, |_| {})
    }
    fn install(config: &Config, endpoint: &str) {
        db::open(&config.db).unwrap().execute("DELETE FROM app_installs WHERE app_id='clamav'", []).unwrap();
        apps::install_for_test(config, "clamav", endpoint).unwrap();
    }

    #[test]
    fn absent_scanner_does_not_enqueue_or_grant_public_access() {
        let (_dir, config, ns) = fixture();
        assert!(!enabled(&config));
        assert!(require_scanner(&config).is_err());
        enqueue(&config, &ns, "sample.bin", "upload").unwrap();
        assert_eq!(count(&config, "antivirus_queue"), 0);
        assert_eq!(
            open_clean_artifact(&config, &ns, "sample.bin").unwrap_err().to_string(),
            "antivirus-scan-unavailable"
        );
    }
    #[test]
    fn enqueue_dedupes_and_new_writes_advance_generation() {
        let (_dir, config, ns) = fixture();
        install(&config, "127.0.0.1:1");
        enqueue(&config, &ns, "sample.bin", "upload").unwrap();
        let old = claim_next(&config, None).unwrap().unwrap();
        enqueue_if_absent(&config, &ns, "sample.bin", "rescan").unwrap();
        assert!(owns(&db::open(&config.db).unwrap(), &old, auth::now()).unwrap());
        enqueue(&config, &ns, "sample.bin", "upload").unwrap();
        assert_eq!(count(&config, "antivirus_queue"), 1);
        let newer = claim_next(&config, None).unwrap().unwrap();
        assert_eq!(newer.generation, old.generation + 1);
        assert_eq!(newer.attempts, 0);
        assert!(!owns(&db::open(&config.db).unwrap(), &old, auth::now()).unwrap());
        assert!(enqueue(&config, &ns, "sample.bin", "bogus").is_err());
    }
    #[tokio::test]
    async fn clean_verdict_requires_a_private_readonly_artifact() {
        let (_dir, config, ns) = fixture();
        install(&config, &fake_clamd("stream: OK\0"));
        assert_eq!(scan_one(&config, &ns, "sample.bin").await.unwrap(), Verdict::Clean);
        assert_eq!(verdict_for(&config, &ns, "sample.bin").unwrap()["verdict"], "clean");
        let mut artifact = open_clean_artifact(&config, &ns, "sample.bin").unwrap();
        let mut bytes = Vec::new();
        artifact.file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, SAMPLE);
        assert_eq!(artifact.digest, hex::encode(Sha256::digest(SAMPLE)));
        assert_eq!(artifact.size, SAMPLE.len() as u64);
        assert_ne!(artifact.file.metadata().unwrap().ino(), fs::metadata(source(&config)).unwrap().ino());
        assert_eq!(artifact.file.metadata().unwrap().permissions().mode() & 0o777, 0o400);
        assert_eq!(fs::metadata(private_root(&config)).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(count(&config, "antivirus_queue"), 0);
    }
    #[tokio::test]
    async fn infected_evidence_is_isolated_without_renaming_the_live_source() {
        let (_dir, config, ns) = fixture();
        install(&config, &fake_clamd("stream: Eicar-Test-Signature FOUND\0"));
        let verdict = scan_one(&config, &ns, "sample.bin").await.unwrap();
        assert!(matches!(verdict, Verdict::Infected { .. }));
        assert_eq!(fs::read(source(&config)).unwrap(), SAMPLE, "never rename an unconditionally resolved live path");
        let record = verdict_for(&config, &ns, "sample.bin").unwrap();
        assert_eq!(record["quarantined"], true);
        assert_eq!(record["source_retained"], true);
        assert_eq!(open_clean_artifact(&config, &ns, "sample.bin").unwrap_err().to_string(), "antivirus-infected");
        let status = status(&config).unwrap();
        let path = status["recent"][0]["quarantine_path"].as_str().unwrap();
        assert_eq!(fs::read(path).unwrap(), SAMPLE);
        assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o777, 0o400);
    }
    #[tokio::test]
    async fn same_inode_same_size_change_during_scan_remains_queued() {
        let (_dir, config, ns) = fixture();
        let path = source(&config);
        let before = fs::metadata(&path).unwrap();
        let endpoint = fake_clamd_action("stream: OK\0", move |payload| {
            assert_eq!(payload, SAMPLE);
            fs::write(&path, CHANGED).unwrap();
            let after = fs::metadata(&path).unwrap();
            assert_eq!(before.ino(), after.ino());
            assert_eq!(before.len(), after.len());
        });
        install(&config, &endpoint);
        assert_eq!(
            scan_one(&config, &ns, "sample.bin").await.unwrap(),
            Verdict::Skipped { reason: "changed-during-scan".into() }
        );
        assert_eq!(count(&config, "antivirus_scans"), 0);
        assert_eq!(count(&config, "antivirus_queue"), 1);
        assert_eq!(count(&config, "antivirus_blobs"), 0);
        assert_eq!(verdict_for(&config, &ns, "sample.bin").unwrap()["verdict"], "pending");
    }
    #[tokio::test]
    async fn restoring_mtime_does_not_hide_a_same_size_write() {
        let (_dir, config, ns) = fixture();
        let path = source(&config);
        let before = fs::metadata(&path).unwrap();
        let endpoint = fake_clamd_action("stream: OK\0", move |_| {
            fs::write(&path, CHANGED).unwrap();
            File::open(&path).unwrap().set_modified(before.modified().unwrap()).unwrap();
            let after = fs::metadata(&path).unwrap();
            assert_eq!(before.modified().unwrap(), after.modified().unwrap());
            assert_ne!((before.ctime(), before.ctime_nsec()), (after.ctime(), after.ctime_nsec()));
        });
        install(&config, &endpoint);
        assert_eq!(
            scan_one(&config, &ns, "sample.bin").await.unwrap(),
            Verdict::Skipped { reason: "changed-during-scan".into() }
        );
        assert_eq!(count(&config, "antivirus_scans"), 0);
    }
    #[tokio::test]
    async fn replacing_the_name_during_infected_scan_never_moves_replacement() {
        let (_dir, config, ns) = fixture();
        let path = source(&config);
        let endpoint = fake_clamd_action("stream: Eicar-Test-Signature FOUND\0", move |_| {
            fs::rename(&path, path.with_extension("old")).unwrap();
            fs::write(&path, CHANGED).unwrap();
        });
        install(&config, &endpoint);
        assert_eq!(
            scan_one(&config, &ns, "sample.bin").await.unwrap(),
            Verdict::Skipped { reason: "changed-during-scan".into() }
        );
        assert_eq!(fs::read(source(&config)).unwrap(), CHANGED);
        assert_eq!(count(&config, "antivirus_scans"), 0);
    }
    #[tokio::test]
    async fn reenqueue_during_scan_cannot_be_deleted_by_old_completion() {
        let (_dir, config, ns) = fixture();
        let cloned = config.clone();
        let namespace = ns.clone();
        let endpoint =
            fake_clamd_action("stream: OK\0", move |_| enqueue(&cloned, &namespace, "sample.bin", "upload").unwrap());
        install(&config, &endpoint);
        enqueue(&config, &ns, "sample.bin", "upload").unwrap();
        assert_eq!(process_queue(&config, 1).await.unwrap(), 1);
        assert_eq!(count(&config, "antivirus_scans"), 0);
        assert_eq!(count(&config, "antivirus_queue"), 1);
        let job = claim_next(&config, None).unwrap().unwrap();
        assert_eq!(job.generation, 2);
        assert_eq!(job.attempts, 0);
    }
    #[test]
    fn stale_failure_and_lease_cannot_mutate_a_new_claim() {
        let (_dir, config, ns) = fixture();
        install(&config, "127.0.0.1:1");
        enqueue(&config, &ns, "sample.bin", "upload").unwrap();
        let mut old = claim_next(&config, None).unwrap().unwrap();
        old.attempts = 2;
        assert!(claim_next(&config, None).unwrap().is_none(), "claim is exclusive");
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE antivirus_queue SET lease_expires=0 WHERE id=?", params![old.id]).unwrap();
        drop(conn);
        let new = claim_next(&config, None).unwrap().unwrap();
        assert!(new.fence > old.fence);
        assert_eq!(new.generation, old.generation);
        failed(&config, &old, "antivirus-protocol-error").unwrap();
        defer(&config, &old, true, 0).unwrap();
        assert!(owns(&db::open(&config.db).unwrap(), &new, auth::now()).unwrap());
        assert_eq!(count(&config, "antivirus_scans"), 0);
        let file = File::open(source(&config)).unwrap();
        let target = Target::from_metadata(&ns, "sample.bin", &file.metadata().unwrap()).unwrap();
        assert!(
            !record(&config, &old, &target, &file, &Verdict::Skipped { reason: "too-large".into() }, None).unwrap()
        );
        enqueue(&config, &ns, "sample.bin", "upload").unwrap();
        failed(&config, &new, "antivirus-protocol-error").unwrap();
        let current = claim_next(&config, None).unwrap().unwrap();
        assert_eq!(current.attempts, 0);
        assert_eq!(current.generation, new.generation + 1);
    }
    #[tokio::test]
    async fn old_clean_descriptor_never_reads_replacement_bytes() {
        let (_dir, config, ns) = fixture();
        install(&config, &fake_clamd("stream: OK\0"));
        scan_one(&config, &ns, "sample.bin").await.unwrap();
        let mut artifact = open_clean_artifact(&config, &ns, "sample.bin").unwrap();
        fs::write(source(&config), CHANGED).unwrap();
        let mut bytes = Vec::new();
        artifact.file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, SAMPLE);
        assert_eq!(
            open_clean_artifact(&config, &ns, "sample.bin").unwrap_err().to_string(),
            "antivirus-source-changed"
        );
        assert_eq!(verdict_for(&config, &ns, "sample.bin").unwrap()["verdict"], "unscanned");
    }
    #[tokio::test]
    async fn enqueue_invalidates_clean_even_when_bytes_have_not_yet_changed() {
        let (_dir, config, ns) = fixture();
        install(&config, &fake_clamd("stream: OK\0"));
        scan_one(&config, &ns, "sample.bin").await.unwrap();
        enqueue(&config, &ns, "sample.bin", "signature-update").unwrap();
        for _ in 0..10 {
            enqueue_if_absent(&config, &ns, "sample.bin", "rescan").unwrap();
        }
        assert_eq!(open_clean_artifact(&config, &ns, "sample.bin").unwrap_err().to_string(), "antivirus-scan-pending");
        let job = claim_next(&config, None).unwrap().unwrap();
        assert_eq!(job.generation, 1, "new queue id starts its own generation");
    }
    #[tokio::test]
    async fn legacy_clean_without_a_private_artifact_cannot_grant_access() {
        let (_dir, config, ns) = fixture();
        install(&config, &fake_clamd("stream: OK\0"));
        scan_one(&config, &ns, "sample.bin").await.unwrap();
        db::open(&config.db).unwrap().execute("UPDATE antivirus_scans SET blob_id=''", []).unwrap();
        assert_eq!(open_clean_artifact(&config, &ns, "sample.bin").unwrap_err().to_string(), "antivirus-scan-pending");
        let state = verdict_for(&config, &ns, "sample.bin").unwrap();
        assert_eq!(state["verdict"], "pending");
        assert_eq!(state["reason"], "artifact-required");
    }
    #[tokio::test]
    async fn artifact_tampering_fails_closed() {
        let (_dir, config, ns) = fixture();
        install(&config, &fake_clamd("stream: OK\0"));
        scan_one(&config, &ns, "sample.bin").await.unwrap();
        let id: String = db::open_readonly(&config.db)
            .unwrap()
            .query_row("SELECT blob_id FROM antivirus_scans", [], |r| r.get(0))
            .unwrap();
        let path = blob_path(&config, &id).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&path, CHANGED).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        assert_eq!(open_clean_artifact(&config, &ns, "sample.bin").unwrap_err().to_string(), "antivirus-scan-pending");
    }
    #[tokio::test]
    async fn newly_uploaded_files_without_catalog_rows_are_scanned() {
        let (_dir, config, ns) = fixture();
        install(&config, &fake_clamd("stream: OK\0"));
        fs::write(config.root.join("homes/u1/new.bin"), SAMPLE).unwrap();
        assert_eq!(scan_one(&config, &ns, "new.bin").await.unwrap(), Verdict::Clean);
        assert!(open_clean_artifact(&config, &ns, "new.bin").is_ok());
    }
    #[tokio::test]
    async fn missing_paths_retire_without_error_records() {
        let (_dir, config, ns) = fixture();
        install(&config, "127.0.0.1:1");
        enqueue(&config, &ns, "gone.bin", "upload").unwrap();
        assert_eq!(process_queue(&config, 10).await.unwrap(), 1);
        assert_eq!(count(&config, "antivirus_queue"), 0);
        assert_eq!(count(&config, "antivirus_scans"), 0);
    }
    #[tokio::test]
    async fn scanner_outage_keeps_work_and_releases_failed_staging() {
        let (_dir, config, ns) = fixture();
        install(&config, "127.0.0.1:1");
        enqueue(&config, &ns, "sample.bin", "upload").unwrap();
        assert_eq!(process_queue(&config, 10).await.unwrap(), 0);
        assert_eq!(count(&config, "antivirus_queue"), 1);
        assert_eq!(count(&config, "antivirus_blobs"), 0);
        let attempts: i64 = db::open_readonly(&config.db)
            .unwrap()
            .query_row("SELECT attempts FROM antivirus_queue", [], |r| r.get(0))
            .unwrap();
        assert_eq!(attempts, 0);
    }
    #[tokio::test]
    async fn oversized_files_do_not_contact_engine_or_reserve_blobs() {
        let (_dir, config, ns) = fixture();
        install(&config, "127.0.0.1:1");
        let file = File::create(source(&config)).unwrap();
        file.set_len(3 * 1024 * 1024 * 1024).unwrap();
        drop(file);
        assert_eq!(
            scan_one(&config, &ns, "sample.bin").await.unwrap(),
            Verdict::Skipped { reason: "too-large".into() }
        );
        assert_eq!(count(&config, "antivirus_blobs"), 0);
        assert!(open_clean_artifact(&config, &ns, "sample.bin").is_err());
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn symlink_components_never_reach_foreign_payloads() {
        use std::os::unix::fs::symlink;
        let (dir, config, ns) = fixture();
        install(&config, "127.0.0.1:1");
        let outside = dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("foreign.bin"), SAMPLE).unwrap();
        symlink(&outside, config.root.join("homes/u1/linked")).unwrap();
        assert!(scan_one(&config, &ns, "linked/foreign.bin").await.is_err());
        assert_eq!(count(&config, "antivirus_scans"), 0);
        assert_eq!(fs::read(outside.join("foreign.bin")).unwrap(), SAMPLE);
    }
    #[test]
    fn storage_reservations_are_bounded_before_file_creation() {
        let (_dir, config, ns) = fixture();
        install(&config, "127.0.0.1:1");
        enqueue(&config, &ns, "sample.bin", "upload").unwrap();
        let claim = claim_next(&config, None).unwrap().unwrap();
        let first = reserve_blob(&config, &claim, storage_max_bytes()).unwrap();
        assert!(reserve_blob(&config, &claim, 1).is_err());
        assert_eq!(count(&config, "antivirus_blobs"), 1);
        assert!(!first.path.exists());
        drop(first);
        assert_eq!(count(&config, "antivirus_blobs"), 0);
    }
    #[test]
    fn restart_cleanup_preserves_live_staging_and_reclaims_expired_claims() {
        let (_dir, config, ns) = fixture();
        install(&config, "127.0.0.1:1");
        enqueue(&config, &ns, "sample.bin", "upload").unwrap();
        let claim = claim_next(&config, None).unwrap().unwrap();
        let mut reservation = reserve_blob(&config, &claim, SAMPLE.len() as u64).unwrap();
        fs::write(&reservation.path, SAMPLE).unwrap();
        let path = reservation.path.clone();
        reservation.published = true;
        drop(reservation);
        assert_eq!(cleanup_artifacts(&config).unwrap(), 0);
        assert!(path.exists());
        db::open(&config.db).unwrap().execute("UPDATE antivirus_queue SET lease_expires=0", []).unwrap();
        assert_eq!(cleanup_artifacts(&config).unwrap(), 1);
        assert!(!path.exists());
        assert_eq!(count(&config, "antivirus_blobs"), 0);
        let recovered = claim_next(&config, None).unwrap().unwrap();
        assert!(recovered.fence > claim.fence);
    }
    #[tokio::test]
    async fn protocol_errors_cannot_masquerade_as_clean() {
        let (_dir, config, ns) = fixture();
        install(&config, &fake_clamd("stream: NOTOK\0"));
        assert!(scan_one(&config, &ns, "sample.bin").await.is_err());
        assert_eq!(count(&config, "antivirus_scans"), 0);
        assert_eq!(count(&config, "antivirus_blobs"), 0);
    }
    #[test]
    fn prepublication_upload_accepts_clean_and_releases_its_private_copy() {
        let (_dir, config, _ns) = fixture();
        let cloned = config.clone();
        let endpoint = fake_clamd_action("stream: OK\0", move |payload| {
            assert_eq!(payload, SAMPLE);
            assert_eq!(cleanup_artifacts(&cloned).unwrap(), 0, "live standalone scan survives queue cleanup");
        });
        install(&config, &endpoint);
        require_clean_upload(&config, &source(&config)).unwrap();
        assert_eq!(fs::read(source(&config)).unwrap(), SAMPLE);
        assert_eq!(count(&config, "antivirus_blobs"), 0);
        assert_eq!(count(&config, "antivirus_queue"), 0);
        assert_eq!(count(&config, "antivirus_scans"), 0);
    }
    #[test]
    fn prepublication_upload_rejects_infected_without_publishing_or_deleting_input() {
        let (_dir, config, _ns) = fixture();
        install(&config, &fake_clamd("stream: Eicar-Test-Signature FOUND\0"));
        assert_eq!(require_clean_upload(&config, &source(&config)).unwrap_err().to_string(), "antivirus-infected");
        assert_eq!(fs::read(source(&config)).unwrap(), SAMPLE);
        assert_eq!(count(&config, "antivirus_blobs"), 0);
    }
    #[test]
    fn prepublication_upload_rejects_changes_after_private_copy() {
        let (_dir, config, _ns) = fixture();
        let path = source(&config);
        install(
            &config,
            &fake_clamd_action("stream: OK\0", move |payload| {
                assert_eq!(payload, SAMPLE);
                fs::write(&path, CHANGED).unwrap();
            }),
        );
        assert_eq!(
            require_clean_upload(&config, &source(&config)).unwrap_err().to_string(),
            "antivirus-source-changed"
        );
        assert_eq!(count(&config, "antivirus_blobs"), 0);
    }
    #[test]
    fn prepublication_upload_fails_closed_for_unavailable_or_oversized_input() {
        let (_dir, config, _ns) = fixture();
        assert_eq!(
            require_clean_upload(&config, &source(&config)).unwrap_err().to_string(),
            "antivirus-scan-unavailable"
        );
        install(&config, "127.0.0.1:1");
        assert_eq!(require_clean_upload(&config, &source(&config)).unwrap_err().to_string(), "antivirus-unavailable");
        let file = File::create(source(&config)).unwrap();
        file.set_len(3 * 1024 * 1024 * 1024).unwrap();
        drop(file);
        assert_eq!(
            require_clean_upload(&config, &source(&config)).unwrap_err().to_string(),
            "antivirus-upload-too-large"
        );
        assert_eq!(count(&config, "antivirus_blobs"), 0);
    }
    #[test]
    fn standalone_concurrency_limit_uses_the_durable_shared_budget() {
        let (_dir, config, _ns) = fixture();
        let mut held = Vec::new();
        for _ in 0..max_concurrent_scans() {
            held.push(reserve_blob_inner(&config, None, 1).unwrap());
        }
        assert!(reserve_blob_inner(&config, None, 1).is_err());
        assert_eq!(
            cleanup_artifacts(&config).unwrap(),
            0,
            "standalone leases cannot be reclaimed as orphan queue jobs"
        );
        drop(held);
        assert_eq!(count(&config, "antivirus_blobs"), 0);
    }
    #[tokio::test]
    async fn active_public_descriptor_keeps_obsolete_bytes_reserved_until_close() {
        let (_dir, config, ns) = fixture();
        install(&config, &fake_clamd("stream: OK\0"));
        scan_one(&config, &ns, "sample.bin").await.unwrap();
        let artifact = open_clean_artifact(&config, &ns, "sample.bin").unwrap();
        let id: String = db::open_readonly(&config.db)
            .unwrap()
            .query_row("SELECT blob_id FROM antivirus_scans", [], |r| r.get(0))
            .unwrap();
        db::open(&config.db).unwrap().execute("UPDATE antivirus_scans SET blob_id=''", []).unwrap();
        assert_eq!(cleanup_artifacts(&config).unwrap(), 0);
        assert!(blob_path(&config, &id).unwrap().exists());
        assert_eq!(count(&config, "antivirus_blobs"), 1, "open responses remain in the byte budget");
        drop(artifact);
        assert_eq!(cleanup_artifacts(&config).unwrap(), 1);
        assert_eq!(count(&config, "antivirus_blobs"), 0);
    }
    #[test]
    fn expired_worker_copy_is_not_unlinked_while_its_fd_is_still_open() {
        let (_dir, config, ns) = fixture();
        install(&config, "127.0.0.1:1");
        enqueue(&config, &ns, "sample.bin", "upload").unwrap();
        let claim = claim_next(&config, None).unwrap().unwrap();
        let file = File::open(source(&config)).unwrap();
        let target = Target::from_metadata(&ns, "sample.bin", &file.metadata().unwrap()).unwrap();
        let (mut blob, copy, _digest) =
            private_copy(&config, &claim, &target, &file, Instant::now() + Duration::from_secs(10)).unwrap();
        blob.published = true;
        drop(blob);
        db::open(&config.db).unwrap().execute("UPDATE antivirus_queue SET lease_expires=0", []).unwrap();
        assert_eq!(cleanup_artifacts(&config).unwrap(), 0);
        assert_eq!(count(&config, "antivirus_blobs"), 1);
        drop(copy);
        assert_eq!(cleanup_artifacts(&config).unwrap(), 1);
        assert_eq!(count(&config, "antivirus_blobs"), 0);
    }
    #[test]
    fn retained_private_source_is_the_scanned_inode_and_keeps_its_reservation() {
        let (_dir, config, _ns) = fixture();
        install(&config, &fake_clamd("stream: OK\0"));
        let mut artifact = scan_private_source(&config, &source(&config)).unwrap();
        fs::write(source(&config), CHANGED).unwrap();
        let mut bytes = Vec::new();
        artifact.file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, SAMPLE);
        assert_eq!(artifact.digest, hex::encode(Sha256::digest(SAMPLE)));
        assert_eq!(cleanup_artifacts(&config).unwrap(), 0);
        assert_eq!(count(&config, "antivirus_blobs"), 1);
        let active: i64 = db::open_readonly(&config.db)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM antivirus_blobs WHERE state='staging'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(active, 0, "a retained bearer source does not occupy an active scanner slot");
        drop(artifact);
        assert_eq!(cleanup_artifacts(&config).unwrap(), 1);
    }
    #[test]
    fn independently_opened_bearer_readers_do_not_share_a_seek_cursor() {
        let (_dir, config, _ns) = fixture();
        install(&config, &fake_clamd("stream: OK\0"));
        let mut artifact = scan_private_source(&config, &source(&config)).unwrap();
        artifact.file.seek(SeekFrom::Start(3)).unwrap();
        let mut reader = artifact.independent_reader().unwrap();
        let mut first = [0; 3];
        reader.file.read_exact(&mut first).unwrap();
        assert_eq!(&first, &SAMPLE[..3]);
        assert_eq!(artifact.file.stream_position().unwrap(), 3);
        reader.file.seek(SeekFrom::Start(0)).unwrap();
        assert_eq!(artifact.file.stream_position().unwrap(), 3);
        drop(artifact);
        assert_eq!(cleanup_artifacts(&config).unwrap(), 0);
        drop(reader);
        assert_eq!(cleanup_artifacts(&config).unwrap(), 1);
    }

    fn blob_id(config: &Config, namespace: &str, path: &str) -> String {
        db::open_readonly(&config.db)
            .unwrap()
            .query_row(
                "SELECT blob_id FROM antivirus_scans WHERE namespace=? AND path=?",
                params![namespace, path],
                |row| row.get(0),
            )
            .unwrap()
    }
    #[tokio::test]
    async fn pressure_evicts_the_inactive_cold_copy_and_rescans_only_on_demand() {
        let (_dir, config, ns) = fixture();
        install(&config, &fake_clamd("stream: OK\0"));
        scan_one(&config, &ns, "sample.bin").await.unwrap();
        fs::write(config.root.join("homes/u1/hot.bin"), SAMPLE).unwrap();
        install(&config, &fake_clamd("stream: OK\0"));
        scan_one(&config, &ns, "hot.bin").await.unwrap();
        let cold = blob_id(&config, &ns, "sample.bin");
        let hot = blob_id(&config, &ns, "hot.bin");
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE antivirus_blobs SET updated=20 WHERE id=?", params![cold]).unwrap();
        conn.execute("UPDATE antivirus_blobs SET updated=10 WHERE id=?", params![hot]).unwrap();
        drop(conn);
        drop(open_clean_artifact(&config, &ns, "hot.bin").unwrap());
        let reservation = reserve_blob_bounded(&config, None, 1, (SAMPLE.len() * 2) as u64, 2).unwrap();
        assert!(!blob_path(&config, &cold).unwrap().exists());
        assert!(blob_path(&config, &hot).unwrap().exists());
        let cold_state = verdict_for(&config, &ns, "sample.bin").unwrap();
        assert_eq!(cold_state["verdict"], "pending");
        assert_eq!(cold_state["reason"], "artifact-evicted");
        assert_eq!(verdict_for(&config, &ns, "hot.bin").unwrap()["verdict"], "clean");
        assert_eq!(status(&config).unwrap()["counts"], json!({"clean":1,"pending":1}));
        assert_eq!(
            schedule_namespace(&config, &ns).unwrap(),
            0,
            "eviction does not create a background scan/eviction loop"
        );
        drop(reservation);
        for _ in 0..8 {
            assert_eq!(
                crate::public_files::open(&config, &ns, "sample.bin").unwrap_err().to_string(),
                "antivirus-scan-pending"
            );
        }
        let generations: Vec<i64> = db::open_readonly(&config.db)
            .unwrap()
            .prepare("SELECT generation FROM antivirus_queue")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(generations, [1]);
        install(&config, &fake_clamd("stream: OK\0"));
        assert_eq!(process_queue(&config, 1).await.unwrap(), 1);
        assert_eq!(verdict_for(&config, &ns, "sample.bin").unwrap()["verdict"], "clean");
    }
    #[tokio::test]
    async fn a_live_independent_reader_prevents_eviction_and_keeps_bytes_accounted() {
        let (_dir, config, ns) = fixture();
        install(&config, &fake_clamd("stream: OK\0"));
        scan_one(&config, &ns, "sample.bin").await.unwrap();
        let artifact = open_clean_artifact(&config, &ns, "sample.bin").unwrap();
        let mut reader = artifact.independent_reader().unwrap();
        drop(artifact);
        assert_eq!(
            reserve_blob_bounded(&config, None, 1, SAMPLE.len() as u64, 1).err().unwrap().to_string(),
            "antivirus-storage-capacity"
        );
        assert_eq!(storage_usage(&config).unwrap(), (SAMPLE.len() as u64, 1));
        let mut bytes = Vec::new();
        reader.file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, SAMPLE);
        drop(reader);
        let reservation = reserve_blob_bounded(&config, None, 1, SAMPLE.len() as u64, 1).unwrap();
        assert_eq!(storage_usage(&config).unwrap(), (1, 1));
        assert_eq!(verdict_for(&config, &ns, "sample.bin").unwrap()["reason"], "artifact-evicted");
        drop(reservation);
        assert_eq!(storage_usage(&config).unwrap(), (0, 0));
    }
    #[tokio::test]
    async fn evidence_survives_a_later_clean_verdict_and_capacity_pressure() {
        let (_dir, config, ns) = fixture();
        install(&config, &fake_clamd("stream: Eicar-Test-Signature FOUND\0"));
        scan_one(&config, &ns, "sample.bin").await.unwrap();
        let evidence = blob_id(&config, &ns, "sample.bin");
        fs::write(source(&config), CHANGED).unwrap();
        install(&config, &fake_clamd("stream: OK\0"));
        scan_one(&config, &ns, "sample.bin").await.unwrap();
        assert_ne!(blob_id(&config, &ns, "sample.bin"), evidence);
        assert_eq!(cleanup_artifacts(&config).unwrap(), 0);
        assert!(!cleanup_blob(&config, &evidence).unwrap());
        assert_eq!(
            reserve_blob_bounded(&config, None, 1, SAMPLE.len() as u64, 1).err().unwrap().to_string(),
            "antivirus-storage-capacity"
        );
        assert_eq!(storage_usage(&config).unwrap(), (SAMPLE.len() as u64, 1));
        assert_eq!(fs::read(blob_path(&config, &evidence).unwrap()).unwrap(), SAMPLE);
        assert_eq!(fs::read(source(&config)).unwrap(), CHANGED);
        let report = status(&config).unwrap();
        assert_eq!(report["storage"]["retention"]["evidence"], json!({"bytes":SAMPLE.len(),"artifacts":1}));
        assert_eq!(report["retained_evidence"][0]["namespace"], ns);
        assert_eq!(report["retained_evidence"][0]["path"], "sample.bin");
        assert_eq!(report["retained_evidence"][0]["signature"], "Eicar-Test-Signature");
        assert_eq!(report["retained_evidence"][0]["source_retained"], true);
    }
    #[tokio::test]
    async fn missing_clean_file_recovers_the_overcounted_reservation_without_granting_access() {
        let (_dir, config, ns) = fixture();
        install(&config, &fake_clamd("stream: OK\0"));
        scan_one(&config, &ns, "sample.bin").await.unwrap();
        let id = blob_id(&config, &ns, "sample.bin");
        fs::remove_file(blob_path(&config, &id).unwrap()).unwrap();
        assert_eq!(open_clean_artifact(&config, &ns, "sample.bin").unwrap_err().to_string(), "antivirus-scan-pending");
        let reservation = reserve_blob_bounded(&config, None, 1, SAMPLE.len() as u64, 1).unwrap();
        assert_eq!(storage_usage(&config).unwrap(), (1, 1));
        assert_eq!(verdict_for(&config, &ns, "sample.bin").unwrap()["reason"], "artifact-evicted");
        drop(reservation);
        assert_eq!(open_clean_artifact(&config, &ns, "sample.bin").unwrap_err().to_string(), "antivirus-scan-pending");
    }
    #[tokio::test]
    async fn an_access_after_candidate_selection_fences_out_that_stale_eviction() {
        let (_dir, config, ns) = fixture();
        install(&config, &fake_clamd("stream: OK\0"));
        scan_one(&config, &ns, "sample.bin").await.unwrap();
        let id = blob_id(&config, &ns, "sample.bin");
        db::open(&config.db).unwrap().execute("UPDATE antivirus_blobs SET updated=0 WHERE id=?", params![id]).unwrap();
        let reader = open_clean_artifact(&config, &ns, "sample.bin").unwrap();
        drop(reader);
        assert_eq!(evict_clean_blob(&config, &id, 0).unwrap(), None);
        assert_eq!(blob_id(&config, &ns, "sample.bin"), id);
        assert!(open_clean_artifact(&config, &ns, "sample.bin").is_ok());
    }
}
