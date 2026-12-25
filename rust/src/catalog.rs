use crate::{auth, config::Config, content_identity, db, files, fulltext, jobs, paths, perf};
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use once_cell::sync::Lazy;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self},
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use std::{
    hash::{Hash, Hasher},
    sync::Mutex,
};
use subtle::ConstantTimeEq;

pub fn migrate_incremental(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    tx.execute_batch(include_str!("schema78_catalog.sql"))?;
    Ok(())
}

#[derive(Clone)]
struct Entry {
    path: String,
    parent: String,
    name: String,
    name_fold: String,
    directory: bool,
    size: u64,
    modified_ns: i64,
    ctime_ns: i64,
    device: u64,
    inode: u64,
    mime: String,
    search_text: String,
    text_state: String,
}

fn ns_time(sec: i64, nsec: i64) -> i64 {
    sec.saturating_mul(1_000_000_000).saturating_add(nsec)
}

fn visible_path(path: &Path) -> bool {
    !paths::reserved_scope_path(path)
}

fn text_limit() -> u64 {
    std::env::var("NAS_CATALOG_TEXT_LIMIT").ok().and_then(|v| v.parse().ok()).unwrap_or(65_536).clamp(4096, 262_144)
}

fn text_searchable(path: &Path, size: u64) -> bool {
    if size > text_limit() {
        return false;
    }
    matches!(
        path.extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase().as_str(),
        "txt"
            | "md"
            | "log"
            | "csv"
            | "tsv"
            | "json"
            | "yml"
            | "yaml"
            | "xml"
            | "ini"
            | "conf"
            | "toml"
            | "sql"
            | "js"
            | "mjs"
            | "ts"
            | "py"
            | "java"
            | "c"
            | "cc"
            | "cpp"
            | "h"
            | "hpp"
            | "go"
            | "rs"
            | "rb"
            | "php"
            | "sh"
            | "css"
            | "html"
            | "htm"
    )
}

pub(crate) fn fold_text(value: &str) -> String {
    icu_normalizer::ComposingNormalizer::new_nfc().normalize(value).to_lowercase()
}
fn search_text(path: &Path, expected: &fs::Metadata) -> (String, String) {
    if !text_searchable(path, expected.len()) {
        return (String::new(), "unread".into());
    }
    let result = (|| -> Result<String> {
        let file = content_identity::open_nofollow(path)?;
        if !content_identity::same_metadata(expected, &file.metadata()?) {
            bail!("catalog-source-changed")
        }
        let mut data = Vec::with_capacity(expected.len().min(text_limit()) as usize);
        (&file).take(text_limit().saturating_add(1)).read_to_end(&mut data)?;
        if data.len() as u64 != expected.len()
            || !content_identity::same_metadata(expected, &file.metadata()?)
            || !content_identity::same_metadata(expected, &fs::symlink_metadata(path)?)
        {
            bail!("catalog-source-changed")
        }
        Ok(fold_text(&String::from_utf8_lossy(&data)))
    })();
    match result {
        Ok(text) => {
            let state = if text.is_empty() { "empty" } else { "ready" };
            (text, state.into())
        }
        Err(_) => (String::new(), "error".into()),
    }
}

fn entry(path: &Path, root: &Path, include_text: bool) -> Result<Entry> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || (!meta.is_file() && !meta.is_dir()) {
        bail!("catalog-unsupported-file");
    }
    let relative = files::rel(path, root)?;
    let parent = path.parent().and_then(|p| files::rel(p, root).ok()).unwrap_or_else(|| ".".to_owned());
    let name = path.file_name().and_then(|v| v.to_str()).context("catalog-invalid-name")?.to_owned();
    let modified_ns = ns_time(meta.mtime(), meta.mtime_nsec());
    let ctime_ns = ns_time(meta.ctime(), meta.ctime_nsec());
    let mime = if meta.is_dir() { "inode/directory".to_owned() } else { files::mime_for(&name) };
    let (body, text_state) =
        if include_text && meta.is_file() { search_text(path, &meta) } else { (String::new(), "unread".into()) };
    Ok(Entry {
        path: relative,
        parent,
        name_fold: fold_text(&name),
        name,
        directory: meta.is_dir(),
        size: if meta.is_file() { meta.len() } else { 0 },
        modified_ns,
        ctime_ns,
        device: meta.dev(),
        inode: meta.ino(),
        mime,
        search_text: body,
        text_state,
    })
}

fn terms(row: &Entry) -> Vec<String> {
    terms_of(&row.name_fold, &row.path, &row.search_text)
}
fn terms_of(name_fold: &str, path: &str, search_text: &str) -> Vec<String> {
    let mut terms = std::collections::BTreeSet::new();
    for source in [name_fold, path, search_text] {
        for token in source.split(|c: char| !c.is_alphanumeric()).filter(|v| v.chars().count() >= 2) {
            terms.insert(fold_text(token));
            if terms.len() >= 256 {
                return terms.into_iter().collect();
            }
        }
    }
    terms.into_iter().collect()
}
/// Leaves only the words of its name and folder for a file.
pub(crate) fn keep_name_words(conn: &rusqlite::Connection, namespace: &str, path: &str) -> Result<()> {
    conn.prepare_cached("DELETE FROM catalog_terms WHERE namespace=? AND path=?")?.execute(params![namespace, path])?;
    let mut insert = conn.prepare_cached("INSERT OR IGNORE INTO catalog_terms(namespace,token,path) VALUES(?,?,?)")?;
    for token in terms_of(&fold_text(path.rsplit('/').next().unwrap_or(path)), path, "") {
        insert.execute(params![namespace, token, path])?;
    }
    Ok(())
}

fn upsert(
    tx: &rusqlite::Transaction<'_>,
    namespace: &str,
    row: &Entry,
    now: i64,
    sequence: i64,
    allow_restore: bool,
) -> Result<()> {
    // One logical object keeps its ID across replacement writes. A previously
    // tombstoned inode can recover that ID after a rename/restore; hardlinks at
    // two live paths remain two entries. Versions conservatively include ctime.
    let previous=tx.prepare_cached("SELECT file_id,content_version,size,modified_ns,ctime_ns,device,inode,directory,search_text,search_text_state,deleted,content_pending FROM file_catalog WHERE namespace=? AND path=?")?.query_row(params![namespace,row.path],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,r.get::<_,i64>(5)?,r.get::<_,i64>(6)?,r.get::<_,bool>(7)?,r.get::<_,String>(8)?,r.get::<_,String>(9)?,r.get::<_,bool>(10)?,r.get::<_,bool>(11)?))).optional()?;
    let same = previous.as_ref().is_some_and(|p| {
        !p.10
            && p.2 == row.size as i64
            && p.3 == row.modified_ns
            && p.4 == row.ctime_ns
            && p.5 == row.device as i64
            && p.6 == row.inode as i64
            && p.7 == row.directory
    });
    let restored = if previous.is_none() && allow_restore {
        tx.prepare_cached("SELECT file_id,MAX(content_version) FROM file_catalog old WHERE namespace=? AND device=? AND inode=? AND size=? AND modified_ns=? AND directory=? AND deleted=1 AND NOT EXISTS(SELECT 1 FROM file_catalog live WHERE live.namespace=old.namespace AND live.file_id=old.file_id AND live.deleted=0) HAVING COUNT(DISTINCT file_id)=1")?.query_row(params![namespace,row.device as i64,row.inode as i64,row.size as i64,row.modified_ns,row.directory],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?))).optional()?
    } else {
        None
    };
    let legacy = if previous.is_none() {
        if let Some(owner) = namespace.strip_prefix("home:") {
            tx.prepare_cached(
                "SELECT file_id FROM sync_objects WHERE owner_id=? AND scope='home' AND path=? AND deleted=0",
            )?
            .query_row(params![owner, row.path], |r| r.get::<_, String>(0))
            .optional()?
        } else {
            None
        }
    } else {
        None
    };
    let id = previous
        .as_ref()
        .map(|p| p.0.clone())
        .or(legacy)
        .or_else(|| restored.as_ref().map(|p| p.0.clone()))
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| crate::security::random_token(16));
    let version = previous
        .as_ref()
        .map(|p| if same || p.11 { p.1 } else { p.1.saturating_add(1) })
        .or_else(|| restored.map(|p| p.1.saturating_add(1)))
        .unwrap_or(1);
    let (body, state) = if same && row.text_state == "unread" {
        let p = previous.as_ref().unwrap();
        (p.8.clone(), p.9.clone())
    } else {
        (row.search_text.clone(), row.text_state.clone())
    };
    tx.prepare_cached("INSERT INTO file_catalog(namespace,path,parent,name,name_fold,directory,size,modified_ns,ctime_ns,device,inode,mime,search_text,search_text_state,file_id,content_version,observed_seq,deleted,updated) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,0,?)
        ON CONFLICT(namespace,path) DO UPDATE SET parent=excluded.parent,name=excluded.name,name_fold=excluded.name_fold,directory=excluded.directory,size=excluded.size,modified_ns=excluded.modified_ns,ctime_ns=excluded.ctime_ns,device=excluded.device,inode=excluded.inode,mime=excluded.mime,search_text=excluded.search_text,search_text_state=excluded.search_text_state,file_id=excluded.file_id,content_version=excluded.content_version,observed_seq=excluded.observed_seq,content_pending=0,deleted=0,updated=excluded.updated")?
        .execute(params![namespace,row.path,row.parent,row.name,row.name_fold,row.directory as i64,i64::try_from(row.size)?,row.modified_ns,row.ctime_ns,i64::try_from(row.device)?,i64::try_from(row.inode)?,row.mime,body,state,id,version,sequence,now])?;
    tx.prepare_cached("DELETE FROM catalog_terms WHERE namespace=? AND path=?")?
        .execute(params![namespace, row.path])?;
    if !row.directory {
        let mut indexed = row.clone();
        indexed.search_text = if state == "ready" { body } else { String::new() };
        for token in terms(&indexed) {
            tx.prepare_cached("INSERT OR IGNORE INTO catalog_terms(namespace,token,path) VALUES(?,?,?)")?
                .execute(params![namespace, token, row.path])?;
        }
    }
    Ok(())
}

fn directory_ttl() -> i64 {
    std::env::var("NAS_CATALOG_DIRECTORY_TTL").ok().and_then(|v| v.parse().ok()).unwrap_or(3).clamp(1, 60)
}

fn scope_ttl() -> i64 {
    std::env::var("NAS_CATALOG_SCOPE_TTL").ok().and_then(|v| v.parse().ok()).unwrap_or(3600).clamp(300, 86400)
}

static REFRESH_LOCKS: Lazy<[Mutex<()>; 64]> = Lazy::new(|| std::array::from_fn(|_| Mutex::new(())));

fn change_sequence(conn: &rusqlite::Connection, namespace: &str) -> Result<i64> {
    Ok(conn
        .query_row("SELECT change_seq FROM catalog_state WHERE namespace=?", params![namespace], |r| r.get(0))
        .optional()?
        .unwrap_or(0))
}
// Authorization remains the caller's responsibility. This check binds an
// observation to the authenticated current namespace location and propagates
// every invalid/activating/changed-root error instead of retrying an old path.
fn assert_observation_root(conn: &rusqlite::Connection, config: &Config, namespace: &str, root: &Path) -> Result<()> {
    let current = crate::namespace_move::resolve_root(conn, config, namespace, root, false)?;
    if current != root {
        bail!("namespace-location-changed")
    }
    Ok(())
}

fn dirty_directory_in(
    tx: &rusqlite::Transaction<'_>,
    namespace: &str,
    path: &str,
    sequence: i64,
    recursive: bool,
) -> Result<()> {
    tx.execute("INSERT INTO catalog_dirty_directories(namespace,path,sequence,recursive) VALUES(?,?,?,?) ON CONFLICT(namespace,path) DO UPDATE SET sequence=MAX(sequence,excluded.sequence),recursive=MAX(recursive,excluded.recursive)",params![namespace,path,sequence,recursive as i64])?;
    tx.execute("UPDATE catalog_directories SET last_scan=0 WHERE namespace=? AND path=?", params![namespace, path])?;
    Ok(())
}
fn tombstone_in(tx: &rusqlite::Transaction<'_>, namespace: &str, path: &str, now: i64) -> Result<usize> {
    let lower = format!("{path}/");
    let upper = format!("{path}0");
    let changed = subtree_execute(
        tx,
        "UPDATE file_catalog SET deleted=1,search_text='',search_text_state='unread',content_pending=0,content_version=content_version+1,updated=?1 WHERE namespace=?2 AND deleted=0 AND",
        now,
        namespace,
        path,
        &lower,
        &upper,
    )?;
    for table in ["catalog_terms", "fulltext_documents", "catalog_directories", "catalog_dirty_directories"] {
        subtree_execute(
            tx,
            &format!("DELETE FROM {table} WHERE ?1=?1 AND namespace=?2 AND"),
            now,
            namespace,
            path,
            &lower,
            &upper,
        )?;
    }
    Ok(changed)
}
/// Runs a statement for one path and its descendants. The exact match and the
/// range are separate statements so SQLite can seek the (namespace,path) key;
/// an OR of both made it scan every row of the namespace on each upload.
fn subtree_execute(
    tx: &rusqlite::Transaction<'_>,
    prefix: &str,
    now: i64,
    namespace: &str,
    path: &str,
    lower: &str,
    upper: &str,
) -> Result<usize> {
    let exact = tx.execute(&format!("{prefix} path=?3"), params![now, namespace, path])?;
    let below = tx.execute(&format!("{prefix} path>=?3 AND path<?4"), params![now, namespace, lower, upper])?;
    Ok(exact + below)
}
fn snapshot_directory(root: &Path, directory: &Path) -> Result<(fs::Metadata, Vec<Entry>)> {
    let before = fs::symlink_metadata(directory)?;
    if !before.is_dir() || before.file_type().is_symlink() {
        bail!("not-directory")
    }
    let mut rows = Vec::new();
    for child in fs::read_dir(directory)? {
        let child = child?;
        if !visible_path(child.path().strip_prefix(root)?) {
            continue;
        }
        let kind = child.file_type()?;
        if kind.is_symlink() || (!kind.is_file() && !kind.is_dir()) {
            continue;
        }
        rows.push(entry(&child.path(), root, false)?);
    }
    let after = fs::symlink_metadata(directory)?;
    if !content_identity::same_metadata(&before, &after) {
        bail!("catalog-observation-changed")
    }
    // The system lists names in no order. Recorded in order, neighbours land on the same database pages.
    rows.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok((after, rows))
}
pub fn refresh_directory(config: &Config, namespace: &str, root: &Path, directory: &Path) -> Result<i64> {
    refresh_directory_observed(config, namespace, root, directory, || Ok(()))
}
pub(crate) fn refresh_directory_observed(
    config: &Config,
    namespace: &str,
    root: &Path,
    directory: &Path,
    observed: impl FnMut() -> Result<()>,
) -> Result<i64> {
    refresh_directory_inner(config, namespace, root, directory, None, observed)
}
/// From this many new entries on, recording them gets a larger page cache of its own.
const MANY_NEW: i64 = 1000;
/// How long one transaction keeps other writers waiting, and the gap that lets one of them in: SQLite
/// asks again after at most 25 ms while it has waited this short.
pub(crate) const WRITER_TURN: std::time::Duration = std::time::Duration::from_millis(100);
pub(crate) const WRITER_PAUSE: std::time::Duration = std::time::Duration::from_millis(25);

