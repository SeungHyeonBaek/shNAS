//! Antivirus scanning through an installed scanner app.
//!
//! shNAS does not embed a scanning engine. An installed scanner app (ClamAV by
//! default) runs as its own container and speaks the clamd INSTREAM protocol on a
//! loopback or private-network endpoint. This module owns the queue, the verdict
//! store, and quarantine, so a scanner going away degrades scanning without
//! touching file correctness.
//!
//! Source handling mirrors fulltext: the file is opened once with O_NOFOLLOW, the
//! retained handle is what gets streamed, and catalog identity is re-checked
//! afterwards. A symlink swapped in mid-scan therefore cannot cause a verdict to
//! be recorded against the wrong bytes.
use crate::{apps, auth, catalog, config::Config, db, paths, perf};
use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::{fs::{self, File, OpenOptions}, io::{Read, Write}, os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt}, path::{Path, PathBuf}, time::Duration};

/// clamd rejects INSTREAM chunks above its StreamMaxLength; stay well under the
/// common 25 MiB default while still filling the socket efficiently.
const INSTREAM_CHUNK: usize = 32 * 1024;

fn scan_max_bytes() -> u64 {
    std::env::var("NAS_AV_MAX_BYTES").ok().and_then(|v| v.parse().ok()).unwrap_or(2 * 1024 * 1024 * 1024).clamp(1024 * 1024, 64 * 1024 * 1024 * 1024)
}
fn scan_timeout() -> Duration {
    Duration::from_secs(std::env::var("NAS_AV_TIMEOUT_SECONDS").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(120).clamp(5, 3600))
}
fn queue_batch() -> usize {
    std::env::var("NAS_AV_QUEUE_BATCH").ok().and_then(|v| v.parse().ok()).unwrap_or(512).clamp(16, 20_000)
}

/// True when a scanner app is installed and enabled.
///
// Reads the cached capability snapshot rather than the database. Every write
// path consults this, so it has to stay off the critical path of a plain upload.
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
}

fn identity_matches(target: &Target, meta: &fs::Metadata) -> bool {
    meta.is_file()
        && !meta.file_type().is_symlink()
        && i64::try_from(meta.len()).ok() == Some(target.size)
        && i64::try_from(meta.dev()).ok() == Some(target.device)
        && i64::try_from(meta.ino()).ok() == Some(target.inode)
}

/// Queue a path for scanning. Called after a write publishes.
pub fn enqueue(config: &Config, namespace: &str, path: &str, reason: &str) -> Result<()> {
    if !matches!(reason, "upload" | "rescan" | "manual" | "signature-update") { bail!("invalid-antivirus-reason") }
    // With no scanner installed there is nothing to drain the queue, so writing to
    // it would only cost an fsync on every upload and grow a table nobody reads.
    if !enabled(config) { return Ok(()) }
    let conn = db::open(&config.db)?;
    conn.execute(
        "INSERT INTO antivirus_queue(namespace,path,reason,attempts,enqueued) VALUES(?,?,?,0,?) ON CONFLICT(namespace,path) DO UPDATE SET reason=excluded.reason,enqueued=excluded.enqueued",
        params![namespace, path, reason, auth::now()],
    )?;
    Ok(())
}

/// Queue a scan inside a transaction the caller already opened.
///
/// `mark_dirty` runs on the critical path of every upload and already pays one
/// commit. Enqueueing separately would add a second commit, and therefore a
/// second fsync, to every write; folding the insert into the existing transaction
/// makes scan bookkeeping free for the write path.
pub fn enqueue_in(tx: &rusqlite::Transaction<'_>, namespace: &str, path: &str, reason: &str, now: i64) -> Result<()> {
    if !matches!(reason, "upload" | "rescan" | "manual" | "signature-update") { bail!("invalid-antivirus-reason") }
    tx.execute(
        "INSERT INTO antivirus_queue(namespace,path,reason,attempts,enqueued) VALUES(?,?,?,0,?) ON CONFLICT(namespace,path) DO UPDATE SET reason=excluded.reason,enqueued=excluded.enqueued",
        params![namespace, path, reason, now],
    )?;
    Ok(())
}