/// Whether something in this directory was changed through the NAS, or recorded by somebody else, after `sequence`.
fn changed_since(tx: &rusqlite::Transaction<'_>, namespace: &str, key: &str, sequence: i64) -> Result<bool> {
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM catalog_dirty_directories WHERE namespace=?1 AND sequence>?2 AND (path=?3 OR (recursive=1 AND (path='.' OR (?3>=path||'/' AND ?3<path||'0'))))) OR EXISTS(SELECT 1 FROM catalog_directories WHERE namespace=?1 AND path=?3 AND observed_seq>?2)",params![namespace,sequence,key],|r|r.get(0))?)
}
fn refresh_directory_inner(
    config: &Config,
    namespace: &str,
    root: &Path,
    directory: &Path,
    lease: Option<(&jobs::Job, &str)>,
    mut observed: impl FnMut() -> Result<()>,
) -> Result<i64> {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    config.db.hash(&mut hash);
    namespace.hash(&mut hash);
    directory.hash(&mut hash);
    let _singleflight =
        REFRESH_LOCKS[(hash.finish() % 64) as usize].lock().map_err(|_| anyhow::anyhow!("catalog-busy"))?;
    let key = files::rel(directory, root)?;
    'observe: for _ in 0..4 {
        let meta = fs::symlink_metadata(directory)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            bail!("not-directory")
        }
        let now = auth::now();
        let mut conn = db::open(&config.db)?;
        assert_observation_root(&conn, config, namespace, root)?;
        let sequence = change_sequence(&conn, namespace)?;
        let recorded=conn.query_row("SELECT generation,last_scan,mtime_ns,ctime_ns,device,inode FROM catalog_directories WHERE namespace=? AND path=?",params![namespace,key],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,r.get::<_,i64>(5)?))).optional()?;
        if let Some((generation, last, mtime, ctime, device, inode)) = recorded {
            if last >= now - directory_ttl()
                && mtime == ns_time(meta.mtime(), meta.mtime_nsec())
                && ctime == ns_time(meta.ctime(), meta.ctime_nsec())
                && device == meta.dev() as i64
                && inode == meta.ino() as i64
            {
                return Ok(generation);
            }
        }
        // Every directory enumeration and stat completes before BEGIN IMMEDIATE.
        let (meta, rows) = match snapshot_directory(root, directory) {
            Ok(value) => value,
            Err(error) if error.to_string() == "catalog-observation-changed" => continue,
            Err(error) => return Err(error),
        };
        observed()?;
        let counted: i64 = conn
            .query_row(
                "SELECT item_count FROM catalog_directories WHERE namespace=? AND path=?",
                params![namespace, key],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        if rows.len() as i64 >= counted.saturating_add(MANY_NEW) {
            conn.prepare_catalog_observation()?;
        }
        let mut tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut began = std::time::Instant::now();
        assert_job_lease(&tx, lease)?;
        assert_observation_root(&tx, config, namespace, root)?;
        let recursive: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM catalog_dirty_directories WHERE namespace=? AND path=? AND recursive=1)",
            params![namespace, key],
            |row| row.get(0),
        )?;
        if changed_since(&tx, namespace, &key, sequence)? {
            continue;
        }
        let previous = tx
            .query_row(
                "SELECT generation,observed_seq FROM catalog_directories WHERE namespace=? AND path=?",
                params![namespace, key],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?
            .unwrap_or((0, 0));
        if previous.1 > sequence {
            continue;
        }
        let mut known = std::collections::HashMap::new();
        {
            let mut statement=tx.prepare("SELECT path,size,modified_ns,ctime_ns,device,inode,directory,content_pending FROM file_catalog WHERE namespace=? AND parent=? AND deleted=0")?;
            for result in statement.query_map(params![namespace, key], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, bool>(6)?,
                        r.get::<_, bool>(7)?,
                    ),
                ))
            })? {
                let (path, identity) = result?;
                known.insert(path, identity);
            }
        }
        let present = rows.iter().map(|row| row.path.as_str()).collect::<std::collections::HashSet<_>>();
        let mut changes = 0usize;
        // Retire vanished directory descendants too; a renamed parent cannot
        // leave searchable children under its previous path.
        for gone in known.keys().filter(|path| !present.contains(path.as_str())) {
            changes += tombstone_in(&tx, namespace, gone, now)?;
        }
        // Count potential rename destinations once. Scanning every observed
        // child for each new row made a first 100k-entry listing quadratic.
        // Keep the original identity and exclude already-known paths so an
        // ambiguous pair of new hardlinks cannot claim a tombstoned file ID.
        let mut rename_targets = std::collections::HashMap::new();
        for row in rows.iter().filter(|row| !known.contains_key(&row.path)) {
            *rename_targets.entry((row.device, row.inode, row.size, row.modified_ns)).or_insert(0usize) += 1;
        }
        let mut current_sequence = change_sequence(&tx, namespace)?;
        let mut pending = Vec::new();
        for row in &rows {
            let identity = (
                row.size as i64,
                row.modified_ns,
                row.ctime_ns,
                row.device as i64,
                row.inode as i64,
                row.directory,
                false,
            );
            if row.directory && (recursive || !known.contains_key(&row.path)) {
                dirty_directory_in(&tx, namespace, &row.path, sequence, true)?;
            }
            if known.get(&row.path) != Some(&identity) {
                pending.push(row);
            }
        }
        // Thousands of new files are recorded in several short transactions, so an upload of
        // somebody else does not wait for all of them. Until the last one the directory counts as
        // not listed, and what is recorded already is only skipped if this has to start again.
        let mut shared = false;
        for (index, row) in pending.into_iter().enumerate() {
            if index % 64 == 63 && began.elapsed() >= WRITER_TURN {
                if !shared {
                    tx.execute(
                        "UPDATE catalog_directories SET generation=generation+1,last_scan=0 WHERE namespace=? AND path=?",
                        params![namespace, key],
                    )?;
                    shared = true;
                }
                assert_job_lease(&tx, lease)?;
                tx.commit()?;
                std::thread::sleep(WRITER_PAUSE);
                tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                assert_job_lease(&tx, lease)?;
                assert_observation_root(&tx, config, namespace, root)?;
                if changed_since(&tx, namespace, &key, sequence)? {
                    continue 'observe;
                }
                current_sequence = change_sequence(&tx, namespace)?;
                began = std::time::Instant::now();
            }
            let targets = rename_targets.get(&(row.device, row.inode, row.size, row.modified_ns)).copied().unwrap_or(0);
            upsert(&tx, namespace, row, now, current_sequence, targets <= 1)?;
            changes += 1;
        }
        let folders = rows.iter().filter(|row| row.directory).count();
        // What a reader saw in between counts as a generation of its own.
        let generation =
            if changes == 0 { previous.0.max(1) } else { previous.0.saturating_add(1 + i64::from(shared)) };
        tx.execute("INSERT INTO catalog_directories(namespace,path,generation,last_scan,mtime_ns,ctime_ns,device,inode,observed_seq,updated,item_count,folder_count) VALUES(?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(namespace,path) DO UPDATE SET generation=excluded.generation,last_scan=excluded.last_scan,mtime_ns=excluded.mtime_ns,ctime_ns=excluded.ctime_ns,device=excluded.device,inode=excluded.inode,observed_seq=excluded.observed_seq,updated=excluded.updated,item_count=excluded.item_count,folder_count=excluded.folder_count",params![namespace,key,generation,now,ns_time(meta.mtime(),meta.mtime_nsec()),ns_time(meta.ctime(),meta.ctime_nsec()),meta.dev() as i64,meta.ino() as i64,sequence,now,rows.len() as i64,folders as i64])?;
        tx.execute(
            "DELETE FROM catalog_dirty_directories WHERE namespace=? AND path=? AND sequence<=?",
            params![namespace, key, sequence],
        )?;
        if changes > 0 {
            tx.execute("INSERT INTO core_events(namespace,kind,path,detail,created) VALUES(?,'catalog.directory-refreshed',?,?,?)",params![namespace,key,json!({"changes":changes,"generation":generation,"observed_seq":sequence}).to_string(),now])?;
            perf::core_event();
        }
        assert_job_lease(&tx, lease)?;
        tx.commit()?;
        perf::catalog_directory_scan(rows.len());
        return Ok(generation);
    }
    bail!("catalog-busy")
}

fn assert_job_lease(tx: &rusqlite::Transaction<'_>, lease: Option<(&jobs::Job, &str)>) -> Result<()> {
    if let Some((job, owner)) = lease {
        let owns:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM core_jobs WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>MAX(?,CAST(strftime('%s','now') AS INTEGER)))",params![job.id,owner,job.fence,auth::now()],|row|row.get(0))?;
        if !owns {
            bail!("catalog-job-lease-lost")
        }
    }
    Ok(())
}

pub fn reconcile_namespace(config: &Config, namespace: &str, root: &Path) -> Result<usize> {
    reconcile_namespace_observed(config, namespace, root, None, || Ok(()))
}
pub(crate) fn reconcile_namespace_observed(
    config: &Config,
    namespace: &str,
    root: &Path,
    lease: Option<(&jobs::Job, &str)>,
    observed: impl FnMut() -> Result<()>,
) -> Result<usize> {
    let mut conn = db::open(&config.db)?;
    conn.prepare_catalog_observation()?;
    reconcile_namespace_reusing(&mut conn, config, namespace, root, lease, observed)
}

const CATALOG_STAGE_CLEAR: &str = "DROP TABLE IF EXISTS temp.catalog_stage;DROP TABLE IF EXISTS temp.catalog_term_stage;DROP TABLE IF EXISTS temp.catalog_dir_stage;DROP TABLE IF EXISTS temp.catalog_changed;DROP TABLE IF EXISTS temp.catalog_affected;";
const CATALOG_STAGE_CREATE: &str = "CREATE TEMP TABLE catalog_stage(path TEXT PRIMARY KEY,parent TEXT NOT NULL,name TEXT NOT NULL,name_fold TEXT NOT NULL,directory INTEGER NOT NULL,size INTEGER NOT NULL,modified_ns INTEGER NOT NULL,ctime_ns INTEGER NOT NULL,device INTEGER NOT NULL,inode INTEGER NOT NULL,mime TEXT NOT NULL,search_text TEXT NOT NULL,text_state TEXT NOT NULL);CREATE INDEX temp.catalog_stage_parent_idx ON catalog_stage(parent);CREATE TEMP TABLE catalog_term_stage(token TEXT NOT NULL,path TEXT NOT NULL,PRIMARY KEY(path,token));CREATE TEMP TABLE catalog_dir_stage(path TEXT PRIMARY KEY,modified_ns INTEGER NOT NULL,ctime_ns INTEGER NOT NULL,device INTEGER NOT NULL,inode INTEGER NOT NULL);CREATE TEMP TABLE catalog_changed(path TEXT PRIMARY KEY);CREATE TEMP TABLE catalog_affected(path TEXT PRIMARY KEY);";
const CATALOG_STAGE_BATCH_STATEMENTS: usize = 1024;
const CATALOG_STAGE_BATCH_BYTES: usize = 4 * 1024 * 1024;
const CATALOG_STAGE_BATCH_AGE: std::time::Duration = std::time::Duration::from_millis(250);

enum CatalogStageInsert {
    Directory,
    Entry,
    Term,
}
impl CatalogStageInsert {
    fn sql(&self) -> &'static str {
        match self {
            Self::Directory => "INSERT INTO temp.catalog_dir_stage VALUES(?,?,?,?,?)",
            Self::Entry => "INSERT INTO temp.catalog_stage VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
            Self::Term => "INSERT OR IGNORE INTO temp.catalog_term_stage VALUES(?,?)",
        }
    }
}

// Only these TEMP statements can run through the batch. BEGIN IMMEDIATE would
// also reserve the main writer; DEFERRED leaves it free during the filesystem
// walk. The borrowed connection cannot be used for main queries until finish
// and drop, and Transaction's default drop rolls back errors and unwinds.
struct CatalogStageBatch<'a> {
    conn: &'a rusqlite::Connection,
    transaction: Option<rusqlite::Transaction<'a>>,
    statements: usize,
    input_bytes: usize,
    started: std::time::Instant,
}
impl<'a> CatalogStageBatch<'a> {
    fn new(conn: &'a mut rusqlite::Connection) -> Result<Self> {
        if !conn.is_autocommit() {
            bail!("catalog-stage-transaction-active")
        }
        Ok(Self { conn, transaction: None, statements: 0, input_bytes: 0, started: std::time::Instant::now() })
    }
    fn insert(
        &mut self,
        kind: CatalogStageInsert,
        parameters: impl rusqlite::Params,
        input_bytes: usize,
    ) -> Result<()> {
        if self.transaction.is_some()
            && (self.input_bytes.saturating_add(input_bytes) > CATALOG_STAGE_BATCH_BYTES
                || self.started.elapsed() >= CATALOG_STAGE_BATCH_AGE)
        {
            self.finish()?;
        }
        if self.transaction.is_none() {
            self.transaction =
                Some(rusqlite::Transaction::new_unchecked(self.conn, rusqlite::TransactionBehavior::Deferred)?);
            self.started = std::time::Instant::now();
        }
        self.transaction.as_ref().unwrap().prepare_cached(kind.sql())?.execute(parameters)?;
        self.statements += 1;
        self.input_bytes = self.input_bytes.saturating_add(input_bytes);
        // Count every term insert, not just files. Input/time limits are
        // cooperative; a single already-bounded source value stays intact.
        if self.statements >= CATALOG_STAGE_BATCH_STATEMENTS || self.input_bytes >= CATALOG_STAGE_BATCH_BYTES {
            self.finish()?;
        }
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        if let Some(transaction) = self.transaction.take() {
            transaction.commit()?;
        }
        self.statements = 0;
        self.input_bytes = 0;
        Ok(())
    }
}

struct CatalogStage<'a> {
    conn: &'a mut rusqlite::Connection,
    clean: bool,
}
impl CatalogStage<'_> {
    fn clear(&mut self) -> Result<()> {
        self.conn.execute_batch(CATALOG_STAGE_CLEAR)?;
        self.clean = true;
        Ok(())
    }
}
impl Drop for CatalogStage<'_> {
    fn drop(&mut self) {
        if !self.clean {
            let _ = self.clear();
        }
    }
}
fn reconcile_namespace_reusing(
    conn: &mut rusqlite::Connection,
    config: &Config,
    namespace: &str,
    root: &Path,
    lease: Option<(&jobs::Job, &str)>,
    observed: impl FnMut() -> Result<()>,
) -> Result<usize> {
    if !conn.is_autocommit() {
        bail!("catalog-stage-transaction-active")
    }
    // A pooled connection may retain a shadow from an earlier version or a
    // failed/unwound observation. Never reuse rows across namespaces.
    let mut stage = CatalogStage { conn, clean: false };
    stage.clear()?;
    stage.clean = false;
    let result = reconcile_namespace_staged(&mut *stage.conn, config, namespace, root, lease, observed);
    let cleanup = stage.clear();
    match (result, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error.context("catalog-stage-cleanup-failed")),
    }
}
/// Older versions also took away the words of a name when the text of a file could not be read.
fn restore_name_words(config: &Config, namespace: &str) -> Result<()> {
    let without = db::open_readonly(&config.db)?
        .prepare("SELECT f.path FROM file_catalog f WHERE f.namespace=? AND f.deleted=0 AND f.directory=0 AND f.search_text_state='error' AND NOT EXISTS(SELECT 1 FROM catalog_terms t WHERE t.namespace=f.namespace AND t.path=f.path)")?
        .query_map(params![namespace], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if without.is_empty() {
        return Ok(());
    }
    let mut conn = db::open(&config.db)?;
    for paths in without.chunks(1024) {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for path in paths {
            let still: bool = tx
                .prepare_cached("SELECT EXISTS(SELECT 1 FROM file_catalog WHERE namespace=? AND path=? AND deleted=0 AND search_text='')")?
                .query_row(params![namespace, path], |r| r.get(0))?;
            if still {
                keep_name_words(&tx, namespace, path)?;
            }
        }
        tx.commit()?;
        std::thread::sleep(WRITER_PAUSE);
    }
    Ok(())
}

/// Puts files into the catalog that are new in every way before the rest of a scan is published at once.
///
/// Publishing keeps every other writer waiting, and after somebody copied a whole library here nearly all
/// of that time went into such files. A path that is known, or an inode that is, may be a move or a
/// restored file: those stay for the one transaction that sees both ends of it.
fn record_new_files(
    conn: &mut rusqlite::Connection,
    config: &Config,
    namespace: &str,
    root: &Path,
    sequence: i64,
    lease: Option<(&jobs::Job, &str)>,
) -> Result<i64> {
    let waiting: i64 = conn.query_row(
        "SELECT count(*) FROM temp.catalog_stage s WHERE NOT EXISTS(SELECT 1 FROM file_catalog f WHERE f.namespace=? AND f.path=s.path)",
        params![namespace],
        |r| r.get(0),
    )?;
    if waiting < 2 * MANY_NEW {
        return Ok(0);
    }
    let owner = namespace.strip_prefix("home:");
    let (mut after, mut done, mut recorded) = (String::new(), false, 0i64);
    let mut heartbeat = std::time::Instant::now();
    while !done {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let began = std::time::Instant::now();
        assert_job_lease(&tx, lease)?;
        if change_sequence(&tx, namespace)? != sequence {
            bail!("catalog-observation-changed")
        }
        assert_observation_root(&tx, config, namespace, root)?;
        let mut parents = std::collections::BTreeSet::new();
        while !done && began.elapsed() < WRITER_TURN {
            let last = tx
                .prepare_cached("SELECT path FROM temp.catalog_stage WHERE path>? ORDER BY path LIMIT 1 OFFSET 127")?
                .query_row(params![after], |r| r.get::<_, String>(0))
                .optional()?;
            done = last.is_none();
            let last = last.unwrap_or_else(|| char::MAX.to_string());
            let fresh = tx
                .prepare_cached("INSERT INTO file_catalog(namespace,path,parent,name,name_fold,directory,size,modified_ns,ctime_ns,device,inode,mime,search_text,search_text_state,file_id,content_version,content_pending,observed_seq,deleted,updated)
                  SELECT ?1,s.path,s.parent,s.name,s.name_fold,s.directory,s.size,s.modified_ns,s.ctime_ns,s.device,s.inode,s.mime,s.search_text,s.text_state,
                   COALESCE((SELECT prior.file_id FROM sync_objects prior WHERE prior.owner_id=?2 AND prior.scope='home' AND prior.path=s.path AND prior.deleted=0),lower(hex(randomblob(16)))),1,0,?3,0,?4
                  FROM temp.catalog_stage s WHERE s.path>?5 AND s.path<=?6
                   AND NOT EXISTS(SELECT 1 FROM file_catalog f WHERE f.namespace=?1 AND f.path=s.path)
                   AND NOT EXISTS(SELECT 1 FROM file_catalog f WHERE f.device=s.device AND f.inode=s.inode AND f.namespace=?1)
                  RETURNING path,parent")?
                .query_map(params![namespace, owner, sequence, auth::now(), after, last], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut terms = tx.prepare_cached("INSERT OR IGNORE INTO catalog_terms(namespace,token,path) SELECT ?,token,path FROM temp.catalog_term_stage WHERE path=?")?;
            for (path, parent) in fresh {
                terms.execute(params![namespace, path])?;
                parents.insert(parent);
                recorded += 1;
            }
            after = last;
        }
        // A listing that is open counts these folders as changed and reads them again.
        for parent in parents {
            tx.prepare_cached(
                "UPDATE catalog_directories SET generation=generation+1,last_scan=0 WHERE namespace=? AND path=?",
            )?
            .execute(params![namespace, parent])?;
        }
        tx.commit()?;
        std::thread::sleep(WRITER_PAUSE);
        if heartbeat.elapsed().as_secs() >= 1 {
            if let Some((job, owner)) = lease {
                if !jobs::heartbeat(config, job, owner, 120)? {
                    bail!("catalog-job-lease-lost")
                }
            }
            heartbeat = std::time::Instant::now();
        }
    }
    Ok(recorded)
}
fn reconcile_namespace_staged(
    conn: &mut rusqlite::Connection,
    config: &Config,
    namespace: &str,
    root: &Path,
    lease: Option<(&jobs::Job, &str)>,
    mut observed: impl FnMut() -> Result<()>,
) -> Result<usize> {
    assert_observation_root(conn, config, namespace, root)?;
    let root_meta = fs::symlink_metadata(root)?;
    if !root_meta.is_dir() || root_meta.file_type().is_symlink() {
        bail!("not-directory")
    }
    let sequence = change_sequence(conn, namespace)?;
    // Recovery is deliberately separate from normal dirty-directory work. The
    // on-disk shadow tables bound RAM and cannot expose a half-scanned namespace.
    conn.pragma_update(None, "temp_store", "FILE")?;
    conn.execute_batch(CATALOG_STAGE_CREATE)?;
    let mut count = 0usize;
    let mut text_budget = std::env::var("NAS_CATALOG_RECOVERY_TEXT_BYTES")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(64 * 1024 * 1024)
        .min(256 * 1024 * 1024);
    let mut heartbeat = std::time::Instant::now();
    {
        // A file whose recorded identity still matches keeps its words and its text, so
        // the regular full scan of a large library neither reads nor stages them again.
        let known_conn = db::open_readonly(&config.db)?;
        let mut known = known_conn.prepare("SELECT size,modified_ns,ctime_ns,device,inode,directory,search_text_state FROM file_catalog WHERE namespace=? AND path=? AND deleted=0 AND content_pending=0 AND file_id<>''")?;
        let mut batch = CatalogStageBatch::new(conn)?;
        for item in walkdir::WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|item| item.depth() == 0 || item.path().strip_prefix(root).is_ok_and(visible_path))
        {
            let item = item?;
            if item.file_type().is_symlink() || (!item.file_type().is_file() && !item.file_type().is_dir()) {
                continue;
            }
            if item.file_type().is_dir() {
                let metadata = fs::symlink_metadata(item.path())?;
                let path = files::rel(item.path(), root)?;
                batch.insert(
                    CatalogStageInsert::Directory,
                    params![
                        path,
                        ns_time(metadata.mtime(), metadata.mtime_nsec()),
                        ns_time(metadata.ctime(), metadata.ctime_nsec()),
                        metadata.dev() as i64,
                        metadata.ino() as i64
                    ],
                    path.len().saturating_add(32),
                )?;
            }
            if item.depth() == 0 {
                continue;
            }
            let mut row = entry(item.path(), root, false)?;
            let recorded = known
                .query_row(params![namespace, row.path], |r| {
                    Ok((
                        (
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, i64>(4)?,
                            r.get::<_, bool>(5)?,
                        ),
                        r.get::<_, String>(6)?,
                    ))
                })
                .optional()?;
            let same = recorded.as_ref().is_some_and(|(identity, _)| {
                *identity
                    == (
                        row.size as i64,
                        row.modified_ns,
                        row.ctime_ns,
                        row.device as i64,
                        row.inode as i64,
                        row.directory,
                    )
            });
            let text_known = same && recorded.is_some_and(|(_, state)| state != "unread");
            if !row.directory && !text_known && text_budget >= text_limit() && text_searchable(item.path(), row.size) {
                row = entry(item.path(), root, true)?;
            }
            text_budget = text_budget.saturating_sub(row.search_text.len() as u64);
            let input_bytes = [
                row.path.len(),
                row.parent.len(),
                row.name.len(),
                row.name_fold.len(),
                row.mime.len(),
                row.search_text.len(),
                row.text_state.len(),
            ]
            .into_iter()
            .fold(48usize, usize::saturating_add);
            batch.insert(
                CatalogStageInsert::Entry,
                params![
                    row.path,
                    row.parent,
                    row.name,
                    row.name_fold,
                    row.directory as i64,
                    i64::try_from(row.size)?,
                    row.modified_ns,
                    row.ctime_ns,
                    i64::try_from(row.device)?,
                    i64::try_from(row.inode)?,
                    row.mime,
                    row.search_text,
                    row.text_state
                ],
                input_bytes,
            )?;
            if !row.directory && (!same || row.text_state != "unread") {
                for token in terms(&row) {
                    batch.insert(
                        CatalogStageInsert::Term,
                        params![token, row.path],
                        token.len().saturating_add(row.path.len()),
                    )?;
                }
            }
            count = count.saturating_add(1);
            if heartbeat.elapsed().as_secs() >= 1 {
                batch.finish()?;
                if let Some((job, owner)) = lease {
                    if !jobs::heartbeat(config, job, owner, 120)? {
                        bail!("catalog-job-lease-lost")
                    }
                }
                heartbeat = std::time::Instant::now();
            }
        }
        batch.finish()?;
    }
    // A lost watcher event during enumeration still cannot silently publish a
    // structurally torn snapshot. In-place writes remain observed versions and
    // are checked again before a search snippet is returned.
    {
        let mut statement =
            conn.prepare("SELECT path,modified_ns,ctime_ns,device,inode FROM temp.catalog_dir_stage")?;
        for result in statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })? {
            let (path, modified, ctime, device, inode) = result?;
            let metadata = fs::symlink_metadata(if path == "." { root.to_path_buf() } else { root.join(path) })?;
            if !metadata.is_dir()
                || metadata.file_type().is_symlink()
                || ns_time(metadata.mtime(), metadata.mtime_nsec()) != modified
                || ns_time(metadata.ctime(), metadata.ctime_nsec()) != ctime
                || metadata.dev() as i64 != device
                || metadata.ino() as i64 != inode
            {
                bail!("catalog-observation-changed")
            }
        }
    }
    observed()?;
    perf::catalog_scope_scan(count);
    let recorded = record_new_files(conn, config, namespace, root, sequence, lease)?;
    let now = auth::now();
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    assert_job_lease(&tx, lease)?;
    if change_sequence(&tx, namespace)? != sequence {
        bail!("catalog-observation-changed")
    }
    assert_observation_root(&tx, config, namespace, root)?;
    tx.execute("INSERT INTO temp.catalog_changed SELECT s.path FROM temp.catalog_stage s LEFT JOIN file_catalog f ON f.namespace=? AND f.path=s.path WHERE f.path IS NULL OR f.deleted=1 OR f.file_id='' OR f.content_pending=1 OR f.size<>s.size OR f.modified_ns<>s.modified_ns OR f.ctime_ns<>s.ctime_ns OR f.device<>s.device OR f.inode<>s.inode OR f.directory<>s.directory OR f.name_fold<>s.name_fold OR (s.text_state<>'unread' AND (f.search_text_state<>s.text_state OR f.search_text<>s.search_text))",params![namespace])?;
    tx.execute("INSERT OR IGNORE INTO temp.catalog_affected SELECT f.parent FROM file_catalog f WHERE f.namespace=? AND f.deleted=0 AND NOT EXISTS(SELECT 1 FROM temp.catalog_stage s WHERE s.path=f.path)",params![namespace])?;
    tx.execute_batch("INSERT OR IGNORE INTO temp.catalog_affected SELECT s.parent FROM temp.catalog_stage s JOIN temp.catalog_changed c ON c.path=s.path;")?;
    tx.execute("UPDATE file_catalog SET deleted=1,search_text='',search_text_state='unread',content_pending=0,content_version=content_version+1,updated=? WHERE namespace=? AND deleted=0 AND NOT EXISTS(SELECT 1 FROM temp.catalog_stage s WHERE s.path=file_catalog.path)",params![now,namespace])?;
    tx.execute("DELETE FROM catalog_terms WHERE namespace=? AND (path IN (SELECT path FROM temp.catalog_changed) OR NOT EXISTS(SELECT 1 FROM temp.catalog_stage s WHERE s.path=catalog_terms.path))",params![namespace])?;
    // Diff application is SQL-to-SQL: no filesystem operation or per-file commit
    // occurs while holding the writer. Tombstoned inode lookup preserves rename
    // identity, while a replacement at an existing path keeps that logical ID.
    let legacy_owner = namespace.strip_prefix("home:");
    tx.execute("INSERT INTO file_catalog(namespace,path,parent,name,name_fold,directory,size,modified_ns,ctime_ns,device,inode,mime,search_text,search_text_state,file_id,content_version,content_pending,observed_seq,deleted,updated)
      SELECT ?,s.path,s.parent,s.name,s.name_fold,s.directory,s.size,s.modified_ns,s.ctime_ns,s.device,s.inode,s.mime,
       CASE WHEN s.text_state='unread' AND f.deleted=0 AND f.content_pending=0 AND f.size=s.size AND f.modified_ns=s.modified_ns AND f.ctime_ns=s.ctime_ns AND f.device=s.device AND f.inode=s.inode THEN f.search_text ELSE s.search_text END,
       CASE WHEN s.text_state='unread' AND f.deleted=0 AND f.content_pending=0 AND f.size=s.size AND f.modified_ns=s.modified_ns AND f.ctime_ns=s.ctime_ns AND f.device=s.device AND f.inode=s.inode THEN f.search_text_state ELSE s.text_state END,
       COALESCE(NULLIF(f.file_id,''),CASE WHEN ? IS NOT NULL THEN (SELECT prior.file_id FROM sync_objects prior WHERE prior.owner_id=? AND prior.scope='home' AND prior.path=s.path AND prior.deleted=0) END,(SELECT NULLIF(old.file_id,'') FROM file_catalog old WHERE old.namespace=? AND old.deleted=1 AND old.device=s.device AND old.inode=s.inode AND old.size=s.size AND old.modified_ns=s.modified_ns AND old.directory=s.directory
 AND NOT EXISTS(SELECT 1 FROM temp.catalog_stage existing WHERE existing.path=old.path)
 AND NOT EXISTS(SELECT 1 FROM file_catalog live WHERE live.namespace=old.namespace AND live.file_id=old.file_id AND live.deleted=0)
 AND (SELECT COUNT(DISTINCT candidate.file_id) FROM file_catalog candidate WHERE candidate.namespace=old.namespace AND candidate.deleted=1 AND candidate.device=s.device AND candidate.inode=s.inode AND candidate.size=s.size AND candidate.modified_ns=s.modified_ns AND candidate.directory=s.directory AND NOT EXISTS(SELECT 1 FROM file_catalog live WHERE live.namespace=candidate.namespace AND live.file_id=candidate.file_id AND live.deleted=0))=1
 AND (SELECT COUNT(*) FROM temp.catalog_stage target LEFT JOIN file_catalog current ON current.namespace=old.namespace AND current.path=target.path AND current.deleted=0 WHERE current.path IS NULL AND target.device=s.device AND target.inode=s.inode AND target.size=s.size AND target.modified_ns=s.modified_ns)=1
 ORDER BY old.updated DESC,old.path LIMIT 1),lower(hex(randomblob(16)))),
       CASE WHEN f.path IS NOT NULL THEN CASE WHEN f.content_pending=1 OR (f.deleted=0 AND f.size=s.size AND f.modified_ns=s.modified_ns AND f.ctime_ns=s.ctime_ns AND f.device=s.device AND f.inode=s.inode AND f.directory=s.directory) THEN f.content_version ELSE f.content_version+1 END ELSE COALESCE((SELECT old.content_version+1 FROM file_catalog old WHERE old.namespace=? AND old.deleted=1 AND old.device=s.device AND old.inode=s.inode AND old.size=s.size AND old.modified_ns=s.modified_ns AND old.directory=s.directory
 AND NOT EXISTS(SELECT 1 FROM temp.catalog_stage existing WHERE existing.path=old.path)
 AND NOT EXISTS(SELECT 1 FROM file_catalog live WHERE live.namespace=old.namespace AND live.file_id=old.file_id AND live.deleted=0)
 AND (SELECT COUNT(DISTINCT candidate.file_id) FROM file_catalog candidate WHERE candidate.namespace=old.namespace AND candidate.deleted=1 AND candidate.device=s.device AND candidate.inode=s.inode AND candidate.size=s.size AND candidate.modified_ns=s.modified_ns AND candidate.directory=s.directory AND NOT EXISTS(SELECT 1 FROM file_catalog live WHERE live.namespace=candidate.namespace AND live.file_id=candidate.file_id AND live.deleted=0))=1
 AND (SELECT COUNT(*) FROM temp.catalog_stage target LEFT JOIN file_catalog current ON current.namespace=old.namespace AND current.path=target.path AND current.deleted=0 WHERE current.path IS NULL AND target.device=s.device AND target.inode=s.inode AND target.size=s.size AND target.modified_ns=s.modified_ns)=1
 ORDER BY old.updated DESC,old.path LIMIT 1),1) END,
       0,?,0,? FROM temp.catalog_stage s JOIN temp.catalog_changed c ON c.path=s.path LEFT JOIN file_catalog f ON f.namespace=? AND f.path=s.path WHERE 1
      ON CONFLICT(namespace,path) DO UPDATE SET parent=excluded.parent,name=excluded.name,name_fold=excluded.name_fold,directory=excluded.directory,size=excluded.size,modified_ns=excluded.modified_ns,ctime_ns=excluded.ctime_ns,device=excluded.device,inode=excluded.inode,mime=excluded.mime,search_text=excluded.search_text,search_text_state=excluded.search_text_state,file_id=excluded.file_id,content_version=excluded.content_version,content_pending=0,observed_seq=excluded.observed_seq,deleted=0,updated=excluded.updated",params![namespace,legacy_owner,legacy_owner,namespace,namespace,sequence,now,namespace])?;
    tx.execute("INSERT OR IGNORE INTO catalog_terms(namespace,token,path) SELECT ?,t.token,t.path FROM temp.catalog_term_stage t JOIN temp.catalog_changed c ON c.path=t.path",params![namespace])?;
    // A folder refresh may have replaced a row after the walk compared it. Such a path counts
    // as changed here although no words were staged for it.
    {
        let mut late=tx.prepare("SELECT f.path,f.name_fold,f.search_text FROM temp.catalog_changed c JOIN file_catalog f ON f.namespace=? AND f.path=c.path WHERE f.directory=0 AND NOT EXISTS(SELECT 1 FROM temp.catalog_term_stage t WHERE t.path=c.path)")?;
        let mut rows = late.query(params![namespace])?;
        while let Some(row) = rows.next()? {
            let (path, name, text) = (row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?);
            for token in terms_of(&name, &path, &text) {
                tx.prepare_cached("INSERT OR IGNORE INTO catalog_terms(namespace,token,path) VALUES(?,?,?)")?
                    .execute(params![namespace, token, path])?;
            }
        }
    }
    tx.execute("DELETE FROM fulltext_documents WHERE namespace=? AND NOT EXISTS(SELECT 1 FROM file_catalog f WHERE f.namespace=fulltext_documents.namespace AND f.path=fulltext_documents.path AND f.deleted=0 AND f.directory=0 AND f.content_pending=0 AND f.content_version=fulltext_documents.content_version)",params![namespace])?;
    tx.execute("DELETE FROM catalog_directories WHERE namespace=? AND NOT EXISTS(SELECT 1 FROM temp.catalog_dir_stage s WHERE s.path=catalog_directories.path)",params![namespace])?;
    tx.execute("INSERT INTO catalog_directories(namespace,path,generation,last_scan,mtime_ns,ctime_ns,device,inode,observed_seq,updated,item_count,folder_count) SELECT ?,d.path,1,?,d.modified_ns,d.ctime_ns,d.device,d.inode,?,?,COALESCE(c.items,0),COALESCE(c.folders,0) FROM temp.catalog_dir_stage d LEFT JOIN (SELECT parent,count(*) items,SUM(directory) folders FROM temp.catalog_stage GROUP BY parent) c ON c.parent=d.path WHERE 1 ON CONFLICT(namespace,path) DO UPDATE SET generation=catalog_directories.generation+CASE WHEN excluded.path IN (SELECT path FROM temp.catalog_affected) THEN 1 ELSE 0 END,last_scan=excluded.last_scan,mtime_ns=excluded.mtime_ns,ctime_ns=excluded.ctime_ns,device=excluded.device,inode=excluded.inode,observed_seq=excluded.observed_seq,updated=excluded.updated,item_count=excluded.item_count,folder_count=excluded.folder_count",params![namespace,now,sequence,now])?;
    tx.execute(
        "DELETE FROM catalog_dirty_directories WHERE namespace=? AND sequence<=?",
        params![namespace, sequence],
    )?;
    tx.execute("INSERT INTO catalog_state(namespace,generation,last_scan,dirty,updated,change_seq,applied_seq,full_required) VALUES(?,1,?,0,?,?,?,0) ON CONFLICT(namespace) DO UPDATE SET generation=generation+1,last_scan=excluded.last_scan,dirty=0,updated=excluded.updated,applied_seq=excluded.applied_seq,full_required=0",params![namespace,now,now,sequence,sequence])?;
    tx.execute("INSERT INTO catalog_consumers(namespace,consumer,checkpoint,updated) VALUES(?,'catalog',?,?) ON CONFLICT(namespace,consumer) DO UPDATE SET checkpoint=excluded.checkpoint,updated=excluded.updated",params![namespace,sequence,now])?;
    let changed =
        recorded + tx.query_row("SELECT count(*) FROM temp.catalog_changed", [], |row| row.get::<_, i64>(0))?;
    tx.execute(
        "INSERT INTO core_events(namespace,kind,path,detail,created) VALUES(?,'catalog.scope-reconciled','.',?,?)",
        params![namespace, json!({"entries":count,"changed":changed,"observed_seq":sequence}).to_string(), now],
    )?;
    assert_job_lease(&tx, lease)?;
    tx.commit()?;
    perf::core_event();
    restore_name_words(config, namespace)?;
    fulltext::schedule_namespace(config, namespace)?;
    Ok(count)
}

pub fn ensure_scope_fresh(config: &Config, namespace: &str, _root: &Path) -> Result<()> {
    let conn = db::open_readonly(&config.db)?;
    let state = conn
        .query_row("SELECT last_scan,dirty FROM catalog_state WHERE namespace=?", params![namespace], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })
        .optional()?;
    drop(conn);
    let stale = state.is_none_or(|(last, dirty)| dirty != 0 || last < auth::now() - scope_ttl());
    if stale {
        perf::catalog_stale_served();
        let _ = jobs::enqueue(config, "catalog.reconcile", Some(namespace), &json!({"namespace":namespace}), 8)?;
    }
    Ok(())
}