/// Queue every catalogued file in a namespace whose recorded verdict is stale.
pub fn schedule_namespace(config: &Config, namespace: &str) -> Result<usize> {
    let conn = db::open(&config.db)?;
    let rows = {
        let mut statement = conn.prepare(
            "SELECT f.path FROM file_catalog f LEFT JOIN antivirus_scans s ON s.namespace=f.namespace AND s.path=f.path WHERE f.namespace=? AND f.deleted=0 AND f.directory=0 AND (s.id IS NULL OR s.size<>f.size OR s.inode<>f.inode OR s.device<>f.device OR s.modified_ns<>f.modified_ns) LIMIT ?",
        )?;
        statement.query_map(params![namespace, queue_batch() as i64], |r| r.get::<_, String>(0))?.filter_map(Result::ok).collect::<Vec<_>>()
    };
    drop(conn);
    let mut queued = 0usize;
    for path in rows {
        enqueue(config, namespace, &path, "rescan")?;
        queued += 1;
    }
    Ok(queued)
}

fn record(config: &Config, target: &Target, verdict: &Verdict, engine: &str, quarantine: Option<&Path>) -> Result<()> {
    let (kind, signature, detail) = match verdict {
        Verdict::Clean => ("clean", String::new(), String::new()),
        Verdict::Infected { signature } => ("infected", signature.clone(), String::new()),
        Verdict::Skipped { reason } => ("skipped", String::new(), reason.clone()),
    };
    let quarantine_path = quarantine.map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let conn = db::open(&config.db)?;
    conn.execute(
        "INSERT INTO antivirus_scans(namespace,path,size,device,inode,modified_ns,digest,verdict,signature,engine,quarantined,quarantine_path,detail,scanned) VALUES(?,?,?,?,?,?,'',?,?,?,?,?,?,?) ON CONFLICT(namespace,path) DO UPDATE SET size=excluded.size,device=excluded.device,inode=excluded.inode,modified_ns=excluded.modified_ns,verdict=excluded.verdict,signature=excluded.signature,engine=excluded.engine,quarantined=excluded.quarantined,quarantine_path=excluded.quarantine_path,detail=excluded.detail,scanned=excluded.scanned",
        params![target.namespace, target.path, target.size, target.device, target.inode, target.modified_ns,
                kind, signature, engine, quarantine.is_some() as i64, quarantine_path, detail, auth::now()],
    )?;
    Ok(())
}

/// Stream an already-open handle to clamd using INSTREAM.
///
/// Takes the retained handle rather than a path so the bytes scanned are exactly
/// the bytes that were opened, even if the name is replaced concurrently.
fn instream(endpoint: &str, mut file: File) -> Result<Verdict> {
    use std::net::TcpStream;
    let mut stream = TcpStream::connect(endpoint).context("antivirus-unavailable")?;
    stream.set_read_timeout(Some(scan_timeout()))?;
    stream.set_write_timeout(Some(scan_timeout()))?;
    stream.write_all(b"zINSTREAM\0")?;
    let mut buffer = vec![0u8; INSTREAM_CHUNK];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 { break }
        stream.write_all(&(read as u32).to_be_bytes())?;
        stream.write_all(&buffer[..read])?;
    }
    stream.write_all(&0u32.to_be_bytes())?;
    stream.flush()?;
    let mut reply = String::new();
    stream.take(4096).read_to_string(&mut reply)?;
    let reply = reply.trim().trim_end_matches('\0').trim();
    if let Some(rest) = reply.strip_suffix(" FOUND") {
        let signature: String = rest.rsplit(':').next().unwrap_or("unknown").trim().chars().take(200).collect();
        Ok(Verdict::Infected { signature })
    } else if reply.ends_with("OK") {
        Ok(Verdict::Clean)
    } else if reply.contains("size limit exceeded") {
        Ok(Verdict::Skipped { reason: "engine-size-limit".into() })
    } else {
        bail!("antivirus-protocol-error")
    }
}