/// Search metadata and scope rights are part of every candidate query, before
/// pagination. Scope-level rights use live principals and live group grants.
#[derive(Clone, Copy)]
pub(crate) struct SearchFilter<'a> {
    pub user: &'a auth::SessionUser,
    pub scope: &'a str,
    pub tag: &'a str,
    pub favorite: bool,
}
#[derive(Clone, Debug)]
pub(crate) struct SearchCandidate {
    pub path: String,
    pub file_id: String,
    pub content_version: i64,
}
pub(crate) fn append_search_filter(
    sql: &mut String,
    values: &mut Vec<rusqlite::types::Value>,
    filter: Option<&SearchFilter<'_>>,
) -> Result<()> {
    let Some(filter) = filter else { return Ok(()) };
    if filter.tag.len() > 256 {
        bail!("invalid-search-query")
    }
    sql.push_str(" AND f.namespace=? AND EXISTS(SELECT 1 FROM users u WHERE u.id=? AND u.session_epoch=? AND u.guest=? AND u.state='active' AND u.must_change_password=0");
    // The rights below name the namespace by value, not through f. Then they do not depend on
    // the row and SQLite checks them once per search instead of once per file.
    let scope_name = namespace(filter.user, filter.scope);
    values.extend([
        scope_name.clone().into(),
        filter.user.id.clone().into(),
        filter.user.session_epoch.into(),
        i64::from(filter.user.guest).into(),
    ]);
    // Keep the original scope spelling: `home:<self>` is an administrator
    // capability, while `home` is the current user's personal namespace.
    // Administrators receive no implicit team grant. This is the same allow
    // table as auth::scope_root_checked, applied before counts and LIMIT.
    if filter.scope == "shared" {
        values.push(scope_name.into());
        sql.push_str(" AND ?='shared' AND (u.guest=0 OR EXISTS(SELECT 1 FROM settings guest_policy WHERE guest_policy.name='guest_access' AND guest_policy.value='1'))");
    } else if filter.scope == "home" {
        values.push(scope_name.into());
        sql.push_str(" AND u.guest=0 AND ?='home:'||u.id");
    } else if filter.scope.starts_with("home:") {
        values.push(scope_name.into());
        sql.push_str(
            " AND u.guest=0 AND u.role='admin' AND EXISTS(SELECT 1 FROM users target WHERE 'home:'||target.id=?)",
        );
    } else if filter.scope.starts_with("team:") {
        values.push(scope_name.into());
        sql.push_str(" AND u.guest=0 AND EXISTS(SELECT 1 FROM team_folders team WHERE 'team:'||team.id=? AND (team.created_by=u.id OR EXISTS(SELECT 1 FROM folder_grants grant_row WHERE grant_row.folder_id=team.id AND grant_row.access IN ('read','write','manage') AND ((grant_row.subject_kind='user' AND grant_row.subject_id=u.id) OR (grant_row.subject_kind='group' AND EXISTS(SELECT 1 FROM group_members member WHERE member.group_id=grant_row.subject_id AND member.user_id=u.id))))))");
    } else {
        sql.push_str(" AND 0");
    }
    sql.push(')');
    if filter.favorite || !filter.tag.is_empty() {
        sql.push_str(" AND EXISTS(SELECT 1 FROM file_metadata metadata WHERE metadata.owner_id=? AND metadata.scope=? AND metadata.path=f.path");
        values.extend([filter.user.id.clone().into(), filter.scope.to_owned().into()]);
        if filter.favorite {
            sql.push_str(" AND metadata.favorite=1");
        }
        if !filter.tag.is_empty() {
            sql.push_str(" AND EXISTS(SELECT 1 FROM json_each(CASE WHEN json_valid(metadata.tags) AND json_type(metadata.tags)='array' THEN metadata.tags ELSE '[]' END) tag WHERE tag.type='text' AND tag.value=?)");
            values.push(filter.tag.to_owned().into());
        }
        sql.push(')');
    }
    Ok(())
}
pub(crate) fn search_authorized(config: &Config, filter: &SearchFilter<'_>) -> Result<()> {
    let conn = db::open_readonly(&config.db)?;
    auth::scope_root_checked(&conn, config, filter.user, filter.scope, false)?;
    let mut sql = "SELECT count(*) FROM (SELECT ? AS namespace,'' AS path) f WHERE 1".to_owned();
    let mut values = vec![namespace(filter.user, filter.scope).into()];
    let rights = SearchFilter { tag: "", favorite: false, ..*filter };
    append_search_filter(&mut sql, &mut values, Some(&rights))?;
    let allowed: i64 = conn.prepare_cached(&sql)?.query_row(rusqlite::params_from_iter(values), |row| row.get(0))?;
    if allowed != 1 {
        bail!("forbidden")
    }
    Ok(())
}
fn like_literal(value: &str) -> String {
    value.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}
pub(crate) fn search_candidates_in(
    conn: &rusqlite::Connection,
    namespace: &str,
    query: &str,
    filter: Option<&SearchFilter<'_>>,
    limit: usize,
    offset: usize,
) -> Result<Vec<SearchCandidate>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    if query.len() > 4096 {
        bail!("invalid-search-query")
    }
    let q = fold_text(query);
    // Only words of two letters or more have been recorded. A shorter one is looked for in what the others found.
    let (words, short): (std::collections::BTreeSet<_>, std::collections::BTreeSet<_>) = q
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .partition(|word| word.chars().count() >= 2);
    // A name has every part of the query somewhere, in any order: `trip jeju` finds `Jeju island trip.jpg`.
    let parts = q.split_whitespace().collect::<std::collections::BTreeSet<_>>();
    if words.len() + short.len() > 32 || parts.len() > 32 {
        bail!("invalid-search-query")
    }
    let contains = |text: &str| rusqlite::types::Value::from(format!("%{}%", like_literal(text)));
    // A folder that a Mac made from outside may have its name in parts: 한 as three characters.
    let apart = |text: &str| contains(&icu_normalizer::DecomposingNormalizer::new_nfd().normalize(text));
    const IN_NAME: &str =
        "(name_fold LIKE ? ESCAPE '\\' OR lower(path) LIKE ? ESCAPE '\\' OR lower(path) LIKE ? ESCAPE '\\')";
    // Collect matching paths first. Names and paths come from an index alone, words from
    // their own table and text only from files that have any, so a search does not read the
    // full record of every file in the library.
    let mut values: Vec<rusqlite::types::Value> = Vec::new();
    let mut sql = if q.is_empty() {
        "SELECT f.path,f.file_id,f.content_version FROM file_catalog f WHERE ".to_owned()
    } else {
        let mut sql = "WITH hits(path) AS (SELECT path FROM file_catalog INDEXED BY file_catalog_name_idx WHERE namespace=? AND deleted=0".to_owned();
        values.push(namespace.to_owned().into());
        for part in &parts {
            sql.push_str(" AND ");
            sql.push_str(IN_NAME);
            values.extend([contains(part), contains(part), apart(part)]);
        }
        sql.push_str(" UNION SELECT path FROM file_catalog INDEXED BY file_catalog_text_idx WHERE namespace=? AND deleted=0 AND search_text_state='ready' AND search_text LIKE ? ESCAPE '\\'");
        values.extend([namespace.to_owned().into(), contains(&q)]);
        if !words.is_empty() {
            sql.push_str(" UNION SELECT t.path FROM catalog_terms t WHERE t.namespace=? AND t.token=?");
            for (index, word) in words.iter().enumerate() {
                if index > 0 {
                    sql.push_str(" AND EXISTS(SELECT 1 FROM catalog_terms o WHERE o.namespace=t.namespace AND o.token=? AND o.path=t.path)");
                } else {
                    values.push(namespace.to_owned().into());
                }
                values.push((*word).to_owned().into());
            }
            for word in &short {
                sql.push_str(&format!(" AND EXISTS(SELECT 1 FROM file_catalog WHERE namespace=t.namespace AND path=t.path AND ({IN_NAME} OR (search_text_state='ready' AND search_text LIKE ? ESCAPE '\\')))"));
                values.extend([contains(word), contains(word), apart(word), contains(word)]);
            }
        }
        sql.push_str(") SELECT f.path,f.file_id,f.content_version FROM hits CROSS JOIN file_catalog f WHERE f.path=hits.path AND ");
        sql
    };
    sql.push_str("f.namespace=? AND f.deleted=0 AND f.directory=0 AND f.content_pending=0");
    values.push(namespace.to_owned().into());
    append_search_filter(&mut sql, &mut values, filter)?;
    // Partial filenames are merged even when exact token hits exist. Names are
    // NFC + Unicode lower case; percent, underscore and slash escapes are literal.
    sql.push_str(" ORDER BY CASE WHEN f.name_fold=? THEN 0 ELSE 1 END,f.name_fold,f.path LIMIT ? OFFSET ?");
    values.extend([q.into(), i64::try_from(limit)?.into(), i64::try_from(offset)?.into()]);
    Ok(conn
        .prepare_cached(&sql)?
        .query_map(rusqlite::params_from_iter(values), |row| {
            Ok(SearchCandidate { path: row.get(0)?, file_id: row.get(1)?, content_version: row.get(2)? })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}
#[cfg(test)]
pub fn search_paths(config: &Config, namespace: &str, root: &Path, query: &str, limit: usize) -> Result<Vec<String>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    ensure_scope_fresh(config, namespace, root)?;
    let conn = db::open_readonly(&config.db)?;
    Ok(search_candidates_in(&conn, namespace, query, None, limit, 0)?.into_iter().map(|row| row.path).collect())
}
/// Recheck live ACL and the observed file identity before emitting a snippet.
/// The held descriptor supplies metadata; no second mutable-path stat creates a
/// body/version mismatch. A caller invalidates any rejected stale observation.
pub(crate) fn validate_search_candidate(
    config: &Config,
    namespace: &str,
    root: &Path,
    candidate: &SearchCandidate,
    filter: &SearchFilter<'_>,
) -> Result<Option<Value>> {
    let target = match paths::user_path(root, &candidate.path) {
        Ok(value) => value,
        Err(_) => bail!("catalog-search-source-changed"),
    };
    let file = match content_identity::open_nofollow(&target) {
        Ok(value) => value,
        Err(_) => bail!("catalog-search-source-changed"),
    };
    let metadata = file.metadata()?;
    let mut sql="SELECT f.name,f.size,f.modified_ns,f.ctime_ns,f.device,f.inode,f.mime FROM file_catalog f WHERE f.namespace=? AND f.path=? AND f.file_id=? AND f.content_version=? AND f.deleted=0 AND f.directory=0 AND f.content_pending=0".to_owned();
    let mut values = vec![
        namespace.to_owned().into(),
        candidate.path.clone().into(),
        candidate.file_id.clone().into(),
        candidate.content_version.into(),
    ];
    append_search_filter(&mut sql, &mut values, Some(filter))?;
    let observed = db::open_readonly(&config.db)?
        .prepare_cached(&sql)?
        .query_row(rusqlite::params_from_iter(values), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, String>(6)?,
            ))
        })
        .optional()?;
    let Some((name, size, modified, ctime, device, inode, mime)) = observed else { return Ok(None) };
    if !metadata.is_file()
        || metadata.len() as i64 != size
        || ns_time(metadata.mtime(), metadata.mtime_nsec()) != modified
        || ns_time(metadata.ctime(), metadata.ctime_nsec()) != ctime
        || metadata.dev() as i64 != device
        || metadata.ino() as i64 != inode
        || !content_identity::same_metadata(&metadata, &file.metadata()?)
    {
        bail!("catalog-search-source-changed")
    }
    let current = match content_identity::open_nofollow(&target) {
        Ok(value) => value,
        Err(_) => bail!("catalog-search-source-changed"),
    };
    if !content_identity::same_metadata(&metadata, &current.metadata()?) {
        bail!("catalog-search-source-changed")
    }
    Ok(Some(
        json!({"name":name,"path":candidate.path,"directory":false,"size":size,"modified":modified/1_000_000_000,"revision":modified.to_string(),"type":mime,"file_id":candidate.file_id,"content_version":candidate.content_version}),
    ))
}

pub fn duplicate_candidates(
    config: &Config,
    namespace: &str,
    root: &Path,
    minimum: u64,
    maximum: usize,
) -> Result<(Vec<(u64, Vec<String>)>, usize)> {
    ensure_scope_fresh(config, namespace, root)?;
    let conn = db::open_readonly(&config.db)?;
    let scanned: i64 = conn.query_row(
        "SELECT count(*) FROM file_catalog WHERE namespace=? AND deleted=0 AND directory=0 AND size>=?",
        params![namespace, i64::try_from(minimum)?],
        |r| r.get(0),
    )?;
    let mut sizes = conn.prepare(
        "SELECT size FROM file_catalog WHERE namespace=? AND deleted=0 AND directory=0 AND size>=? GROUP BY size HAVING count(*)>1 ORDER BY size DESC LIMIT ?"
    )?;
    let values = sizes
        .query_map(params![namespace, i64::try_from(minimum)?, i64::try_from(maximum)?], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for size in values {
        let mut paths = conn.prepare(
            "SELECT path FROM file_catalog WHERE namespace=? AND deleted=0 AND directory=0 AND size=? ORDER BY path",
        )?;
        let paths = paths
            .query_map(params![namespace, size], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        out.push((u64::try_from(size)?, paths));
    }
    Ok((out, usize::try_from(scanned.max(0)).unwrap_or(usize::MAX)))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SeekCursor {
    generation: i64,
    context: String,
    offset: usize,
    directory: i64,
    key: Value,
    name_fold: String,
    path: String,
}
fn seal_cursor(config: &Config, cursor: &SeekCursor) -> Result<String> {
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(cursor)?);
    let mac = crate::security::hmac_sha256(&config.secret, format!("shnas/list-cursor/v2\0{payload}").as_bytes());
    Ok(format!("c2.{payload}.{}", URL_SAFE_NO_PAD.encode(mac)))
}
fn open_cursor(config: &Config, raw: &str) -> Result<SeekCursor> {
    if raw.len() > 8192 {
        bail!("invalid-list-cursor")
    }
    let parts = raw.split('.').collect::<Vec<_>>();
    if parts.len() != 3 || parts[0] != "c2" {
        bail!("invalid-list-cursor")
    }
    let mac = crate::security::hmac_sha256(&config.secret, format!("shnas/list-cursor/v2\0{}", parts[1]).as_bytes());
    let supplied = URL_SAFE_NO_PAD.decode(parts[2]).map_err(|_| anyhow::anyhow!("invalid-list-cursor"))?;
    if !bool::from(mac.as_slice().ct_eq(supplied.as_slice())) {
        bail!("invalid-list-cursor")
    }
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).map_err(|_| anyhow::anyhow!("invalid-list-cursor"))?)
        .map_err(|_| anyhow::anyhow!("invalid-list-cursor"))
}

/// Whether the record of a folder is the one of this generation, nothing has marked it as old, and no name
/// was added to the folder or taken away since. A file that only grew is seen at the next first page.
fn still_recorded(config: &Config, namespace: &str, directory: &Path, key: &str, generation: i64) -> Result<bool> {
    let meta = fs::symlink_metadata(directory)?;
    let now = (
        ns_time(meta.mtime(), meta.mtime_nsec()),
        ns_time(meta.ctime(), meta.ctime_nsec()),
        meta.dev() as i64,
        meta.ino() as i64,
    );
    let recorded = db::open_readonly(&config.db)?
        .query_row(
            "SELECT mtime_ns,ctime_ns,device,inode FROM catalog_directories
             WHERE namespace=? AND path=? AND generation=? AND last_scan<>0",
            params![namespace, key, generation],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    Ok(meta.is_dir() && recorded == Some(now))
}

pub fn list_page(
    config: &Config,
    namespace: &str,
    root: &Path,
    directory: &Path,
    cursor: &str,
    limit: usize,
    sort: &str,
    ascending: bool,
) -> Result<Value> {
    let sort = if sort.is_empty() { "name" } else { sort };
    let order = match sort {
        "name" => "name_fold",
        "modified" => "modified_ns",
        "size" => "size",
        "kind" => "mime",
        _ => bail!("invalid-list-sort"),
    };
    let key = files::rel(directory, root)?;
    let limit = limit.clamp(1, 500);
    // Bound the cursor to the complete query context without repeating a deep
    // parent path in a URL. Only the last leaf name is needed for the seek key.
    let mut binding = b"shnas/list-context/v2\0".to_vec();
    binding.extend(serde_json::to_vec(&(namespace, &key, sort, ascending))?);
    let context = hex::encode(crate::security::hmac_sha256(&config.secret, &binding));
    let seek = if cursor.starts_with("c2.") { Some(open_cursor(config, cursor)?) } else { None };
    for _ in 0..3 {
        // A later page continues what the first one found. Every file is looked at again only after a
        // change: for the pages of a large folder this was most of the work.
        let generation = match &seek {
            Some(c) if still_recorded(config, namespace, directory, &key, c.generation)? => c.generation,
            _ => refresh_directory(config, namespace, root, directory)?,
        };
        let mut conn = db::open_readonly(&config.db)?;
        let tx = conn.transaction()?;
        let counts = tx.query_row(
            "SELECT generation,last_scan,item_count,folder_count FROM catalog_directories WHERE namespace=? AND path=?",
            params![namespace, key],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)),
        )?;
        // A background reconcile may have invalidated the catalog between
        // refresh and this read snapshot. Retry before emitting mixed pages.
        if counts.0 != generation || counts.1 == 0 {
            continue;
        }
        let total = counts.2.max(0);
        let folders = counts.3.max(0);
        let mut offset = 0usize;
        if let Some(c) = seek.as_ref() {
            if c.generation != generation || c.context != context || !matches!(c.directory, 0 | 1) {
                bail!("invalid-list-cursor")
            }
            offset = c.offset;
        } else if !cursor.is_empty() {
            // Continue old clients' c1 cursors, but emit context-bound c2 next.
            let parts = cursor.split('.').collect::<Vec<_>>();
            if parts.len() != 3 || parts[0] != "c1" || parts[1].parse::<i64>().ok() != Some(generation) {
                bail!("invalid-list-cursor")
            }
            offset = parts[2].parse().map_err(|_| anyhow::anyhow!("invalid-list-cursor"))?;
        }
        if offset > usize::try_from(total)? {
            bail!("invalid-list-cursor")
        }
        let direction = if ascending { "ASC" } else { "DESC" };
        let comparison = if ascending { ">" } else { "<" };
        let order_by = if sort == "name" {
            format!("name_fold {direction},path {direction}")
        } else {
            format!("{order} {direction},name_fold {direction},path {direction}")
        };
        let mut items = Vec::with_capacity(limit);
        let mut last = None;
        // Keep folders first while allowing both directions to traverse the
        // same composite index. Each query fixes directory instead of sorting it.
        for is_dir in [1i64, 0] {
            if items.len() >= limit {
                break;
            }
            if seek.as_ref().is_some_and(|c| c.directory == 0) && is_dir == 1 {
                continue;
            }
            let mut values = vec![
                rusqlite::types::Value::Text(namespace.into()),
                rusqlite::types::Value::Text(key.clone()),
                rusqlite::types::Value::Integer(is_dir),
            ];
            let mut predicate = String::new();
            if let Some(c) = seek.as_ref().filter(|c| c.directory == is_dir) {
                if sort == "name" {
                    predicate = format!(" AND (name_fold,path) {comparison} (?,?)");
                } else {
                    predicate = format!(" AND ({order},name_fold,path) {comparison} (?,?,?)");
                    values.push(if matches!(sort, "modified" | "size") {
                        rusqlite::types::Value::Integer(c.key.as_i64().context("invalid-list-cursor")?)
                    } else {
                        rusqlite::types::Value::Text(c.key.as_str().context("invalid-list-cursor")?.into())
                    });
                }
                let anchor_path = if key == "." { c.path.clone() } else { format!("{key}/{}", c.path) };
                values.push(c.name_fold.clone().into());
                values.push(anchor_path.into());
            }
            let skip = if seek.is_none() {
                if is_dir == 1 { offset.min(folders as usize) } else { offset.saturating_sub(folders as usize) }
            } else {
                0
            };
            if seek.is_none() && is_dir == 1 && offset >= folders as usize {
                continue;
            }
            values.push(((limit - items.len()) as i64).into());
            let offset_sql = if skip > 0 {
                values.push(i64::try_from(skip)?.into());
                " OFFSET ?"
            } else {
                ""
            };
            let sql = format!(
                "SELECT path,name,directory,size,modified_ns,mime,name_fold FROM file_catalog WHERE namespace=? AND parent=? AND deleted=0 AND directory=?{predicate} ORDER BY {order_by} LIMIT ?{offset_sql}"
            );
            let mut statement = tx.prepare_cached(&sql)?;
            let mut rows = statement.query(rusqlite::params_from_iter(values))?;
            while let Some(row) = rows.next()? {
                let path: String = row.get(0)?;
                let name: String = row.get(1)?;
                let d: i64 = row.get(2)?;
                let size: i64 = row.get(3)?;
                let modified: i64 = row.get(4)?;
                let mime: String = row.get(5)?;
                let folded: String = row.get(6)?;
                let value = match sort {
                    "modified" => json!(modified),
                    "size" => json!(size),
                    "kind" => json!(mime),
                    _ => json!(folded),
                };
                items.push(json!({"path":path,"name":name,"directory":d!=0,"size":size,"modified":modified/1_000_000_000,"revision":modified.to_string(),"type":mime,"entries":Value::Null}));
                last = Some(SeekCursor {
                    generation,
                    context: context.clone(),
                    offset: 0,
                    directory: d,
                    key: value,
                    name_fold: folded,
                    path: name,
                });
            }
        }
        let end = offset.saturating_add(items.len());
        let next = if end < (total as usize) {
            let mut c = last.context("invalid-list-cursor")?;
            c.offset = end;
            seal_cursor(config, &c)?
        } else {
            String::new()
        };
        return Ok(
            json!({"path":key,"items":items,"next_cursor":next,"total":total,"folders":folders,"catalog_generation":generation}),
        );
    }
    bail!("catalog-busy")
}

/// Record that a namespace changed and queue the reconcile that follows it.
///
/// Every basic mutation (upload, rename, move, copy, delete) lands here, so the
/// cost of this function is paid on the critical path of the operations users
/// perform most. It used to issue three separate commits - the dirty flag, the
/// event row, and the job row - and under WAL each commit is its own fsync, so a
/// single small upload paid three disk syncs before responding. They are one
/// transaction now: same rows, same dedupe behaviour, one sync.
pub fn mark_dirty(config: &Config, namespace: &str, path: &str, kind: &str, old_path: Option<&str>) -> Result<()> {
    mark_dirty_releasing(config, namespace, path, kind, old_path, None)
}

/// `mark_dirty` that also retires a quota reservation in the same commit.
///
/// An upload holds a reservation while it writes and drops it once the payload
/// is published. Deleting that row separately is another commit, so another
/// fsync, on the critical path of every upload. Callers that are about to
/// release a reservation anyway can hand it over here and pay one sync total.
pub fn mark_dirty_releasing(
    config: &Config,
    namespace: &str,
    path: &str,
    kind: &str,
    old_path: Option<&str>,
    reservation: Option<&str>,
) -> Result<()> {
    mark_dirty_operation(
        config,
        namespace,
        path,
        kind,
        old_path,
        reservation,
        &crate::security::random_token(20),
        "",
        0,
    )?;
    Ok(())
}
/// Callers with a durable mutation ID can replay delivery without advancing the
/// content version twice. The event, invalidation, reservation release and wake
/// job are committed together. Existing callers receive a fresh operation ID.
pub fn mark_dirty_operation(
    config: &Config,
    namespace: &str,
    path: &str,
    kind: &str,
    old_path: Option<&str>,
    reservation: Option<&str>,
    operation_id: &str,
    actor_id: &str,
    permission_epoch: i64,
) -> Result<bool> {
    let queue_antivirus = path != "." && !kind.contains("delete") && crate::antivirus::enabled(config);
    let request = DirtyRequest {
        db: config.db.clone(),
        namespace: namespace.to_owned(),
        path: path.to_owned(),
        kind: kind.to_owned(),
        old_path: old_path.map(str::to_owned),
        reservation: reservation.map(str::to_owned),
        operation_id: operation_id.to_owned(),
        actor_id: actor_id.to_owned(),
        permission_epoch,
        queue_antivirus,
    };
    let (changed, queued) = group_commit(request)?;
    if changed {
        perf::core_event();
        if queued {
            perf::job_enqueued();
        }
        jobs::wake(config);
    }
    Ok(changed)
}

// Group commit for catalog change records. Concurrent uploads finishing at the
// same moment would otherwise each pay one FULL fsync. A caller queues its
// request and then takes the commit lock; whoever holds it drains every queued
// request into one IMMEDIATE transaction, so N waiters share one sync. Each
// request runs in its own savepoint, so one invalid request cannot roll back
// the others, and nobody returns before the commit holding its record is durable.
struct DirtyRequest {
    db: PathBuf,
    namespace: String,
    path: String,
    kind: String,
    old_path: Option<String>,
    reservation: Option<String>,
    operation_id: String,
    actor_id: String,
    permission_epoch: i64,
    queue_antivirus: bool,
}
type DirtySlot = std::sync::Arc<Mutex<Option<std::result::Result<(bool, bool), String>>>>;
static DIRTY_QUEUE: Lazy<Mutex<Vec<(DirtyRequest, DirtySlot)>>> = Lazy::new(|| Mutex::new(Vec::new()));
static DIRTY_COMMIT: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

fn group_commit(request: DirtyRequest) -> Result<(bool, bool)> {
    let slot: DirtySlot = std::sync::Arc::new(Mutex::new(None));
    DIRTY_QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push((request, slot.clone()));
    let _leader = DIRTY_COMMIT.lock().unwrap_or_else(|e| e.into_inner());
    if slot.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
        let batch = std::mem::take(&mut *DIRTY_QUEUE.lock().unwrap_or_else(|e| e.into_inner()));
        let mut by_db: std::collections::BTreeMap<PathBuf, Vec<(DirtyRequest, DirtySlot)>> =
            std::collections::BTreeMap::new();
        for item in batch {
            by_db.entry(item.0.db.clone()).or_default().push(item)
        }
        for (db_path, items) in by_db {
            let outcome = commit_dirty_batch(&db_path, &items);
            for (index, (_, waiter)) in items.iter().enumerate() {
                let value = match &outcome {
                    Ok(results) => results[index].clone(),
                    Err(error) => Err(error.to_string()),
                };
                *waiter.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
            }
            if items.len() > 1 {
                perf::db_group_commit(items.len() as u64);
            }
        }
    }
    let value = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    match value {
        Some(Ok(result)) => Ok(result),
        Some(Err(error)) => Err(anyhow::anyhow!(error)),
        None => bail!("catalog-group-commit-lost"),
    }
}