fn quarantine_root(config: &Config) -> PathBuf { config.root.join(".quarantine") }

/// Move an infected file out of the user tree.
///
/// The move is a rename inside the same filesystem, so the payload never passes
/// through this process again. The original relative path is preserved in the
/// quarantined name so an operator can see what was hit.
fn quarantine(config: &Config, target: &Target, source: &Path) -> Result<PathBuf> {
    let base = quarantine_root(config).join(&target.namespace);
    fs::create_dir_all(&base)?;
    // Both levels are tightened explicitly. create_dir_all applies the process
    // umask, which on this appliance leaves a namespace directory group and
    // world readable; quarantined malware should be reachable only by the owner.
    fs::set_permissions(quarantine_root(config), fs::Permissions::from_mode(0o700))?;
    fs::set_permissions(&base, fs::Permissions::from_mode(0o700))?;
    let stamped = format!("{}-{}", auth::now(), target.path.replace('/', "_"));
    let mut name: String = stamped.chars().take(200).collect();
    if name.is_empty() { name = format!("{}-quarantined", auth::now()) }
    let destination = base.join(name);
    fs::rename(source, &destination).context("quarantine-move-failed")?;
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o600))?;
    Ok(destination)
}

/// Scan one file and store the verdict.
///
/// Identity comes from the opened handle, not from the catalog. The catalog is
/// written asynchronously after an upload publishes, so requiring a row here would
/// silently skip exactly the files that were just written: the ones most worth
/// scanning. The handle is the authority for what was scanned, and the catalog row,
/// when it exists, only contributes the recorded size for the too-large check.
pub async fn scan_one(config: &Config, namespace: &str, path: &str) -> Result<Verdict> {
    let endpoint = require_scanner(config)?;
    let root = catalog::namespace_root(config, namespace)?;
    let source = paths::safe_path(&root, path)?;

    // A path that no longer exists is not an error. Files are created and removed
    // constantly, and a queued entry for something already gone should retire
    // quietly rather than burn retries and land as a permanent error verdict.
    let retained = match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&source) {
        Ok(handle) => handle,
        Err(failure) => {
            return match failure.kind() {
                std::io::ErrorKind::NotFound => Ok(Verdict::Skipped { reason: "gone".into() }),
                // ELOOP: the name is a symlink. Refusing is the point; following it
                // would let a verdict, and a quarantine move, reach outside the tree.
                _ => Ok(Verdict::Skipped { reason: "unreadable".into() }),
            };
        }
    };

    let before = retained.metadata()?;
    if !before.is_file() { return Ok(Verdict::Skipped { reason: "not-a-file".into() }) }
    let target = Target {
        namespace: namespace.to_owned(),
        path: path.to_owned(),
        size: i64::try_from(before.len()).unwrap_or(i64::MAX),
        device: i64::try_from(before.dev()).unwrap_or_default(),
        inode: i64::try_from(before.ino()).unwrap_or_default(),
        modified_ns: before.mtime().saturating_mul(1_000_000_000).saturating_add(before.mtime_nsec()),
    };
    if before.len() > scan_max_bytes() {
        let skipped = Verdict::Skipped { reason: "too-large".into() };
        record(config, &target, &skipped, "", None)?;
        return Ok(skipped);
    }

    let clone = retained.try_clone()?;
    let endpoint_owned = endpoint.clone();
    let verdict = tokio::task::spawn_blocking(move || instream(&endpoint_owned, clone)).await??;

    // Re-check identity before acting. The handle cannot change underneath us, but
    // the name can be repointed at other bytes mid-scan; acting on the name without
    // this check would let an attacker attach a clean verdict to a swapped-in file,
    // or have an unrelated file quarantined on this one's behalf.
    let after = retained.metadata()?;
    let Ok(visible) = fs::symlink_metadata(&source) else { return Ok(Verdict::Skipped { reason: "gone".into() }) };
    if !identity_matches(&target, &after) || !identity_matches(&target, &visible) {
        return Ok(Verdict::Skipped { reason: "changed-during-scan".into() });
    }

    let mut quarantined = None;
    if matches!(verdict, Verdict::Infected { .. }) && std::env::var("NAS_AV_QUARANTINE").map(|v| v != "0").unwrap_or(true) {
        quarantined = Some(quarantine(config, &target, &source)?);
        let _ = catalog::mark_dirty(config, namespace, path, "delete", None);
    }
    record(config, &target, &verdict, "clamav", quarantined.as_deref())?;
    perf::antivirus_scanned();
    if matches!(verdict, Verdict::Infected { .. }) { perf::antivirus_infected(); }
    Ok(verdict)
}