fn commit_dirty_batch(
    db_path: &Path,
    items: &[(DirtyRequest, DirtySlot)],
) -> Result<Vec<std::result::Result<(bool, bool), String>>> {
    let mut conn = db::open(db_path)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut results = Vec::with_capacity(items.len());
    for (request, _) in items {
        tx.execute_batch("SAVEPOINT dirty_item")?;
        match mark_dirty_operation_in(
            &tx,
            &request.namespace,
            &request.path,
            &request.kind,
            request.old_path.as_deref(),
            request.reservation.as_deref(),
            &request.operation_id,
            &request.actor_id,
            request.permission_epoch,
            request.queue_antivirus,
        ) {
            Ok(value) => {
                tx.execute_batch("RELEASE dirty_item")?;
                results.push(Ok(value))
            }
            Err(error) => {
                tx.execute_batch("ROLLBACK TO dirty_item; RELEASE dirty_item")?;
                results.push(Err(error.to_string()))
            }
        }
    }
    tx.commit()?;
    Ok(results)
}

/// Publish a root change and invalidate every prior observation in the caller's
/// transaction. The same journal as ordinary mutations fences late directory
/// scans and FTS publication. Call jobs::wake after committing the root mapping;
/// the durable queue also survives a crash before that notification.
pub(crate) fn invalidate_root_in(tx: &rusqlite::Transaction<'_>, namespace: &str, operation_id: &str) -> Result<bool> {
    let (changed, _queued) =
        mark_dirty_operation_in(tx, namespace, ".", "namespace.root-changed", None, None, operation_id, "", 0, false)?;
    Ok(changed)
}

fn mark_dirty_operation_in(
    tx: &rusqlite::Transaction<'_>,
    namespace: &str,
    path: &str,
    kind: &str,
    old_path: Option<&str>,
    reservation: Option<&str>,
    operation_id: &str,
    actor_id: &str,
    permission_epoch: i64,
    queue_antivirus: bool,
) -> Result<(bool, bool)> {
    if operation_id.is_empty() || operation_id.len() > 160 {
        bail!("invalid-operation-id")
    }
    for raw in std::iter::once(path).chain(old_path) {
        if raw.is_empty()
            || Path::new(raw).is_absolute()
            || Path::new(raw).components().any(|part| {
                matches!(
                    part,
                    std::path::Component::ParentDir | std::path::Component::RootDir | std::path::Component::Prefix(_)
                )
            })
        {
            bail!("invalid-path")
        }
    }
    let now = auth::now();
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_events WHERE namespace=? AND operation_id=? AND operation_id<>'')",
        params![namespace, operation_id],
        |row| row.get::<_, bool>(0),
    )? {
        return Ok((false, false));
    }
    let identity = tx
        .query_row(
            "SELECT file_id,content_version FROM file_catalog WHERE namespace=? AND path=? AND deleted=0",
            params![namespace, old_path.unwrap_or(path)],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()?;
    tx.execute("INSERT INTO core_events(namespace,kind,path,old_path,object_id,detail,created,operation_id,old_content_version,content_version,actor_id,permission_epoch) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",params![namespace,kind,path,old_path,identity.as_ref().map(|value|value.0.as_str()),"{}",now,operation_id,identity.as_ref().map(|value|value.1),identity.as_ref().map(|value|value.1.saturating_add(1)),actor_id,permission_epoch])?;
    let sequence = tx.last_insert_rowid();
    let full = path == ".";
    tx.execute("INSERT INTO catalog_state(namespace,generation,last_scan,dirty,updated,change_seq,full_required) VALUES(?,0,0,1,?,?,1) ON CONFLICT(namespace) DO UPDATE SET dirty=1,updated=excluded.updated,change_seq=excluded.change_seq,full_required=MAX(full_required,?)",params![namespace,now,sequence,full as i64])?;
    for affected in std::iter::once(path).chain(old_path).collect::<std::collections::BTreeSet<_>>() {
        if affected == "." {
            tx.execute("UPDATE file_catalog SET search_text='',search_text_state='unread',content_pending=1,content_version=content_version+1 WHERE namespace=? AND deleted=0",params![namespace])?;
            tx.execute("DELETE FROM catalog_terms WHERE namespace=?", params![namespace])?;
            tx.execute("DELETE FROM fulltext_documents WHERE namespace=?", params![namespace])?;
            dirty_directory_in(&tx, namespace, ".", sequence, true)?;
            tx.execute(
                "UPDATE catalog_directories SET generation=generation+1,last_scan=0 WHERE namespace=?",
                params![namespace],
            )?;
        } else {
            let parent = Path::new(affected)
                .parent()
                .filter(|value| !value.as_os_str().is_empty())
                .and_then(Path::to_str)
                .unwrap_or(".");
            let lower = format!("{affected}/");
            let upper = format!("{affected}0");
            // A known mutation excludes the old body immediately, including
            // descendants of renamed/deleted folders. No old worker can publish
            // it while the new filesystem observation is still pending.
            subtree_execute(
                &tx,
                "UPDATE file_catalog SET search_text='',search_text_state='unread',content_pending=1,content_version=content_version+1 WHERE ?1=?1 AND namespace=?2 AND deleted=0 AND",
                now,
                namespace,
                affected,
                &lower,
                &upper,
            )?;
            for table in ["catalog_terms", "fulltext_documents"] {
                subtree_execute(
                    &tx,
                    &format!("DELETE FROM {table} WHERE ?1=?1 AND namespace=?2 AND"),
                    now,
                    namespace,
                    affected,
                    &lower,
                    &upper,
                )?;
            }
            dirty_directory_in(&tx, namespace, parent, sequence, false)?;
            tx.execute(
                "UPDATE catalog_directories SET generation=generation+1,last_scan=0 WHERE namespace=? AND path=?",
                params![namespace, parent],
            )?;
            let directory: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM file_catalog WHERE namespace=? AND path=? AND directory=1 AND deleted=0)",
                params![namespace, affected],
                |row| row.get(0),
            )?;
            if directory {
                dirty_directory_in(&tx, namespace, affected, sequence, true)?;
            }
        }
    }
    tx.execute("UPDATE quota_shadow SET state='dirty' WHERE namespace=? OR namespace='appliance'", params![namespace])?;
    if let Some(id) = reservation {
        tx.execute("DELETE FROM quota_reservations WHERE id=?", params![id])?;
    }
    let queued = jobs::enqueue_in(&tx, "catalog.reconcile", Some(namespace), &json!({"namespace":namespace}), 8)?;
    if queue_antivirus {
        crate::antivirus::enqueue_in(&tx, namespace, path, "upload", now)?;
    }
    Ok((true, queued))
}

pub(crate) fn namespace_root(config: &Config, namespace: &str) -> Result<PathBuf> {
    crate::namespace_move::namespace_root(config, namespace, false)
}
fn process_namespace(config: &Config, namespace: &str, root: &Path, job: &jobs::Job, owner: &str) -> Result<usize> {
    process_namespace_observed(config, namespace, root, job, owner, || Ok(()))
}
fn process_namespace_observed(
    config: &Config,
    namespace: &str,
    root: &Path,
    job: &jobs::Job,
    owner: &str,
    mut observed: impl FnMut() -> Result<()>,
) -> Result<usize> {
    let state_conn = db::open_readonly(&config.db)?;
    assert_observation_root(&state_conn, config, namespace, root)?;
    let state = state_conn
        .query_row("SELECT full_required,last_scan FROM catalog_state WHERE namespace=?", params![namespace], |row| {
            Ok((row.get::<_, bool>(0)?, row.get::<_, i64>(1)?))
        })
        .optional()?;
    if state.is_none_or(|(full, last)| full || last < auth::now() - scope_ttl()) {
        return reconcile_namespace_observed(config, namespace, root, Some((job, owner)), || Ok(()));
    }
    let maximum = std::env::var("NAS_CATALOG_DIR_BATCH")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(128)
        .clamp(1, 1024);
    let mut processed = 0;
    while processed < maximum {
        if !jobs::heartbeat(config, job, owner, 120)? {
            bail!("catalog-job-lease-lost")
        }
        let next = db::open_readonly(&config.db)?
            .query_row(
                "SELECT path,sequence FROM catalog_dirty_directories WHERE namespace=? ORDER BY sequence,path LIMIT 1",
                params![namespace],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()?;
        let Some((path, sequence)) = next else { break };
        let target = if path == "." { root.to_path_buf() } else { root.join(&path) };
        match paths::safe_path(root, &path).and_then(|safe| Ok(fs::symlink_metadata(safe)?)) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                refresh_directory_inner(config, namespace, root, &target, Some((job, owner)), || Ok(()))?;
            }
            Err(error)
                if !error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
                    && !matches!(error.to_string().as_str(), "not-found" | "symlink-not-allowed" | "invalid-path") =>
            {
                return Err(error);
            }
            _ => {
                // A removed/renamed dirty directory retires its descendants. The
                // sequence predicate leaves a newer recreation for its own pass.
                observed()?;
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                assert_job_lease(&tx, Some((job, owner)))?;
                assert_observation_root(&tx, config, namespace, root)?;
                let current = tx
                    .query_row(
                        "SELECT sequence FROM catalog_dirty_directories WHERE namespace=? AND path=?",
                        params![namespace, path],
                        |row| row.get::<_, i64>(0),
                    )
                    .optional()?;
                if current != Some(sequence) {
                    continue;
                }
                if path == "." {
                    bail!("catalog-namespace-missing")
                }
                tombstone_in(&tx, namespace, &path, auth::now())?;
                tx.commit()?;
            }
        }
        processed += 1;
    }
    Ok(processed)
}
pub fn process_jobs(config: &Config, owner: &str, limit: usize) -> Result<usize> {
    let _ = jobs::recover(config)?;
    let mut processed = 0;
    for _ in 0..limit {
        let Some(job) = jobs::claim(config, "catalog.reconcile", owner, 120)? else { break };
        let namespace = job.payload.get("namespace").and_then(Value::as_str).unwrap_or("").to_owned();
        let result = namespace_root(config, &namespace)
            .and_then(|root| process_namespace(config, &namespace, &root, &job, owner));
        match result {
            Ok(count) => {
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                if assert_job_lease(&tx, Some((&job, owner))).is_err() {
                    continue;
                }
                let now = auth::now();
                let remaining:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM catalog_dirty_directories WHERE namespace=?) OR EXISTS(SELECT 1 FROM catalog_state WHERE namespace=? AND full_required=1)",params![namespace,namespace],|row|row.get(0))?;
                if !remaining {
                    tx.execute(
                        "UPDATE catalog_state SET dirty=0,applied_seq=change_seq,updated=? WHERE namespace=?",
                        params![now, namespace],
                    )?;
                    tx.execute("INSERT INTO catalog_consumers(namespace,consumer,checkpoint,updated) SELECT namespace,'catalog',change_seq,? FROM catalog_state WHERE namespace=? ON CONFLICT(namespace,consumer) DO UPDATE SET checkpoint=excluded.checkpoint,updated=excluded.updated",params![now,namespace])?;
                }
                let changed=tx.execute("UPDATE core_jobs SET state='succeeded',result=?,owner=NULL,lease_expires=0,retry_at=0,last_error=NULL,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>MAX(?,CAST(strftime('%s','now') AS INTEGER))",params![json!({"entries":count,"remaining":remaining}).to_string(),now,job.id,owner,job.fence,now])?;
                if changed != 1 {
                    continue;
                }
                let queued = remaining
                    && jobs::enqueue_in(
                        &tx,
                        "catalog.reconcile",
                        Some(&namespace),
                        &json!({"namespace":namespace}),
                        8,
                    )?;
                tx.commit()?;
                perf::job_succeeded();
                if queued {
                    perf::job_enqueued();
                    jobs::wake(config);
                }
                fulltext::schedule_namespace(config, &namespace)?;
            }
            Err(error) => {
                let _ = jobs::fail(config, &job, owner, &error.to_string())?;
            }
        }
        processed += 1;
    }
    let _ = jobs::prune(config)?;
    Ok(processed)
}
/// Ask for a full comparison with the disk without distrusting what is already recorded.
/// The scan compares every file's complete identity, so rows that still match keep their
/// words, extracted text and versions; marking "." dirty would throw all of that away.
pub fn request_rescan(config: &Config, namespace: &str, kind: &str) -> Result<()> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let now = auth::now();
    tx.execute(
        "INSERT INTO core_events(namespace,kind,path,detail,created) VALUES(?,?,'.','{}',?)",
        params![namespace, kind, now],
    )?;
    let sequence = tx.last_insert_rowid();
    tx.execute("INSERT INTO catalog_state(namespace,generation,last_scan,dirty,updated,change_seq,full_required) VALUES(?,0,0,1,?,?,1) ON CONFLICT(namespace) DO UPDATE SET dirty=1,updated=excluded.updated,change_seq=excluded.change_seq,full_required=1",params![namespace,now,sequence])?;
    tx.execute("UPDATE quota_shadow SET state='dirty' WHERE namespace=? OR namespace='appliance'", params![namespace])?;
    let queued = jobs::enqueue_in(&tx, "catalog.reconcile", Some(namespace), &json!({"namespace":namespace}), 8)?;
    tx.commit()?;
    perf::core_event();
    if queued {
        perf::job_enqueued();
    }
    jobs::wake(config);
    Ok(())
}

/// A managed file mutation already knows its one or two affected paths. Observe
/// those exact files without enumerating their parent directory or namespace.
/// Directory repair remains queued for the normal catalog worker.
pub fn observe_sync_paths(config: &Config, namespace: &str, root: &Path, relative: &[&str]) -> Result<()> {
    if relative.is_empty() || relative.len() > 2 {
        bail!("invalid-sync-request")
    }
    let mut conn = db::open(&config.db)?;
    for _ in 0..4 {
        assert_observation_root(&conn, config, namespace, root)?;
        let sequence = change_sequence(&conn, namespace)?;
        let mut observed = Vec::new();
        for raw in relative {
            let path = paths::user_path(root, raw)?;
            let key = files::rel(&path, root)?;
            match fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
                    observed.push((key, Some(entry(&path, root, false)?)))
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => observed.push((key, None)),
                Ok(_) => bail!("sync-file-not-found"),
                Err(error) => return Err(error.into()),
            }
        }
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        assert_observation_root(&tx, config, namespace, root)?;
        if change_sequence(&tx, namespace)? != sequence {
            continue;
        }
        let now = auth::now();
        // Retire the old path before reusing its stable ID at the new path.
        for (key, row) in &observed {
            if row.is_none() {
                tombstone_in(&tx, namespace, key, now)?;
            }
        }
        for (_, row) in &observed {
            if let Some(row) = row {
                upsert(&tx, namespace, row, now, sequence, true)?;
            }
        }
        tx.commit()?;
        return Ok(());
    }
    bail!("catalog-busy")
}

pub fn reconcile_all(config: &Config) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let mut statement=conn.prepare("SELECT 'shared' UNION SELECT 'home:'||id FROM users WHERE state IN ('active','password_change_required') UNION SELECT 'team:'||id FROM team_folders ORDER BY 1")?;
    let namespaces = statement.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    drop(conn);
    let mut details = Vec::new();
    for namespace in namespaces {
        let root = namespace_root(config, &namespace)?;
        details.push(json!({"namespace":namespace,"entries":reconcile_namespace(config,&namespace,&root)?}));
    }
    Ok(json!({"v":1,"namespaces":details}))
}

pub fn namespace(user: &crate::auth::SessionUser, scope: &str) -> String {
    content_identity::namespace(&user.id, scope)
}