/// Drain up to `limit` queued entries.
pub async fn process_queue(config: &Config, limit: usize) -> Result<usize> {
    if !enabled(config) { return Ok(0) }
    let mut done = 0usize;
    while done < limit {
        let conn = db::open(&config.db)?;
        let next = conn.query_row(
            "SELECT id,namespace,path,attempts FROM antivirus_queue ORDER BY enqueued,id LIMIT 1",
            [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?)),
        ).optional()?;
        drop(conn);
        let Some((id, namespace, path, attempts)) = next else { break };
        match scan_one(config, &namespace, &path).await {
            Ok(_) => {
                let conn = db::open(&config.db)?;
                conn.execute("DELETE FROM antivirus_queue WHERE id=?", params![id])?;
            }
            Err(error) => {
                let text = error.to_string();
                let conn = db::open(&config.db)?;
                // Three attempts, then park the entry as an error verdict so one
                // permanently unreadable file cannot block the queue head forever.
                if attempts >= 2 {
                    conn.execute("DELETE FROM antivirus_queue WHERE id=?", params![id])?;
                    conn.execute(
                        "INSERT INTO antivirus_scans(namespace,path,size,device,inode,modified_ns,digest,verdict,signature,engine,quarantined,quarantine_path,detail,scanned) VALUES(?,?,0,0,0,0,'','error','','clamav',0,'',?,?) ON CONFLICT(namespace,path) DO UPDATE SET verdict='error',detail=excluded.detail,scanned=excluded.scanned",
                        params![namespace, path, text.chars().take(500).collect::<String>(), auth::now()],
                    )?;
                } else {
                    conn.execute("UPDATE antivirus_queue SET attempts=attempts+1 WHERE id=?", params![id])?;
                }
                // A scanner that is down should stop the drain rather than burn
                // attempts on every queued path.
                if text.contains("unavailable") { break }
            }
        }
        done += 1;
    }
    Ok(done)
}

/// Endpoint of the scanner app currently serving scans, for display only.
fn engine_label(config: &Config) -> String {
    crate::apps::endpoint_for(config, "scan.files").unwrap_or_default()
}
/// Admin facing summary.
pub fn status(config: &Config) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let mut counts = serde_json::Map::new();
    {
        let mut statement = conn.prepare("SELECT verdict,count(*) FROM antivirus_scans GROUP BY verdict ORDER BY verdict")?;
        for row in statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (k, v) = row?;
            counts.insert(k, json!(v));
        }
    }
    let queued: i64 = conn.query_row("SELECT count(*) FROM antivirus_queue", [], |r| r.get(0))?;
    let conn_quarantined: i64 = conn.query_row("SELECT count(*) FROM antivirus_scans WHERE quarantined=1", [], |r| r.get(0))?;
    let infected = {
        let mut statement = conn.prepare("SELECT namespace,path,signature,quarantined,quarantine_path,scanned FROM antivirus_scans WHERE verdict='infected' ORDER BY scanned DESC LIMIT 50")?;
        statement.query_map([], |r| Ok(json!({
            "namespace": r.get::<_, String>(0)?, "path": r.get::<_, String>(1)?, "signature": r.get::<_, String>(2)?,
            "quarantined": r.get::<_, i64>(3)? != 0, "quarantine_path": r.get::<_, String>(4)?, "scanned": r.get::<_, i64>(5)?
        })))?.filter_map(Result::ok).collect::<Vec<_>>()
    };
    drop(conn);
    let quarantined: i64 = conn_quarantined;
    // `recent` and `infected` carry the same rows: the UI reads one name and the
    // existing API contract keeps the other.
    Ok(json!({"v": 1, "enabled": enabled(config), "engine": engine_label(config), "counts": counts,
        "queued": queued, "quarantined": quarantined, "recent": infected.clone(), "infected": infected}))
}

/// Verdict for one path, so the UI can badge a file.
pub fn verdict_for(config: &Config, namespace: &str, path: &str) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let row = conn.query_row(
        "SELECT verdict,signature,quarantined,scanned FROM antivirus_scans WHERE namespace=? AND path=?",
        params![namespace, path],
        |r| Ok(json!({"verdict": r.get::<_, String>(0)?, "signature": r.get::<_, String>(1)?, "quarantined": r.get::<_, i64>(2)? != 0, "scanned": r.get::<_, i64>(3)?})),
    ).optional()?;
    Ok(row.unwrap_or_else(|| json!({"verdict": "unscanned"})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn fixture() -> (tempfile::TempDir, Config, String) {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        let namespace = "home:u1".to_owned();
        let root = config.root.join("homes/u1");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("sample.bin"), b"harmless payload").unwrap();
        let meta = fs::metadata(root.join("sample.bin")).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute(
            "INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('u1','u1','user','x',0,'active',1)",
            [],
        ).unwrap();
        conn.execute(
            "INSERT INTO file_catalog(namespace,path,parent,name,name_fold,directory,size,modified_ns,ctime_ns,device,inode,mime,search_text,deleted,updated) VALUES(?,?,'',?,?,0,?,?,?,?,?,?,'',0,?)",
            params![namespace, "sample.bin", "sample.bin", "sample.bin", meta.len() as i64, 1i64, 1i64, meta.dev() as i64, meta.ino() as i64, "application/octet-stream", auth::now()],
        ).unwrap();
        drop(conn);
        (dir, config, namespace)
    }

    /// Stand-in clamd that answers every INSTREAM with one fixed reply.
    ///
    /// The reply is only sent after the zero-length chunk that terminates
    /// INSTREAM, so the test exercises the same handshake as the real daemon
    /// instead of racing the client's write loop.
    fn fake_clamd(reply: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(8) {
                let Ok(mut stream) = stream else { continue };
                let mut pending: Vec<u8> = Vec::new();
                let mut sink = [0u8; 8192];
                // Consume `zINSTREAM\0`, then length-prefixed chunks until a
                // zero length announces the end of the payload.
                let mut saw_command = false;
                let mut terminated = false;
                while !terminated {
                    match stream.read(&mut sink) {
                        Ok(0) => break,
                        Ok(read) => pending.extend_from_slice(&sink[..read]),
                        Err(_) => break,
                    }
                    loop {
                        if !saw_command {
                            match pending.iter().position(|b| *b == 0) {
                                Some(at) => { pending.drain(..=at); saw_command = true }
                                None => break,
                            }
                        }
                        if pending.len() < 4 { break }
                        let length = u32::from_be_bytes([pending[0], pending[1], pending[2], pending[3]]) as usize;
                        if length == 0 { terminated = true; break }
                        if pending.len() < 4 + length { break }
                        pending.drain(..4 + length);
                    }
                }
                let _ = stream.write_all(reply.as_bytes());
                let _ = stream.flush();
            }
        });
        endpoint
    }

    #[test]
    fn scanning_stays_off_until_a_scanner_app_is_installed() {
        let (_dir, config, _ns) = fixture();
        assert!(!enabled(&config), "no scanner app means no scanning");
        assert!(require_scanner(&config).is_err());
    }

    #[test]
    fn queue_dedupes_per_path_and_rejects_unknown_reasons() {
        let (_dir, config, namespace) = fixture();
        // Queueing is a no-op without a scanner, so install one before asserting rows.
        apps::install_for_test(&config, "clamav", "127.0.0.1:1").unwrap();
        enqueue(&config, &namespace, "sample.bin", "upload").unwrap();
        enqueue(&config, &namespace, "sample.bin", "rescan").unwrap();
        let conn = db::open_readonly(&config.db).unwrap();
        assert_eq!(conn.query_row("SELECT count(*) FROM antivirus_queue", [], |r| r.get::<_, i64>(0)).unwrap(), 1, "one row per path");
        assert_eq!(conn.query_row("SELECT reason FROM antivirus_queue", [], |r| r.get::<_, String>(0)).unwrap(), "rescan", "latest reason wins");
        drop(conn);
        assert!(enqueue(&config, &namespace, "sample.bin", "bogus").is_err());
    }

    #[tokio::test]
    async fn clean_verdict_is_recorded_and_leaves_the_file_in_place() {
        let (_dir, config, namespace) = fixture();
        let endpoint = fake_clamd("stream: OK\0");
        apps::install_for_test(&config, "clamav", &endpoint).unwrap();
        assert_eq!(scan_one(&config, &namespace, "sample.bin").await.unwrap(), Verdict::Clean);
        assert!(config.root.join("homes/u1/sample.bin").exists(), "a clean file is untouched");
        assert_eq!(verdict_for(&config, &namespace, "sample.bin").unwrap()["verdict"], "clean");
    }

    #[tokio::test]
    async fn infected_file_is_quarantined_out_of_the_user_tree() {
        let (_dir, config, namespace) = fixture();
        let endpoint = fake_clamd("stream: Eicar-Test-Signature FOUND\0");
        apps::install_for_test(&config, "clamav", &endpoint).unwrap();
        let verdict = scan_one(&config, &namespace, "sample.bin").await.unwrap();
        assert_eq!(verdict, Verdict::Infected { signature: "Eicar-Test-Signature".into() });
        assert!(!config.root.join("homes/u1/sample.bin").exists(), "the payload must leave the user tree");
        let stored = verdict_for(&config, &namespace, "sample.bin").unwrap();
        assert_eq!(stored["verdict"], "infected");
        assert_eq!(stored["quarantined"], true);
        assert_eq!(fs::read_dir(quarantine_root(&config).join(&namespace)).unwrap().count(), 1, "exactly one quarantined artefact");
        // Quarantined malware must not be readable by anyone but the owner, at
        // either level of the path.
        let dir_mode = fs::metadata(quarantine_root(&config).join(&namespace)).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "quarantine namespace directory is private");
        let root_mode = fs::metadata(quarantine_root(&config)).unwrap().permissions().mode() & 0o777;
        assert_eq!(root_mode, 0o700, "quarantine root is private");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlink_swap_cannot_produce_a_verdict_for_foreign_bytes() {
        use std::os::unix::fs::symlink;
        let (dir, config, namespace) = fixture();
        let endpoint = fake_clamd("stream: OK\0");
        apps::install_for_test(&config, "clamav", &endpoint).unwrap();
        let source = config.root.join("homes/u1/sample.bin");
        let outside = dir.path().join("outside.bin");
        fs::write(&outside, b"external bytes").unwrap();
        fs::remove_file(&source).unwrap();
        symlink(&outside, &source).unwrap();
        // Path resolution refuses a symlinked component before the file is ever
        // opened, so containment holds one layer earlier than the O_NOFOLLOW open.
        // Either outcome is acceptable as long as no verdict is recorded and the
        // outside file is untouched, so accept a refusal or a skip and assert both
        // of those properties.
        match scan_one(&config, &namespace, "sample.bin").await {
            Ok(verdict) => assert!(matches!(verdict, Verdict::Skipped { .. }), "a symlinked source must not be scanned"),
            Err(failure) => assert!(failure.to_string().contains("outside-root"), "unexpected failure: {failure}"),
        }
        assert_eq!(verdict_for(&config, &namespace, "sample.bin").unwrap()["verdict"], "unscanned");
        assert!(outside.exists(), "the outside file must never be quarantined");
        assert_eq!(fs::read(&outside).unwrap(), b"external bytes", "the outside file must not be altered");
    }

    #[tokio::test]
    async fn oversized_files_are_skipped_without_contacting_the_engine() {
        let (_dir, config, namespace) = fixture();
        // Port 1 is unusable, so reaching the engine at all would fail the test.
        apps::install_for_test(&config, "clamav", "127.0.0.1:1").unwrap();
        // Size now comes from the file itself, so lower the cap instead of editing
        // a catalog row. Serialised because the cap is read from the environment.
        // A sparse file past the default 2 GiB cap. set_len allocates no blocks, so
        // this costs nothing on disk and avoids mutating process environment,
        // which is unsafe in this edition and would race parallel tests.
        let big = config.root.join("homes/u1/huge.bin");
        let handle = fs::File::create(&big).unwrap();
        handle.set_len(3 * 1024 * 1024 * 1024).unwrap();
        drop(handle);
        let verdict = scan_one(&config, &namespace, "huge.bin").await.unwrap();
        assert!(matches!(verdict, Verdict::Skipped { .. }), "an oversized file must not reach the engine");
    }

    /// A file that was just written has no catalog row yet, because the catalog is
    /// reconciled asynchronously. Those are the files most worth scanning, so the
    /// scanner must not depend on the row existing.
    #[tokio::test]
    async fn a_file_with_no_catalog_row_is_still_scanned() {
        let (_dir, config, namespace) = fixture();
        let endpoint = fake_clamd("stream: Eicar-Test-Signature FOUND\0");
        apps::install_for_test(&config, "clamav", &endpoint).unwrap();
        let fresh = config.root.join("homes/u1/uncatalogued.bin");
        fs::write(&fresh, b"freshly uploaded bytes").unwrap();
        let verdict = scan_one(&config, &namespace, "uncatalogued.bin").await.unwrap();
        assert_eq!(verdict, Verdict::Infected { signature: "Eicar-Test-Signature".into() });
        assert!(!fresh.exists(), "an infected upload must leave the user tree");
    }

    /// A queued path that has since been deleted should retire quietly instead of
    /// being retried three times and parked as a permanent error.
    #[tokio::test]
    async fn a_deleted_path_retires_from_the_queue_without_an_error_verdict() {
        let (_dir, config, namespace) = fixture();
        let endpoint = fake_clamd("stream: OK\0");
        apps::install_for_test(&config, "clamav", &endpoint).unwrap();
        enqueue(&config, &namespace, "already-gone.bin", "upload").unwrap();
        let drained = process_queue(&config, 10).await.unwrap();
        assert_eq!(drained, 1);
        let conn = db::open_readonly(&config.db).unwrap();
        assert_eq!(conn.query_row("SELECT count(*) FROM antivirus_queue", [], |r| r.get::<_, i64>(0)).unwrap(), 0, "the entry is retired");
        assert_eq!(conn.query_row("SELECT count(*) FROM antivirus_scans WHERE verdict='error'", [], |r| r.get::<_, i64>(0)).unwrap(), 0, "a missing file is not an error");
    }
    #[tokio::test]
    async fn a_down_scanner_stops_the_drain_and_keeps_the_entry_queued() {
        let (_dir, config, namespace) = fixture();
        apps::install_for_test(&config, "clamav", "127.0.0.1:1").unwrap();
        enqueue(&config, &namespace, "sample.bin", "upload").unwrap();
        let drained = process_queue(&config, 10).await.unwrap();
        assert_eq!(drained, 0, "the drain stops before counting work it could not do");
        let conn = db::open_readonly(&config.db).unwrap();
        assert_eq!(conn.query_row("SELECT count(*) FROM antivirus_queue", [], |r| r.get::<_, i64>(0)).unwrap(), 1, "work is not lost when the engine is down");
    }
}