#[cfg(test)]
#[path = "catalog_rename_tests.rs"]
mod rename_tests;
#[cfg(test)]
#[path = "catalog_root_tests.rs"]
mod root_tests;
#[cfg(test)]
#[path = "catalog_stage_tests.rs"]
mod stage_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paged_listing_is_catalog_backed_and_generation_guarded() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        let root = dir.path().join("home");
        std::fs::create_dir_all(&root).unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(root.join(name), name.as_bytes()).unwrap();
        }
        let first = list_page(&config, "home:u1", &root, &root, "", 2, "name", true).unwrap();
        assert_eq!(first["total"], 3);
        assert_eq!(first["items"].as_array().unwrap().len(), 2);
        let cursor = first["next_cursor"].as_str().unwrap().to_owned();
        assert!(!cursor.is_empty());
        let second = list_page(&config, "home:u1", &root, &root, &cursor, 2, "name", true).unwrap();
        assert_eq!(second["items"].as_array().unwrap().len(), 1);
        std::thread::sleep(std::time::Duration::from_secs(4));
        // Long after, a page still does not look at every file again.
        let scanned = || -> i64 {
            let conn = db::open_readonly(&config.db).unwrap();
            conn.query_row("SELECT last_scan FROM catalog_directories WHERE path='.'", [], |r| r.get(0)).unwrap()
        };
        let before = scanned();
        assert_eq!(
            list_page(&config, "home:u1", &root, &root, &cursor, 2, "name", true).unwrap()["items"],
            second["items"]
        );
        assert_eq!(scanned(), before);
        std::fs::write(root.join("d.txt"), b"d").unwrap();
        let error = list_page(&config, "home:u1", &root, &root, &cursor, 2, "name", true).unwrap_err();
        assert!(error.to_string().contains("invalid-list-cursor"));
    }
    #[test]
    fn a_search_wants_every_part_in_any_order() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        let root = dir.path().join("home");
        for folder in ["제주도", "\u{110c}\u{1175}\u{11b8}"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for (name, text) in [
            ("note 1.txt", "about apples"),
            ("note 2.txt", "chapter 7 of the pears"),
            ("note 3.txt", "chapter 8 of the pears"),
            ("v1.2.txt", "x"),
            ("v2 1.txt", "x"),
            ("제주도/가족 여행.txt", "x"),
            ("\u{110c}\u{1175}\u{11b8}/사진.txt", "x"),
        ] {
            std::fs::write(root.join(name), text).unwrap();
        }
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        let found = |query: &str| search_paths(&config, "home:u1", &root, query, 10).unwrap();
        assert_eq!(found("note 1"), ["note 1.txt"]);
        assert_eq!(found("1 note"), ["note 1.txt"]);
        assert_eq!(found("note"), ["note 1.txt", "note 2.txt", "note 3.txt"]);
        assert_eq!(found("pears 7"), ["note 2.txt"]);
        assert_eq!(found("v1.2"), ["v1.2.txt"]);
        assert_eq!(found("여행 제주"), ["제주도/가족 여행.txt"]);
        assert_eq!(found("여행 서울"), Vec::<String>::new());
        assert_eq!(found("집 사진"), ["\u{110c}\u{1175}\u{11b8}/사진.txt"]);
    }
    #[test]
    fn search_and_duplicate_candidates_use_persistent_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        let root = dir.path().join("home");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("note.txt"), b"needle in indexed content").unwrap();
        std::fs::write(root.join("one.bin"), b"same-size").unwrap();
        std::fs::write(root.join("two.bin"), b"different").unwrap();
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        let found = search_paths(&config, "home:u1", &root, "needle", 10).unwrap();
        assert_eq!(found, vec!["note.txt".to_owned()]);
        let (groups, scanned) = duplicate_candidates(&config, "home:u1", &root, 1, 100).unwrap();
        assert!(scanned >= 3);
        assert!(groups.iter().any(|(size, paths)| *size == 9 && paths.len() >= 2));
        let conn = db::open(&config.db).unwrap();
        assert!(
            conn.query_row(
                "SELECT count(*) FROM catalog_terms WHERE namespace='home:u1' AND token='needle'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap()
                >= 1
        );
    }
    #[test]
    fn stale_request_serves_catalog_and_defers_tree_scan_to_durable_job() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        let owner = "u1";
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?, 'user','x',0,'active',1)",params![owner,"catalog-user"]).unwrap();
        drop(conn);
        let root = config.root.join("homes").join(owner);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("stale.txt"), b"stale needle payload").unwrap();
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        std::fs::remove_file(root.join("stale.txt")).unwrap();
        mark_dirty(&config, "home:u1", "stale.txt", "file.external-delete", None).unwrap();
        let stale = search_paths(&config, "home:u1", &root, "needle", 10).unwrap();
        assert!(stale.is_empty(), "a known mutation must invalidate the old body before deferred observation");
        let conn = db::open(&config.db).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM core_jobs WHERE kind='catalog.reconcile' AND state='queued'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        drop(conn);
        assert_eq!(process_jobs(&config, "catalog-test", 8).unwrap(), 1);
        assert!(search_paths(&config, "home:u1", &root, "needle", 10).unwrap().is_empty());
    }
}

#[cfg(test)]
mod performance_regression_tests {
    use super::*;
    use std::sync::{Arc, Barrier};
    fn fixture() -> (tempfile::TempDir, Config, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        db::initialize(&config).unwrap();
        let root = temp.path().join("fixture");
        fs::create_dir(&root).unwrap();
        for i in 0..71 {
            fs::write(
                root.join(format!("item-{i:03}.{}", if i % 2 == 0 { "bin" } else { "txt" })),
                vec![1u8; i % 9 + 1],
            )
            .unwrap();
        }
        for i in 0..11 {
            fs::create_dir(root.join(format!("folder-{i:03}"))).unwrap();
        }
        (temp, config, root)
    }
    #[test]
    fn seek_pages_match_complete_order_for_every_sort_and_direction() {
        let (_temp, config, root) = fixture();
        for sort in ["name", "size", "modified", "kind"] {
            for ascending in [true, false] {
                let all = list_page(&config, "home:fixture", &root, &root, "", 500, sort, ascending).unwrap();
                let mut cursor = String::new();
                let mut seen = Vec::new();
                let mut hops = 0;
                loop {
                    let page = list_page(&config, "home:fixture", &root, &root, &cursor, 7, sort, ascending).unwrap();
                    assert_eq!(page["total"], 82);
                    assert_eq!(page["folders"], 11);
                    seen.extend(page["items"].as_array().unwrap().iter().cloned());
                    cursor = page["next_cursor"].as_str().unwrap().into();
                    hops += 1;
                    assert!(hops < 20);
                    if cursor.is_empty() {
                        break;
                    }
                    assert!(cursor.starts_with("c2."));
                }
                assert_eq!(seen, all["items"].as_array().unwrap().clone(), "{sort} ascending={ascending}");
            }
        }
    }
    #[test]
    fn seek_cursor_is_bound_to_namespace_directory_sort_and_signature() {
        let (_temp, config, root) = fixture();
        let first = list_page(&config, "home:fixture", &root, &root, "", 7, "name", true).unwrap();
        let cursor = first["next_cursor"].as_str().unwrap();
        for (namespace, sort, asc) in
            [("home:other", "name", true), ("home:fixture", "size", true), ("home:fixture", "name", false)]
        {
            assert!(
                list_page(&config, namespace, &root, &root, cursor, 7, sort, asc)
                    .unwrap_err()
                    .to_string()
                    .contains("cursor")
            );
        }
        let mut bad = cursor.as_bytes().to_vec();
        let n = bad.len();
        bad[n - 5] = if bad[n - 5] == b'A' { b'B' } else { b'A' };
        assert!(
            list_page(&config, "home:fixture", &root, &root, std::str::from_utf8(&bad).unwrap(), 7, "name", true)
                .is_err()
        );
        let other = root.join("folder-000");
        assert!(list_page(&config, "home:fixture", &root, &other, cursor, 7, "name", true).is_err());
    }
    #[test]
    fn concurrent_cold_listing_has_no_missing_file_errors() {
        let (_temp, config, root) = fixture();
        let barrier = Arc::new(Barrier::new(8));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let config = config.clone();
            let root = root.clone();
            let b = barrier.clone();
            handles.push(std::thread::spawn(move || {
                b.wait();
                list_page(&config, "home:fixture", &root, &root, "", 7, "name", true).unwrap()
            }));
        }
        let rows = handles.into_iter().map(|h| h.join().unwrap()).collect::<Vec<_>>();
        for row in &rows {
            assert_eq!(row, &rows[0]);
        }
    }
    #[test]
    fn metadata_change_invalidates_size_cursor_and_counts_remain_exact() {
        let (_temp, config, root) = fixture();
        let page = list_page(&config, "home:fixture", &root, &root, "", 7, "size", true).unwrap();
        fs::write(root.join("item-000.bin"), [1u8; 200]).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE catalog_directories SET last_scan=0", []).unwrap();
        drop(conn);
        assert!(
            list_page(&config, "home:fixture", &root, &root, page["next_cursor"].as_str().unwrap(), 7, "size", true)
                .unwrap_err()
                .to_string()
                .contains("cursor")
        );
        let new = list_page(&config, "home:fixture", &root, &root, "", 500, "size", true).unwrap();
        assert_eq!(new["total"], 82);
    }
    #[test]
    fn old_offset_cursor_continues_and_upgrades_without_duplicate_rows() {
        let (_temp, config, root) = fixture();
        let all = list_page(&config, "home:fixture", &root, &root, "", 500, "name", false).unwrap();
        for offset in [1usize, 10, 11, 12, 70, 81] {
            let cursor = format!("c1.{}.{}", all["catalog_generation"].as_i64().unwrap(), offset);
            let page = list_page(&config, "home:fixture", &root, &root, &cursor, 7, "name", false).unwrap();
            let expected = &all["items"].as_array().unwrap()[offset..(offset + 7).min(82)];
            assert_eq!(page["items"].as_array().unwrap(), expected);
        }
    }
    #[test]
    fn refresh_keeps_newer_generation_committed_by_another_writer() {
        let (_temp, config, root) = fixture();
        let _ = list_page(&config, "home:fixture", &root, &root, "", 7, "name", true).unwrap();
        let mut connection = db::open(&config.db).unwrap();
        connection.execute("UPDATE catalog_directories SET last_scan=0", []).unwrap();
        let transaction = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
        transaction.execute("UPDATE catalog_directories SET generation=777,last_scan=0", []).unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        let other = config.clone();
        let dir = root.clone();
        let worker = std::thread::spawn(move || {
            sent.send(()).unwrap();
            refresh_directory(&other, "home:fixture", &dir, &dir).unwrap()
        });
        received.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        transaction.commit().unwrap();
        assert_eq!(worker.join().unwrap(), 777, "a waiting refresh cannot publish a stale pre-lock generation");
        assert_eq!(
            connection
                .query_row(
                    "SELECT generation FROM catalog_directories WHERE namespace='home:fixture' AND path='.'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            777
        );
    }
    #[test]
    fn many_new_files_are_recorded_in_turns_and_a_moved_file_keeps_its_identity() {
        let (_dir, config, root) = fixture();
        fs::write(root.join("kept.txt"), b"the same file").unwrap();
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        let conn = db::open_readonly(&config.db).unwrap();
        let id = |path: &str| -> String {
            conn.query_row("SELECT file_id FROM file_catalog WHERE path=? AND deleted=0", params![path], |r| r.get(0))
                .unwrap()
        };
        let before = id("kept.txt");
        let first = list_page(&config, "home:u1", &root, &root, "", 10, "name", true).unwrap();
        let sub = root.join("album");
        fs::create_dir(&sub).unwrap();
        fs::rename(root.join("kept.txt"), sub.join("moved.txt")).unwrap();
        for index in 0..2 * MANY_NEW {
            fs::write(sub.join(format!("photo {index:05}.jpg")), b"x").unwrap();
        }
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        assert_eq!(id("album/moved.txt"), before);
        let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count("SELECT item_count FROM catalog_directories WHERE path='album'"), 2 * MANY_NEW + 1);
        assert_eq!(count("SELECT count(*) FROM catalog_terms WHERE token='photo'"), 2 * MANY_NEW);
        assert_eq!(
            count("SELECT count(DISTINCT file_id) FROM file_catalog WHERE deleted=0"),
            count("SELECT count(*) FROM file_catalog WHERE deleted=0")
        );
        let page = list_page(&config, "home:u1", &root, &sub, "", 10, "name", true).unwrap();
        assert_eq!(page["total"], 2 * MANY_NEW + 1);
        let again = list_page(&config, "home:u1", &root, &root, "", 10, "name", true).unwrap();
        assert!(again["catalog_generation"].as_i64() > first["catalog_generation"].as_i64());
    }

    #[test]
    fn opening_a_large_new_folder_lets_other_writers_in_between() {
        let (_dir, config, root) = fixture();
        let sub = root.join("album");
        fs::create_dir(&sub).unwrap();
        for index in 0..4 * MANY_NEW {
            fs::write(sub.join(format!("photo {index:05}.jpg")), b"x").unwrap();
        }
        let done = std::sync::atomic::AtomicBool::new(false);
        let (page, during) = std::thread::scope(|scope| {
            let other = scope.spawn(|| {
                let mut seen_part = false;
                let conn = db::open(&config.db).unwrap();
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    conn.execute("INSERT INTO settings(name,value) VALUES('other-writer','1') ON CONFLICT(name) DO UPDATE SET value=value+1", []).unwrap();
                    let rows: i64 = conn.query_row("SELECT count(*) FROM file_catalog", [], |r| r.get(0)).unwrap();
                    seen_part |= rows > 0 && rows < 4 * MANY_NEW;
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                seen_part
            });
            let page = list_page(&config, "home:u1", &root, &sub, "", 10, "name", true);
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            (page.unwrap(), other.join().unwrap())
        });
        assert_eq!(page["total"], 4 * MANY_NEW);
        assert!(during, "somebody else must be able to write before the whole folder is recorded");
    }

    #[test]
    fn deep_directory_cursor_stays_compact_and_continues_correctly() {
        let (_temp, config, root) = fixture();
        let mut deep = root.clone();
        for i in 0..25 {
            deep.push(format!("branch{i:02}-{}", "x".repeat(111)));
        }
        fs::create_dir_all(&deep).unwrap();
        for i in 0..3 {
            fs::write(deep.join(format!("leaf-{i}.txt")), b"deep").unwrap();
        }
        let first = list_page(&config, "home:fixture", &root, &deep, "", 1, "name", true).unwrap();
        let cursor = first["next_cursor"].as_str().unwrap();
        assert!(cursor.len() < 2048, "deep paths cannot create oversized cursor URLs");
        let next = list_page(&config, "home:fixture", &root, &deep, cursor, 1, "name", true).unwrap();
        assert_eq!(first["total"], 3);
        assert_eq!(first["items"][0]["name"], "leaf-0.txt");
        assert_eq!(next["items"][0]["name"], "leaf-1.txt");
    }
    #[test]
    fn planner_uses_path_index_and_seek_index_without_temp_sort() {
        let (_temp, config, _root) = fixture();
        let conn = db::open_readonly(&config.db).unwrap();
        let mut statement =
            conn.prepare("EXPLAIN QUERY PLAN DELETE FROM catalog_terms WHERE namespace=? AND path=?").unwrap();
        let plan = statement
            .query_map(params!["home:fixture", "item"], |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
            .join(" ");
        assert!(plan.contains("catalog_terms_path_idx"), "{plan}");
        for col in ["name_fold", "size", "modified_ns", "mime"] {
            let (key, after) = if col == "name_fold" {
                ("name_fold,path".to_owned(), "'a','a'")
            } else {
                (format!("{col},name_fold,path"), "1,'a','a'")
            };
            let sql = format!(
                "EXPLAIN QUERY PLAN SELECT path,name FROM file_catalog WHERE namespace='x' AND parent='.' AND deleted=0 AND directory=0 AND ({key})>({after}) ORDER BY {key} LIMIT 300"
            );
            let mut statement = conn.prepare(&sql).unwrap();
            let plan = statement
                .query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
                .join(" ");
            assert!(!plan.contains("TEMP B-TREE"), "{col}: {plan}");
            assert!(plan.contains("file_catalog_seek_"), "{plan}");
        }
    }
}

#[cfg(test)]
mod search_quality_tests {
    use super::*;
    fn row(name: &str, body: &str) -> Entry {
        Entry {
            path: name.into(),
            parent: ".".into(),
            name: name.into(),
            name_fold: name.to_lowercase(),
            directory: false,
            size: 1,
            modified_ns: 1,
            ctime_ns: 1,
            device: 1,
            inode: 1,
            mime: "text/plain".into(),
            search_text: body.into(),
            text_state: if body.is_empty() { "empty" } else { "ready" }.into(),
        }
    }
    #[test]
    fn common_term_prefix_does_not_truncate_intersection() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        let mut conn = db::open(&config.db).unwrap();
        let tx = conn.transaction().unwrap();
        for n in 0..1200 {
            upsert(&tx, "qa-search", &row(&format!("a{n:04}.txt"), "alpha common"), 1, 0, true).unwrap();
        }
        upsert(&tx, "qa-search", &row("zz-target.txt", "alpha separated beta"), 1, 0, true).unwrap();
        upsert(&tx, "other-scope", &row("private.txt", "alpha separated beta"), 1, 0, true).unwrap();
        tx.commit().unwrap();
        drop(conn);
        assert_eq!(search_paths(&config, "qa-search", dir.path(), "alpha beta", 10).unwrap(), vec!["zz-target.txt"]);
        assert_eq!(
            search_paths(&config, "qa-search", dir.path(), "BETA alpha beta", 10).unwrap(),
            vec!["zz-target.txt"]
        );
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE file_catalog SET deleted=1 WHERE namespace='qa-search' AND path='zz-target.txt'", [])
            .unwrap();
        assert!(search_paths(&config, "qa-search", dir.path(), "alpha beta", 10).unwrap().is_empty());
    }
    #[test]
    fn literal_search_metacharacters_and_zero_limit() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        let mut conn = db::open(&config.db).unwrap();
        let tx = conn.transaction().unwrap();
        for (name, body) in
            [("slash.txt", "a\\b"), ("percent.txt", "10%"), ("underscore.txt", "a_b"), ("ordinary.txt", "abcdef")]
        {
            upsert(&tx, "qa-literals", &row(name, body), 1, 0, true).unwrap();
        }
        tx.commit().unwrap();
        drop(conn);
        for (query, expected) in [("\\", "slash.txt"), ("%", "percent.txt"), ("_", "underscore.txt")] {
            assert_eq!(search_paths(&config, "qa-literals", dir.path(), query, 10).unwrap(), vec![expected]);
        }
        assert!(search_paths(&config, "qa-literals", dir.path(), "", 0).unwrap().is_empty());
        assert!(search_paths(&config, "qa-literals", dir.path(), &"x".repeat(4097), 10).is_err());
    }
    #[test]
    fn concurrent_dirty_marks_share_commits_and_isolate_bad_requests() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        let config = std::sync::Arc::new(config);
        let handles: Vec<_> = (0..16)
            .map(|index| {
                let config = config.clone();
                std::thread::spawn(move || {
                    if index == 7 {
                        mark_dirty_operation(
                            &config,
                            "home:gc",
                            "../escape",
                            "file.uploaded",
                            None,
                            None,
                            "gc-bad",
                            "u",
                            0,
                        )
                    } else {
                        mark_dirty_operation(
                            &config,
                            "home:gc",
                            &format!("f{index}.bin"),
                            "file.uploaded",
                            None,
                            None,
                            &format!("gc-{index}"),
                            "u",
                            0,
                        )
                    }
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|handle| handle.join().unwrap()).collect();
        for (index, result) in results.iter().enumerate() {
            if index == 7 { assert!(result.is_err()) } else { assert!(*result.as_ref().unwrap()) }
        }
        let conn = db::open(&config.db).unwrap();
        let events: i64 =
            conn.query_row("SELECT COUNT(*) FROM core_events WHERE namespace='home:gc'", [], |row| row.get(0)).unwrap();
        assert_eq!(events, 15);
        assert!(
            !mark_dirty_operation(&config, "home:gc", "f0.bin", "file.uploaded", None, None, "gc-0", "u", 0).unwrap()
        );
    }
}

#[cfg(test)]
mod incremental_tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Config, PathBuf) {
        let temporary = tempfile::tempdir().unwrap();
        let config = Config::test(temporary.path());
        db::initialize(&config).unwrap();
        // A catalog worker resolves only namespaces owned by a real account.
        db::open(&config.db).unwrap().execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('u1','catalog-fixture','user','fixture',104857600,'active',1)",[]).unwrap();
        let root = config.root.join("homes/u1");
        fs::create_dir_all(&root).unwrap();
        (temporary, config, root)
    }
    #[test]
    fn unrelated_directory_mutation_preserves_signed_cursor_and_skips_full_recovery() {
        let (_temporary, config, root) = fixture();
        fs::create_dir(root.join("a")).unwrap();
        fs::create_dir(root.join("b")).unwrap();
        for name in ["one.txt", "two.txt", "three.txt"] {
            fs::write(root.join("a").join(name), b"data").unwrap();
        }
        fs::write(root.join("b/x.txt"), b"before").unwrap();
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        let first = list_page(&config, "home:u1", &root, &root.join("a"), "", 1, "name", true).unwrap();
        let cursor = first["next_cursor"].as_str().unwrap();
        let conn = db::open(&config.db).unwrap();
        let scans: i64 = conn
            .query_row("SELECT count(*) FROM core_events WHERE kind='catalog.scope-reconciled'", [], |row| row.get(0))
            .unwrap();
        fs::write(root.join("b/x.txt"), b"after-longer").unwrap();
        mark_dirty(&config, "home:u1", "b/x.txt", "file.updated", None).unwrap();
        assert_eq!(process_jobs(&config, "incremental", 4).unwrap(), 1);
        let next = list_page(&config, "home:u1", &root, &root.join("a"), cursor, 1, "name", true).unwrap();
        assert_eq!(next["catalog_generation"], first["catalog_generation"]);
        assert_ne!(next["items"][0]["name"], first["items"][0]["name"]);
        assert_eq!(
            conn.query_row("SELECT count(*) FROM core_events WHERE kind='catalog.scope-reconciled'", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            scans
        );
        let (state, applied, changed) = conn
            .query_row("SELECT dirty,applied_seq,change_seq FROM catalog_state WHERE namespace='home:u1'", [], |row| {
                Ok((row.get::<_, bool>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?))
            })
            .unwrap();
        assert!(!state);
        assert_eq!(applied, changed);
    }
    #[test]
    fn observation_precedes_writer_lock_and_retries_a_newer_managed_commit() {
        let (_temporary, config, root) = fixture();
        fs::write(root.join("one.bin"), b"one").unwrap();
        let mut observations = 0;
        refresh_directory_observed(&config, "home:u1", &root, &root, || {
            observations += 1;
            if observations == 1 {
                let mut other = db::open(&config.db)?;
                let tx = other.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                tx.execute("INSERT INTO settings(name,value) VALUES('snapshot-lock-test','ok')", [])?;
                tx.commit()?;
                fs::write(root.join("two.bin"), b"two")?;
                mark_dirty(&config, "home:u1", "two.bin", "file.created", None)?;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(observations, 2);
        let page = list_page(&config, "home:u1", &root, &root, "", 100, "name", true).unwrap();
        assert_eq!(page["total"], 2);
    }
    #[test]
    fn shadow_recovery_never_restores_text_from_before_a_newer_commit() {
        let (_temporary, config, root) = fixture();
        fs::write(root.join("note.txt"), b"old private needle").unwrap();
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        let error = reconcile_namespace_observed(&config, "home:u1", &root, None, || {
            fs::write(root.join("note.txt"), b"replacement")?;
            mark_dirty(&config, "home:u1", "note.txt", "file.updated", None)
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "catalog-observation-changed");
        assert!(search_paths(&config, "home:u1", &root, "needle", 10).unwrap().is_empty());
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        assert_eq!(search_paths(&config, "home:u1", &root, "replacement", 10).unwrap(), ["note.txt"]);
    }
    #[test]
    fn empty_file_and_known_mutation_exclude_the_previous_body_immediately() {
        let (_temporary, config, root) = fixture();
        fs::write(root.join("note.txt"), b"old confidential needle").unwrap();
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        assert_eq!(search_paths(&config, "home:u1", &root, "needle", 10).unwrap().len(), 1);
        fs::write(root.join("note.txt"), b"").unwrap();
        mark_dirty(&config, "home:u1", "note.txt", "file.updated", None).unwrap();
        assert!(search_paths(&config, "home:u1", &root, "needle", 10).unwrap().is_empty());
        process_jobs(&config, "incremental", 4).unwrap();
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        assert!(search_paths(&config, "home:u1", &root, "needle", 10).unwrap().is_empty());
        assert_eq!(
            db::open_readonly(&config.db)
                .unwrap()
                .query_row("SELECT search_text_state FROM file_catalog WHERE path='note.txt'", [], |row| row
                    .get::<_, String>(0))
                .unwrap(),
            "empty"
        );
    }
    #[test]
    fn operation_replay_is_idempotent_and_records_a_content_version() {
        let (_temporary, config, root) = fixture();
        fs::write(root.join("note.txt"), b"content").unwrap();
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        assert!(
            mark_dirty_operation(&config, "home:u1", "note.txt", "file.updated", None, None, "operation-1", "u1", 7)
                .unwrap()
        );
        assert!(
            !mark_dirty_operation(&config, "home:u1", "note.txt", "file.updated", None, None, "operation-1", "u1", 7)
                .unwrap()
        );
        let conn = db::open_readonly(&config.db).unwrap();
        let(old,new,actor,epoch)=conn.query_row("SELECT old_content_version,content_version,actor_id,permission_epoch FROM core_events WHERE operation_id='operation-1'",[],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,i64>(1)?,row.get::<_,String>(2)?,row.get::<_,i64>(3)?))).unwrap();
        assert_eq!(new, old + 1);
        assert_eq!(actor, "u1");
        assert_eq!(epoch, 7);
        assert_eq!(
            conn.query_row("SELECT content_version FROM file_catalog WHERE path='note.txt'", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            new
        );
    }
    #[test]
    fn rename_and_reordered_duplicate_notifications_retire_old_descendants() {
        let (_temporary, config, root) = fixture();
        fs::create_dir(root.join("before")).unwrap();
        fs::write(root.join("before/note.txt"), b"payload").unwrap();
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        let conn = db::open_readonly(&config.db).unwrap();
        let id: String = conn
            .query_row("SELECT file_id FROM file_catalog WHERE path='before/note.txt'", [], |row| row.get(0))
            .unwrap();
        drop(conn);
        fs::rename(root.join("before"), root.join("after")).unwrap();
        mark_dirty(&config, "home:u1", "after", "file.renamed", Some("before")).unwrap();
        mark_dirty(&config, "home:u1", "before", "catalog.inotify", None).unwrap();
        mark_dirty(&config, "home:u1", "after/note.txt", "catalog.inotify", None).unwrap();
        process_jobs(&config, "after-restart", 16).unwrap();
        let conn = db::open_readonly(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM file_catalog WHERE deleted=0 AND path LIKE 'before%'", [], |row| row
                .get::<_, i64>(
                0
            ))
            .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row("SELECT file_id FROM file_catalog WHERE path='after/note.txt' AND deleted=0", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            id
        );
    }
    #[test]
    fn exact_tokens_partial_names_and_korean_normalization_are_merged() {
        let (_temporary, config, root) = fixture();
        fs::write(root.join("exact.txt"), b"needle").unwrap();
        fs::write(root.join("xxneedlezz.bin"), b"binary").unwrap();
        let decomposed = "한글-REPORT.txt";
        fs::write(root.join(decomposed), "본문").unwrap();
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        assert_eq!(search_paths(&config, "home:u1", &root, "needle", 10).unwrap(), ["exact.txt", "xxneedlezz.bin"]);
        assert_eq!(search_paths(&config, "home:u1", &root, "한글-report", 10).unwrap(), [decomposed]);
        assert_eq!(search_paths(&config, "home:u1", &root, "한글", 10).unwrap(), [decomposed]);
    }
    #[test]
    fn a_restart_scan_keeps_words_text_and_versions_and_still_finds_missed_changes() {
        let temporary = tempfile::tempdir().unwrap();
        let config = Config::test(temporary.path());
        db::initialize(&config).unwrap();
        let root = temporary.path().join("home");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("kept.txt"), b"steady needle").unwrap();
        fs::write(root.join("sub/edited.txt"), b"before").unwrap();
        fs::write(root.join("gone.txt"), b"gone").unwrap();
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        let row = |path: &str| {
            db::open(&config.db).unwrap().query_row("SELECT content_version,search_text,content_pending,deleted,(SELECT count(*) FROM catalog_terms t WHERE t.namespace=f.namespace AND t.path=f.path) FROM file_catalog f WHERE namespace='home:u1' AND path=?",params![path],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,bool>(2)?,r.get::<_,bool>(3)?,r.get::<_,i64>(4)?))).unwrap()
        };
        let kept = row("kept.txt");
        assert!(kept.1.contains("needle") && kept.4 > 0);
        // While the service was down one file was edited, one added and one removed.
        fs::write(root.join("sub/edited.txt"), b"afterwards").unwrap();
        fs::write(root.join("new.txt"), b"fresh").unwrap();
        fs::remove_file(root.join("gone.txt")).unwrap();
        request_rescan(&config, "home:u1", "catalog.watch-startup").unwrap();
        assert_eq!(row("kept.txt"), kept, "asking for a scan must not discard the index");
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        assert_eq!(row("kept.txt"), kept);
        assert_eq!(row("sub/edited.txt").1, "afterwards");
        assert!(
            search_paths(&config, "home:u1", &root, "afterwards", 10)
                .unwrap()
                .iter()
                .any(|path| format!("{path:?}").contains("edited.txt"))
        );
        assert_eq!(row("new.txt").1, "fresh");
        assert!(row("new.txt").4 > 0);
        assert!(row("gone.txt").3);
        let state: (bool, bool) = db::open(&config.db)
            .unwrap()
            .query_row("SELECT dirty,full_required FROM catalog_state WHERE namespace='home:u1'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(state, (false, false));
    }
    #[test]
    fn words_are_added_for_a_row_replaced_while_the_scan_was_walking() {
        let temporary = tempfile::tempdir().unwrap();
        let config = Config::test(temporary.path());
        db::initialize(&config).unwrap();
        let root = temporary.path().join("home");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("quarterly.bin"), b"x").unwrap();
        reconcile_namespace(&config, "home:u1", &root).unwrap();
        reconcile_namespace_observed(&config, "home:u1", &root, None, || {
            db::open(&config.db)?.execute("UPDATE file_catalog SET size=99 WHERE path='quarterly.bin'", [])?;
            Ok(())
        })
        .unwrap();
        let(size,words):(i64,i64)=db::open(&config.db).unwrap().query_row("SELECT size,(SELECT count(*) FROM catalog_terms WHERE path='quarterly.bin' AND token='quarterly') FROM file_catalog WHERE path='quarterly.bin'",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!((size, words), (1, 1));
    }
    #[test]
    fn a_name_search_does_not_read_every_file_record() {
        let temporary = tempfile::tempdir().unwrap();
        let config = Config::test(temporary.path());
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        let user = auth::SessionUser {
            id: "u1".into(),
            username: "guest".into(),
            role: "user".into(),
            state: "active".into(),
            quota_bytes: 100,
            must_change_password: false,
            session_epoch: 0,
            guest: false,
            created: 1,
            password_changed: 1,
            privacy_mode: false,
            csrf: "csrf".into(),
            sid: "session-a".into(),
            restricted: false,
            device_id: "device-a".into(),
            display_name: String::new(),
            email: String::new(),
            timezone: String::new(),
            locale: String::new(),
        };
        let filter = SearchFilter { user: &user, scope: "home", tag: "", favorite: false };
        search_candidates_in(&conn, "home:u1", "report plan", Some(&filter), 100, 0).unwrap();
        let mut sql = String::new();
        let mut values = Vec::new();
        append_search_filter(&mut sql, &mut values, Some(&filter)).unwrap();
        assert!(
            !sql.split("EXISTS").skip(1).any(|part| part.contains("f.")),
            "the rights must be checked once, not for every file: {sql}"
        );
        for (query, index) in [
            (
                "SELECT path FROM file_catalog INDEXED BY file_catalog_name_idx WHERE namespace='x' AND deleted=0 AND (name_fold LIKE '%a%' OR lower(path) LIKE '%a%')",
                "COVERING INDEX file_catalog_name_idx",
            ),
            (
                "SELECT path FROM file_catalog INDEXED BY file_catalog_text_idx WHERE namespace='x' AND deleted=0 AND search_text_state='ready' AND search_text LIKE '%a%'",
                "INDEX file_catalog_text_idx",
            ),
        ] {
            let plan = conn
                .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
                .unwrap()
                .query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
                .join(" ");
            assert!(plan.contains(index), "{plan}");
        }
    }
}
