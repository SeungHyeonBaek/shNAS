//! Namespace change feeds are projections of committed catalog observations.
//! HTTP reads never walk a namespace or repair the catalog. Bootstrap cursors
//! protect their fixed checkpoint against pruning until their bounded lease ends.
use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, security,
};
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use subtle::ConstantTimeEq;

pub const MAX_CHANGES: i64 = 1000;
pub const HISTORY_TAIL: i64 = 100_000;
const BOOTSTRAP_TTL: i64 = 900;
const CURSOR_TTL: i64 = 90 * 86_400;

pub fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(include_str!("schema81_sync.sql"))?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Object {
    pub file_id: String,
    pub path: String,
    pub revision: i64,
    pub size: i64,
    pub mtime_ns: i64,
    pub ctime_ns: i64,
    pub device: i64,
    pub inode: i64,
    pub deleted: bool,
    pub updated: i64,
}
fn object_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Object> {
    Ok(Object {
        file_id: row.get(0)?,
        path: row.get(1)?,
        revision: row.get(2)?,
        size: row.get(3)?,
        mtime_ns: row.get(4)?,
        ctime_ns: row.get(5)?,
        device: row.get(6)?,
        inode: row.get(7)?,
        deleted: row.get(8)?,
        updated: row.get(9)?,
    })
}
pub(crate) fn object_in(conn: &Connection, namespace: &str, id: &str) -> Result<Option<Object>> {
    Ok(conn.prepare_cached("SELECT file_id,path,revision,size,mtime_ns,ctime_ns,device,inode,deleted,updated FROM sync_namespace_objects WHERE namespace=? AND file_id=?")?.query_row(params![namespace,id],object_row).optional()?)
}
pub(crate) fn object_by_path_in(conn: &Connection, namespace: &str, path: &str) -> Result<Option<Object>> {
    Ok(conn.prepare_cached("SELECT file_id,path,revision,size,mtime_ns,ctime_ns,device,inode,deleted,updated FROM sync_namespace_objects WHERE namespace=? AND path=? AND deleted=0")?.query_row(params![namespace,path],object_row).optional()?)
}
pub(crate) fn etag(size: i64, mtime: i64, ctime: i64) -> String {
    format!("\"{mtime:x}-{size:x}-{ctime:x}\"")
}
pub(crate) fn object_json(object: &Object) -> Value {
    json!({"v":1,"file_id":object.file_id,"path":object.path,"revision":object.revision,"size":object.size,"mtime_ns":object.mtime_ns,"ctime_ns":object.ctime_ns,"etag":etag(object.size,object.mtime_ns,object.ctime_ns),"deleted":object.deleted})
}

fn ensure_namespace(conn: &Connection, namespace: &str, now: i64) -> Result<()> {
    conn.prepare_cached("INSERT INTO sync_namespace_state(namespace,epoch,updated) VALUES(?,lower(hex(randomblob(16))),?) ON CONFLICT(namespace) DO NOTHING")?.execute(params![namespace,now])?;
    Ok(())
}
fn emit(
    tx: &Transaction<'_>,
    namespace: &str,
    object: &Object,
    kind: &str,
    old_path: Option<&str>,
    now: i64,
) -> Result<()> {
    ensure_namespace(tx, namespace, now)?;
    tx.prepare_cached("INSERT INTO sync_namespace_changes(namespace,file_id,kind,path,old_path,revision,size,mtime_ns,ctime_ns,created) VALUES(?,?,?,?,?,?,?,?,?,?)")?.execute(params![namespace,object.file_id,kind,object.path,old_path,object.revision,object.size,object.mtime_ns,object.ctime_ns,now])?;
    let sequence = tx.last_insert_rowid();
    tx.prepare_cached("INSERT INTO sync_namespace_objects(namespace,file_id,path,revision,size,mtime_ns,ctime_ns,device,inode,deleted,updated,last_seq) VALUES(?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(namespace,file_id) DO UPDATE SET path=excluded.path,revision=excluded.revision,size=excluded.size,mtime_ns=excluded.mtime_ns,ctime_ns=excluded.ctime_ns,device=excluded.device,inode=excluded.inode,deleted=excluded.deleted,updated=excluded.updated,last_seq=excluded.last_seq")?.execute(params![namespace,object.file_id,object.path,object.revision,object.size,object.mtime_ns,object.ctime_ns,object.device,object.inode,object.deleted,now,sequence])?;
    tx.prepare_cached("UPDATE sync_namespace_state SET max_seq=MAX(max_seq,?),updated=? WHERE namespace=?")?
        .execute(params![sequence, now, namespace])?;
    Ok(())
}
fn project_one(tx: &Transaction<'_>, namespace: &str, id: &str, now: i64) -> Result<bool> {
    let mut rows = {
        let mut statement=tx.prepare_cached("SELECT file_id,path,content_version,size,modified_ns,ctime_ns,device,inode,deleted,updated FROM file_catalog WHERE namespace=? AND file_id=? AND deleted=0 AND directory=0 LIMIT 2")?;
        statement.query_map(params![namespace, id], object_row)?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    if rows.len() > 1 {
        bail!("sync-catalog-identity-conflict")
    }
    let old = object_in(tx, namespace, id)?;
    let current = rows.pop();
    match (old, current) {
        (None, None) => Ok(false),
        (Some(old), None) => {
            if old.deleted {
                return Ok(false);
            }
            let mut retired = old;
            retired.deleted = true;
            retired.revision = retired.revision.checked_add(1).context("sync-revision-overflow")?;
            emit(tx, namespace, &retired, "delete", None, now)?;
            Ok(true)
        }
        (old, Some(mut current)) => {
            if let Some(displaced) = object_by_path_in(tx, namespace, &current.path)? {
                if displaced.file_id != id {
                    let still_live:bool=tx.prepare_cached("SELECT EXISTS(SELECT 1 FROM file_catalog WHERE namespace=? AND file_id=? AND directory=0 AND deleted=0)")?.query_row(params![namespace,displaced.file_id],|row|row.get(0))?;
                    if still_live {
                        bail!("sync-catalog-identity-conflict")
                    }
                    let mut retired = displaced;
                    retired.deleted = true;
                    retired.revision = retired.revision.checked_add(1).context("sync-revision-overflow")?;
                    emit(tx, namespace, &retired, "delete", None, now)?;
                }
            }
            // content_version also fences pending catalog/AV/FTS work. A late
            // duplicate watcher notification can advance that fence without
            // changing the observed file. Sync revisions describe the observed
            // namespace object: do not turn that internal invalidation into a
            // remote edit. A real change still compares the complete physical
            // identity, including nanosecond ctime, and advances monotonically.
            let changed = old.as_ref().is_none_or(|old| {
                old.deleted
                    || old.path != current.path
                    || old.size != current.size
                    || old.mtime_ns != current.mtime_ns
                    || old.ctime_ns != current.ctime_ns
                    || old.device != current.device
                    || old.inode != current.inode
            });
            if !changed {
                return Ok(false);
            }
            let kind = if old.as_ref().is_some_and(|old| old.path != current.path) {
                "rename"
            } else if old.as_ref().is_some_and(|old| !old.deleted) {
                "update"
            } else {
                "create"
            };
            let old_path = old.as_ref().filter(|old| old.path != current.path).map(|old| old.path.as_str());
            if let Some(old) = old.as_ref() {
                current.revision = current.revision.max(old.revision.checked_add(1).context("sync-revision-overflow")?)
            }
            emit(tx, namespace, &current, kind, old_path, now)?;
            Ok(true)
        }
    }
}

/// Work is capped independently of the number of files. Dirty IDs remain
/// durable when a process stops; committing the event and removing its ID is
/// one transaction, so replay cannot duplicate a revision.
pub fn project_pending(config: &Config, namespace: Option<&str>, maximum: usize) -> Result<usize> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let now = auth::now();
    tx.execute("INSERT INTO sync_namespace_state(namespace,epoch,updated) SELECT namespace,lower(hex(randomblob(16))),? FROM catalog_state WHERE 1 ON CONFLICT(namespace) DO NOTHING",params![now])?;
    let ids = {
        let mut statement=tx.prepare("SELECT d.id,d.namespace,d.file_id FROM sync_projection_dirty d JOIN catalog_state s ON s.namespace=d.namespace WHERE (? IS NULL OR d.namespace=?) AND s.full_required=0 AND NOT EXISTS(SELECT 1 FROM file_catalog f WHERE f.namespace=d.namespace AND f.file_id=d.file_id AND f.deleted=0 AND f.content_pending=1) ORDER BY d.id LIMIT ?")?;
        statement
            .query_map(params![namespace, namespace, maximum.clamp(1, 1024) as i64], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut touched = BTreeSet::new();
    for (dirty_id, namespace, id) in &ids {
        project_one(&tx, namespace, id, now)?;
        tx.prepare_cached("DELETE FROM sync_projection_dirty WHERE id=?")?.execute(params![dirty_id])?;
        touched.insert(namespace.clone());
    }
    if let Some(namespace) = namespace {
        touched.insert(namespace.to_owned());
    }
    // An empty namespace also completes its first bootstrap without any file IDs.
    tx.execute("UPDATE sync_namespace_state SET initialized=1,updated=? WHERE initialized=0 AND EXISTS(SELECT 1 FROM catalog_state s WHERE s.namespace=sync_namespace_state.namespace AND s.full_required=0 AND s.dirty=0 AND s.last_scan>0) AND NOT EXISTS(SELECT 1 FROM sync_projection_dirty d WHERE d.namespace=sync_namespace_state.namespace)",params![now])?;
    tx.commit()?;
    Ok(ids.len())
}

/// Several committed batches in a row for the worker. Each one lets other writers in; the time
/// limit keeps the worker's other queues moving while a large library is taken in.
pub fn project_for(config: &Config, maximum: usize, time: std::time::Duration) -> Result<usize> {
    let started = std::time::Instant::now();
    let mut total = 0;
    loop {
        let done = project_pending(config, None, maximum)?;
        total += done;
        if done < maximum || started.elapsed() >= time {
            return Ok(total);
        }
    }
}

pub fn project_paths(config: &Config, namespace: &str, paths: &[&str]) -> Result<()> {
    if paths.is_empty() || paths.len() > 2 {
        bail!("invalid-sync-request")
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut ids = BTreeSet::new();
    for path in paths {
        let mut statement=tx.prepare("SELECT file_id FROM file_catalog WHERE namespace=? AND path=? AND directory=0 UNION SELECT file_id FROM sync_namespace_objects WHERE namespace=? AND path=?")?;
        for id in statement.query_map(params![namespace, path, namespace, path], |row| row.get::<_, String>(0))? {
            ids.insert(id?);
        }
    }
    for id in ids {
        let pending:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM file_catalog WHERE namespace=? AND file_id=? AND content_pending=1 AND deleted=0)",params![namespace,id],|row|row.get(0))?;
        if pending {
            bail!("sync-catalog-building")
        }
        project_one(&tx, namespace, &id, auth::now())?;
        tx.execute("DELETE FROM sync_projection_dirty WHERE namespace=? AND file_id=?", params![namespace, id])?;
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn state(conn: &Connection, namespace: &str) -> Result<(String, i64, i64)> {
    let state = conn
        .query_row(
            "SELECT epoch,min_cursor,max_seq,initialized FROM sync_namespace_state WHERE namespace=?",
            params![namespace],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?, row.get::<_, bool>(3)?)),
        )
        .optional()?
        .context("sync-catalog-building")?;
    if !state.3 {
        bail!("sync-catalog-building")
    }
    Ok((state.0, state.1, state.2))
}

pub(crate) fn prune_history(conn: &Connection, namespace: &str, tail: i64, now: i64) -> Result<i64> {
    conn.execute("DELETE FROM sync_bootstrap_leases WHERE expires<=?", params![now])?;
    let current = conn
        .query_row("SELECT min_cursor FROM sync_namespace_state WHERE namespace=?", params![namespace], |row| {
            row.get::<_, i64>(0)
        })
        .optional()?
        .unwrap_or(0);
    let leased: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_bootstrap_leases WHERE namespace=? AND expires>?)",
        params![namespace, now],
        |row| row.get(0),
    )?;
    if leased {
        return Ok(current);
    }
    let cutoff = conn
        .query_row(
            "SELECT seq FROM sync_namespace_changes WHERE namespace=? ORDER BY seq DESC LIMIT 1 OFFSET ?",
            params![namespace, tail.max(1) - 1],
            |row| row.get::<_, i64>(0),
        )
        .optional()?;
    let Some(cutoff) = cutoff else { return Ok(current) };
    let floor = current.max(cutoff.saturating_sub(1));
    conn.execute(
        "UPDATE sync_namespace_state SET min_cursor=MAX(min_cursor,?),updated=? WHERE namespace=?",
        params![floor, now, namespace],
    )?;
    conn.execute("DELETE FROM sync_namespace_changes WHERE namespace=? AND seq<=? AND NOT EXISTS(SELECT 1 FROM sync_namespace_objects o WHERE o.namespace=sync_namespace_changes.namespace AND o.file_id=sync_namespace_changes.file_id AND o.deleted=0 AND o.last_seq=sync_namespace_changes.seq)",params![namespace,floor])?;
    Ok(floor)
}
pub fn maintenance(config: &Config) -> Result<usize> {
    let mut conn = db::open(&config.db)?;
    let namespaces = {
        let mut s = conn.prepare("SELECT namespace FROM sync_namespace_state ORDER BY namespace")?;
        s.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for namespace in &namespaces {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        prune_history(&tx, namespace, HISTORY_TAIL, auth::now())?;
        tx.commit()?;
    }
    Ok(namespaces.len())
}
fn change_json(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let size: i64 = row.get(6)?;
    let mtime: i64 = row.get(7)?;
    let ctime: i64 = row.get(8)?;
    Ok(
        json!({"seq":row.get::<_,i64>(0)?,"file_id":row.get::<_,String>(1)?,"kind":row.get::<_,String>(2)?,"path":row.get::<_,String>(3)?,"old_path":row.get::<_,Option<String>>(4)?,"revision":row.get::<_,i64>(5)?,"size":size,"mtime_ns":mtime,"ctime_ns":ctime,"etag":etag(size,mtime,ctime)}),
    )
}
const PAGE_QUERY: &str = "SELECT seq,file_id,kind,path,old_path,revision,size,mtime_ns,ctime_ns FROM sync_namespace_changes WHERE namespace=? AND seq>? AND seq<=? AND (?='' OR path=? OR instr(path,?||'/')=1 OR old_path=? OR instr(old_path,?||'/')=1) ORDER BY seq LIMIT ?";
fn page(
    conn: &Connection,
    namespace: &str,
    after: i64,
    checkpoint: i64,
    limit: i64,
    prefix: &str,
) -> Result<(Vec<Value>, bool, i64)> {
    let mut statement = conn.prepare(PAGE_QUERY)?;
    let mut items = statement
        .query_map(
            params![namespace, after, checkpoint, prefix, prefix, prefix, prefix, prefix, limit + 1],
            change_json,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = items.len() > limit as usize;
    if more {
        items.truncate(limit as usize)
    }
    let position =
        if more { items.last().and_then(|v| v["seq"].as_i64()).context("invalid-sync-cursor")? } else { checkpoint };
    Ok((items, more, position))
}
pub fn changes_legacy(
    config: &Config,
    namespace: &str,
    cursor: i64,
    limit: i64,
    prefix: &str,
    bootstrap: bool,
) -> Result<Value> {
    if cursor < 0 {
        bail!("invalid-sync-cursor")
    }
    let mut conn = db::open_readonly(&config.db)?;
    let tx = conn.transaction()?;
    let (_, floor, maximum) = state(&tx, namespace)?;
    if cursor > maximum {
        bail!("invalid-sync-cursor")
    }
    if !bootstrap && cursor > 0 && cursor < floor {
        bail!("sync-resync-required")
    }
    let (items, more, next) = page(&tx, namespace, cursor, maximum, limit.clamp(1, MAX_CHANGES), prefix)?;
    Ok(
        json!({"v":1,"scope":"home","cursor":next,"min_cursor":floor,"bootstrap":bootstrap,"has_more":more,"items":items}),
    )
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    v: u8,
    context: String,
    position: i64,
    checkpoint: i64,
    lease: Option<String>,
    expires: i64,
}
fn context(config: &Config, user: &SessionUser, namespace: &str, prefix: &str, epoch: &str) -> Result<String> {
    let mut data = b"shnas/sync-context/v2\0".to_vec();
    data.extend(serde_json::to_vec(&(&user.id, user.session_epoch, namespace, prefix, epoch))?);
    Ok(hex::encode(security::hmac_sha256(&config.secret, &data)))
}
fn seal(config: &Config, cursor: &Cursor) -> Result<String> {
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(cursor)?);
    let mut data = b"shnas/sync-cursor/v2\0".to_vec();
    data.extend_from_slice(payload.as_bytes());
    let signature = URL_SAFE_NO_PAD.encode(security::hmac_sha256(&config.secret, &data));
    Ok(format!("sc2.{payload}.{signature}"))
}
fn open(config: &Config, raw: &str) -> Result<Cursor> {
    if raw.len() > 2048 {
        bail!("invalid-sync-cursor")
    };
    let mut parts = raw.split('.');
    if parts.next() != Some("sc2") {
        bail!("invalid-sync-cursor")
    }
    let payload = parts.next().context("invalid-sync-cursor")?;
    let signature = parts.next().context("invalid-sync-cursor")?;
    if parts.next().is_some() {
        bail!("invalid-sync-cursor")
    }
    let mut data = b"shnas/sync-cursor/v2\0".to_vec();
    data.extend_from_slice(payload.as_bytes());
    let expected = security::hmac_sha256(&config.secret, &data);
    let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| anyhow::anyhow!("invalid-sync-cursor"))?;
    if signature.len() != 32 || !bool::from(signature.as_slice().ct_eq(expected.as_slice())) {
        bail!("invalid-sync-cursor")
    }
    let cursor: Cursor =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).map_err(|_| anyhow::anyhow!("invalid-sync-cursor"))?)
            .map_err(|_| anyhow::anyhow!("invalid-sync-cursor"))?;
    if cursor.v != 2 || cursor.position < 0 || cursor.checkpoint < cursor.position || cursor.context.len() != 64 {
        bail!("invalid-sync-cursor")
    };
    Ok(cursor)
}
fn namespace_tag(namespace: &str) -> String {
    hex::encode(&security::sha256(namespace.as_bytes())[..16])
}
pub fn qualified_id(namespace: &str, id: &str) -> String {
    format!("sf2.{}.{}", namespace_tag(namespace), URL_SAFE_NO_PAD.encode(id.as_bytes()))
}
pub fn unqualified_id(namespace: &str, raw: &str) -> Result<String> {
    if raw.len() > 256 {
        bail!("sync-file-not-found")
    };
    let mut parts = raw.split('.');
    if parts.next() != Some("sf2") || parts.next() != Some(namespace_tag(namespace).as_str()) {
        bail!("sync-file-not-found")
    }
    let part = parts.next().context("sync-file-not-found")?;
    if parts.next().is_some() {
        bail!("sync-file-not-found")
    };
    let id = String::from_utf8(URL_SAFE_NO_PAD.decode(part).map_err(|_| anyhow::anyhow!("sync-file-not-found"))?)
        .map_err(|_| anyhow::anyhow!("sync-file-not-found"))?;
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|v| v.is_ascii_alphanumeric() || matches!(v, b'_' | b'-')) {
        bail!("sync-file-not-found")
    };
    Ok(id)
}
pub fn v2_object(namespace: &str, scope: &str, mut value: Value) -> Value {
    if let Some(id) = value.get("file_id").and_then(Value::as_str) {
        let id = qualified_id(namespace, id);
        value["file_id"] = json!(id);
    }
    for key in ["seq", "revision", "size", "mtime_ns", "ctime_ns"] {
        if let Some(n) = value.get(key).and_then(Value::as_i64) {
            value[key] = json!(n.to_string());
        }
    }
    value["v"] = json!(2);
    value["scope"] = json!(scope);
    value
}

/// The caller checks the current account, namespace ACL and token scope before
/// every invocation. Context binds the cursor to that principal, epoch, scope
/// and prefix; a cursor never grants authorization on its own.
pub fn changes_v2(
    config: &Config,
    user: &SessionUser,
    namespace: &str,
    scope: &str,
    raw: &str,
    limit: i64,
    prefix: &str,
) -> Result<Value> {
    let now = auth::now();
    let parsed = if raw.is_empty() { None } else { Some(open(config, raw)?) };
    let mut conn = db::open(&config.db)?;
    // Bootstrap completion writes its lease. Acquire the writer reservation
    // before reading its snapshot so another writer cannot cause a WAL upgrade
    // failure after the page has already been selected. Incremental GETs remain
    // read transactions.
    let writes_lease = parsed.as_ref().map_or(true, |cursor| cursor.lease.is_some());
    let tx = conn.transaction_with_behavior(if writes_lease {
        rusqlite::TransactionBehavior::Immediate
    } else {
        rusqlite::TransactionBehavior::Deferred
    })?;
    let (epoch, floor, maximum) = state(&tx, namespace)?;
    let binding = context(config, user, namespace, prefix, &epoch)?;
    let mut cursor = if raw.is_empty() {
        tx.execute("DELETE FROM sync_bootstrap_leases WHERE expires<=?", params![now])?;
        let (total, owned): (i64, i64) = tx.query_row(
            "SELECT count(*),COALESCE(SUM(owner_id=? AND completed_at IS NULL),0) FROM sync_bootstrap_leases",
            params![user.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if total >= 4096 || owned >= 8 {
            bail!("sync-bootstrap-capacity")
        }
        let id = security::random_token(24);
        let expires = now + BOOTSTRAP_TTL;
        tx.execute("INSERT INTO sync_bootstrap_leases(id,namespace,owner_id,context,checkpoint,expires,created) VALUES(?,?,?,?,?,?,?)",params![id,namespace,user.id,binding,maximum,expires,now])?;
        Cursor { v: 2, context: binding.clone(), position: 0, checkpoint: maximum, lease: Some(id), expires }
    } else {
        parsed.context("invalid-sync-cursor")?
    };
    if cursor.context != binding || cursor.expires <= now {
        bail!("sync-resync-required")
    }
    let bootstrap = cursor.lease.is_some();
    if let Some(id) = cursor.lease.as_ref() {
        let valid:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM sync_bootstrap_leases WHERE id=? AND namespace=? AND owner_id=? AND context=? AND checkpoint=? AND expires>?)",params![id,namespace,user.id,binding,cursor.checkpoint,now],|row|row.get(0))?;
        if !valid || cursor.checkpoint > maximum {
            bail!("sync-resync-required")
        }
    } else {
        if cursor.position < floor {
            bail!("sync-resync-required")
        }
        if cursor.position > maximum {
            bail!("invalid-sync-cursor")
        };
        cursor.checkpoint = maximum;
    }
    let (items, more, position) =
        page(&tx, namespace, cursor.position, cursor.checkpoint, limit.clamp(1, MAX_CHANGES), prefix)?;
    let checkpoint = cursor.checkpoint;
    cursor.position = position;
    if !more {
        if let Some(id) = cursor.lease.take() {
            // Preserve the fixed checkpoint and original expiry for a client
            // whose final page acknowledgement is lost. Completed leases are
            // bounded by the same global cap and expiry as active leases.
            tx.execute(
                "UPDATE sync_bootstrap_leases SET completed_at=COALESCE(completed_at,?) WHERE id=?",
                params![now, id],
            )?;
        }
        cursor.expires = now + CURSOR_TTL;
    }
    let next = seal(config, &cursor)?;
    let pending:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM sync_projection_dirty WHERE namespace=?) OR EXISTS(SELECT 1 FROM catalog_state WHERE namespace=? AND dirty=1)",params![namespace,namespace],|row|row.get(0))?;
    tx.commit()?;
    let items = items.into_iter().map(|value| v2_object(namespace, scope, value)).collect::<Vec<_>>();
    Ok(
        json!({"v":2,"scope":scope,"cursor":next,"checkpoint":checkpoint.to_string(),"bootstrap":bootstrap,"bootstrap_complete":bootstrap&&!more,"has_more":more,"pending_observation":pending,"items":items}),
    )
}

pub fn capabilities() -> Value {
    json!({"v":2,"feed_versions":[1,2],"scopes":["home","shared","team"],"v1_scope":"home","cursor":"namespace-principal-prefix-bound","bootstrap":"fixed-checkpoint-with-lease","bootstrap_ttl_seconds":BOOTSTRAP_TTL,"maximum_page":MAX_CHANGES,"integer_encoding":"decimal-string","file_id":"namespace-qualified","observation":"catalog-worker","same_inode_download":"observed-open-file","concurrent_replace":"preserve-displaced-version"})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog, sync_catalog};
    use std::{
        collections::BTreeMap,
        fs,
        net::{IpAddr, Ipv4Addr},
        path::Path,
        sync::Arc,
    };

    fn config(root: &Path) -> Config {
        Config {
            root: root.into(),
            db: root.join(".shnas.db"),
            static_root: root.join("web"),
            host: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            secret: Arc::new(b"sync-v2-contract-secret".to_vec()),
            session_ttl: 3600,
            device_ttl: 86400,
            max_upload: 32 * 1024 * 1024,
            default_quota_admin: 1024 * 1024 * 1024,
            default_quota_user: 1024 * 1024 * 1024,
            total_quota_bytes: 2 * 1024 * 1024 * 1024,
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
    fn user(id: &str) -> SessionUser {
        SessionUser {
            id: id.into(),
            username: id.into(),
            role: "user".into(),
            state: "active".into(),
            quota_bytes: 1024 * 1024 * 1024,
            must_change_password: false,
            session_epoch: 0,
            guest: false,
            created: 1,
            password_changed: 1,
            privacy_mode: false,
            csrf: "fixture".into(),
            sid: "fixture".into(),
            restricted: false,
            device_id: String::new(),
            display_name: String::new(),
            email: String::new(),
            timezone: String::new(),
            locale: String::new(),
        }
    }
    fn setup() -> (tempfile::TempDir, Config, SessionUser, SessionUser) {
        let temporary = tempfile::tempdir().unwrap();
        let config = config(temporary.path());
        db::initialize(&config).unwrap();
        let alice = user("sync-alice");
        let bob = user("sync-bob");
        let conn = db::open(&config.db).unwrap();
        for principal in [&alice, &bob] {
            conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,'user','fixture',?,'active',1)",params![principal.id,principal.username,principal.quota_bytes]).unwrap();
            fs::create_dir_all(config.root.join("homes").join(&principal.id)).unwrap();
        }
        fs::create_dir_all(config.root.join("shared")).unwrap();
        drop(conn);
        (temporary, config, alice, bob)
    }
    fn feed(c: &Config, u: &SessionUser, scope: &str, cursor: &str, limit: i64, prefix: &str) -> Value {
        sync_catalog::changes_v2(c, u, scope, cursor, limit, prefix).unwrap()
    }
    fn apply(state: &mut BTreeMap<String, (String, String)>, page: &Value) {
        for item in page["items"].as_array().unwrap() {
            let id = item["file_id"].as_str().unwrap().to_owned();
            if item["kind"] == "delete" {
                state.remove(&id);
            } else {
                state.insert(
                    id,
                    (item["path"].as_str().unwrap().to_owned(), item["revision"].as_str().unwrap().to_owned()),
                );
            }
        }
    }

    #[test]
    fn request_reads_the_committed_catalog_without_walking_or_repairing_the_filesystem() {
        let (_t, c, u, _) = setup();
        let home = auth::scope_root(&c, &u, "home").unwrap();
        fs::write(home.join("first"), b"one").unwrap();
        sync_catalog::reconcile(&c, &u, "home").unwrap();
        let first = feed(&c, &u, "home", "", 100, "");
        let cursor = first["cursor"].as_str().unwrap();
        assert_eq!(first["items"].as_array().unwrap().len(), 1);
        // Even an unavailable directory is not opened by a change-feed GET.
        let held = home.with_file_name("held-home");
        fs::rename(&home, &held).unwrap();
        let cached = feed(&c, &u, "home", cursor, 100, "");
        assert!(cached["items"].as_array().unwrap().is_empty());
        fs::rename(&held, &home).unwrap();
        fs::write(home.join("late"), b"two").unwrap();
        assert!(feed(&c, &u, "home", cursor, 100, "")["items"].as_array().unwrap().is_empty());
        sync_catalog::reconcile(&c, &u, "home").unwrap();
        let observed = feed(&c, &u, "home", cursor, 100, "");
        assert_eq!(observed["items"].as_array().unwrap().len(), 1);
        assert_eq!(observed["items"][0]["path"], "late");
    }

    #[test]
    fn delayed_inotify_delivery_does_not_revise_an_already_observed_file() {
        use std::{ffi::CString, os::unix::fs::MetadataExt};
        let (_t, c, u, _) = setup();
        let home = auth::scope_root(&c, &u, "home").unwrap();
        let source = home.join("item.txt");
        fs::write(&source, b"first!").unwrap();
        sync_catalog::reconcile(&c, &u, "home").unwrap();
        let namespace = catalog::namespace(&u, "home");
        let initial = feed(&c, &u, "home", "", 100, "");
        let initial_revision = initial["items"][0]["revision"].as_str().unwrap().parse::<i64>().unwrap();
        let original = fs::metadata(&source).unwrap();
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        assert!(fd >= 0);
        struct WatchFd(i32);
        impl Drop for WatchFd {
            fn drop(&mut self) {
                unsafe {
                    libc::close(self.0);
                }
            }
        }
        let _watch = WatchFd(fd);
        let path = CString::new(home.as_os_str().as_encoded_bytes()).unwrap();
        assert!(unsafe { libc::inotify_add_watch(fd, path.as_ptr(), libc::IN_CLOSE_WRITE | libc::IN_ATTRIB) } >= 0);

        // The managed observer wins the race with delivery of a real queued
        // kernel notification. This is also a positive control for a same-size
        // in-place edit with its original mtime restored: ctime must detect it.
        fs::write(&source, b"second").unwrap();
        fs::File::open(&source)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(original.modified().unwrap()))
            .unwrap();
        let edited = fs::metadata(&source).unwrap();
        assert_eq!(edited.ino(), original.ino());
        assert_eq!(edited.len(), original.len());
        assert_eq!(edited.modified().unwrap(), original.modified().unwrap());
        assert_ne!((edited.ctime(), edited.ctime_nsec()), (original.ctime(), original.ctime_nsec()));
        sync_catalog::observe_paths(&c, &u, "home", &["item.txt"]).unwrap();
        let changed = feed(&c, &u, "home", initial["cursor"].as_str().unwrap(), 100, "");
        assert_eq!(changed["items"].as_array().unwrap().len(), 1);
        assert!(changed["items"][0]["revision"].as_str().unwrap().parse::<i64>().unwrap() > initial_revision);
        let id = unqualified_id(&namespace, changed["items"][0]["file_id"].as_str().unwrap()).unwrap();
        let before = {
            let conn = db::open_readonly(&c.db).unwrap();
            object_in(&conn, &namespace, &id).unwrap().unwrap()
        };
        let cursor = changed["cursor"].as_str().unwrap().to_owned();
        let checkpoint = changed["checkpoint"].clone();
        let mut buffer = [0u8; 4096];
        let length = unsafe { libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len()) };
        assert!(length > 0);
        let event = unsafe { std::ptr::read_unaligned(buffer.as_ptr().cast::<libc::inotify_event>()) };
        assert_ne!(event.mask & (libc::IN_CLOSE_WRITE | libc::IN_ATTRIB), 0);
        let name = &buffer[std::mem::size_of::<libc::inotify_event>()
            ..std::mem::size_of::<libc::inotify_event>() + event.len as usize];
        assert_eq!(std::ffi::CStr::from_bytes_until_nul(name).unwrap().to_bytes(), b"item.txt");

        // Apply the same production notification path once for the late batch
        // and once for an at-least-once duplicate, then run actual observers.
        for _ in 0..2 {
            catalog::mark_dirty(&c, &namespace, "item.txt", "catalog.inotify", None).unwrap();
            let pending = feed(&c, &u, "home", &cursor, 100, "");
            assert_eq!(pending["pending_observation"], true);
            catalog::process_jobs(&c, "late-inotify-fixture", 8).unwrap();
            project_pending(&c, Some(&namespace), 1024).unwrap();
            let after = {
                let conn = db::open_readonly(&c.db).unwrap();
                object_in(&conn, &namespace, &id).unwrap().unwrap()
            };
            assert_eq!(after, before);
            assert_eq!(object_json(&after)["etag"], object_json(&before)["etag"]);
            let page = feed(&c, &u, "home", &cursor, 100, "");
            assert!(page["items"].as_array().unwrap().is_empty());
            assert_eq!(page["checkpoint"], checkpoint);
            assert_eq!(page["pending_observation"], false);
        }
    }

    #[test]
    fn fixed_bootstrap_survives_concurrent_update_delete_and_history_pruning() {
        let (_t, c, u, _) = setup();
        let home = auth::scope_root(&c, &u, "home").unwrap();
        for name in ["a", "b", "c"] {
            fs::write(home.join(name), name).unwrap();
        }
        sync_catalog::reconcile(&c, &u, "home").unwrap();
        let initial = feed(&c, &u, "home", "", 1, "");
        assert_eq!(initial["has_more"], true);
        let checkpoint = initial["checkpoint"].clone();
        let first_id = initial["items"][0]["file_id"].as_str().unwrap();
        let conn = db::open(&c.db).unwrap();
        let mut all = conn
            .prepare("SELECT file_id,path FROM sync_namespace_objects WHERE namespace=? AND deleted=0 ORDER BY path")
            .unwrap();
        let paths = all
            .query_map(params![catalog::namespace(&u, "home")], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        drop(all);
        drop(conn);
        let changed = paths
            .iter()
            .find(|(id, _)| qualified_id(&catalog::namespace(&u, "home"), id) != first_id)
            .unwrap()
            .1
            .clone();
        fs::write(home.join(&changed), b"a later revision").unwrap();
        fs::remove_file(home.join(initial["items"][0]["path"].as_str().unwrap())).unwrap();
        sync_catalog::reconcile(&c, &u, "home").unwrap();
        let conn = db::open(&c.db).unwrap();
        assert_eq!(prune_history(&conn, &catalog::namespace(&u, "home"), 1, auth::now()).unwrap(), 0);
        drop(conn);
        let mut state = BTreeMap::new();
        apply(&mut state, &initial);
        let mut cursor = initial["cursor"].as_str().unwrap().to_owned();
        loop {
            let page = feed(&c, &u, "home", &cursor, 1, "");
            assert_eq!(page["checkpoint"], checkpoint);
            apply(&mut state, &page);
            cursor = page["cursor"].as_str().unwrap().to_owned();
            if page["has_more"] == false {
                assert_eq!(page["bootstrap_complete"], true);
                break;
            }
        }
        assert_eq!(state.len(), 3);
        assert!(state.values().all(|(_, revision)| revision == "1"));
        let delta = feed(&c, &u, "home", &cursor, 100, "");
        assert_eq!(delta["bootstrap"], false);
        assert_eq!(delta["items"].as_array().unwrap().len(), 2);
        apply(&mut state, &delta);
        assert_eq!(state.len(), 2);
        assert!(state.values().any(|(path, revision)| path == &changed && revision != "1"));
    }

    #[test]
    fn cursors_are_bound_to_principal_epoch_namespace_and_literal_prefix() {
        let (_t, c, alice, bob) = setup();
        fs::create_dir_all(c.root.join("shared/team_%")).unwrap();
        fs::write(c.root.join("shared/team_%/file"), b"x").unwrap();
        sync_catalog::reconcile(&c, &alice, "shared").unwrap();
        sync_catalog::reconcile(&c, &alice, "home").unwrap();
        let value = feed(&c, &alice, "shared", "", 100, "team_%");
        let raw = value["cursor"].as_str().unwrap();
        assert_eq!(
            sync_catalog::changes_v2(&c, &alice, "shared", raw, 100, "team_AX").unwrap_err().to_string(),
            "sync-resync-required"
        );
        assert_eq!(
            sync_catalog::changes_v2(&c, &bob, "shared", raw, 100, "team_%").unwrap_err().to_string(),
            "sync-resync-required"
        );
        assert_eq!(
            sync_catalog::changes_v2(&c, &alice, "home", raw, 100, "team_%").unwrap_err().to_string(),
            "sync-resync-required"
        );
        let mut tampered = raw.as_bytes().to_vec();
        let at = raw.find('.').unwrap() + 2;
        tampered[at] = if tampered[at] == b'A' { b'B' } else { b'A' };
        assert_eq!(
            sync_catalog::changes_v2(&c, &alice, "shared", std::str::from_utf8(&tampered).unwrap(), 100, "team_%")
                .unwrap_err()
                .to_string(),
            "invalid-sync-cursor"
        );
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE users SET session_epoch=session_epoch+1 WHERE id=?", params![alice.id]).unwrap();
        drop(conn);
        assert!(sync_catalog::changes_v2(&c, &alice, "shared", raw, 100, "team_%").is_err());
        let mut renewed = alice.clone();
        renewed.session_epoch += 1;
        assert_eq!(
            sync_catalog::changes_v2(&c, &renewed, "shared", raw, 100, "team_%").unwrap_err().to_string(),
            "sync-resync-required"
        );
    }

    #[test]
    fn team_read_and_write_permissions_are_current_on_each_scoped_request() {
        let (_t, c, alice, bob) = setup();
        let conn = db::open(&c.db).unwrap();
        conn.execute("INSERT INTO team_folders(id,name,storage,created,created_by) VALUES('sync-team','Sync Team','sync-team',1,?)",params![bob.id]).unwrap();
        conn.execute("INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES('sync-team','user',?,'read',1)",params![alice.id]).unwrap();
        drop(conn);
        fs::create_dir_all(c.root.join("teams/sync-team")).unwrap();
        fs::write(c.root.join("teams/sync-team/file"), b"x").unwrap();
        sync_catalog::reconcile(&c, &alice, "team:sync-team").unwrap();
        let value = feed(&c, &alice, "team:sync-team", "", 100, "");
        let item = &value["items"][0];
        let id =
            sync_catalog::decode_file_id(&c, &alice, "team:sync-team", item["file_id"].as_str().unwrap(), 2, false)
                .unwrap();
        assert_eq!(item["scope"], "team:sync-team");
        for key in ["revision", "size", "mtime_ns", "ctime_ns", "seq"] {
            assert!(item[key].is_string(), "{key}");
        }
        assert!(sync_catalog::decode_file_id(&c, &alice, "home", item["file_id"].as_str().unwrap(), 2, false).is_err());
        assert!(sync_catalog::rename_in(&c, &alice, "team:sync-team", &id, 1, "renamed").is_err());
        assert!(c.root.join("teams/sync-team/file").is_file());
        let conn = db::open(&c.db).unwrap();
        conn.execute("DELETE FROM folder_grants WHERE folder_id='sync-team' AND subject_id=?", params![alice.id])
            .unwrap();
        drop(conn);
        assert!(
            sync_catalog::changes_v2(&c, &alice, "team:sync-team", value["cursor"].as_str().unwrap(), 100, "").is_err()
        );
        assert!(sync_catalog::download_spec_in(&c, &alice, "team:sync-team", &id, 1).is_err());
        assert!(sync_catalog::changes_mode(&c, &bob, "team:sync-team", 0, 100, "", true).is_err());
    }

    #[test]
    fn expired_bootstrap_and_namespace_reset_require_an_explicit_new_bootstrap() {
        let (_t, c, u, _) = setup();
        let root = auth::scope_root(&c, &u, "home").unwrap();
        for name in ["a", "b"] {
            fs::write(root.join(name), b"x").unwrap();
        }
        sync_catalog::reconcile(&c, &u, "home").unwrap();
        let first = feed(&c, &u, "home", "", 1, "");
        let cursor = first["cursor"].as_str().unwrap();
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE sync_bootstrap_leases SET expires=0", []).unwrap();
        drop(conn);
        assert_eq!(
            sync_catalog::changes_v2(&c, &u, "home", cursor, 1, "").unwrap_err().to_string(),
            "sync-resync-required"
        );
        let fresh = feed(&c, &u, "home", "", 100, "");
        assert_eq!(fresh["items"].as_array().unwrap().len(), 2);
        let raw = fresh["cursor"].as_str().unwrap();
        let conn = db::open(&c.db).unwrap();
        conn.execute(
            "UPDATE sync_namespace_state SET epoch=lower(hex(randomblob(16))) WHERE namespace=?",
            params![catalog::namespace(&u, "home")],
        )
        .unwrap();
        drop(conn);
        assert_eq!(
            sync_catalog::changes_v2(&c, &u, "home", raw, 100, "").unwrap_err().to_string(),
            "sync-resync-required"
        );
    }

    #[test]
    fn completed_bootstraps_release_active_capacity_and_keep_final_page_replay() {
        let (_t, c, u, _) = setup();
        let home = auth::scope_root(&c, &u, "home").unwrap();
        for name in ["a", "b"] {
            fs::write(home.join(name), b"original").unwrap();
        }
        sync_catalog::reconcile(&c, &u, "home").unwrap();
        let first = feed(&c, &u, "home", "", 1, "");
        let request = first["cursor"].as_str().unwrap();
        let complete = feed(&c, &u, "home", request, 1, "");
        assert_eq!(complete["bootstrap_complete"], true);
        // More than eight sequential completed scans must not consume the
        // active-scan limit, while lost final responses still replay exactly
        // the same objects from the original fixed checkpoint.
        for _ in 0..12 {
            assert_eq!(feed(&c, &u, "home", "", 100, "")["bootstrap_complete"], true);
        }
        fs::write(home.join("a"), b"later bytes").unwrap();
        fs::remove_file(home.join("b")).unwrap();
        sync_catalog::reconcile(&c, &u, "home").unwrap();
        let conn = db::open(&c.db).unwrap();
        let (total, active): (i64, i64) = conn
            .query_row("SELECT count(*),COALESCE(SUM(completed_at IS NULL),0) FROM sync_bootstrap_leases", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((total, active), (13, 0));
        assert_eq!(prune_history(&conn, &catalog::namespace(&u, "home"), 1, auth::now()).unwrap(), 0);
        drop(conn);
        let replay = feed(&c, &u, "home", request, 1, "");
        assert_eq!(replay["items"], complete["items"]);
        assert_eq!(replay["checkpoint"], complete["checkpoint"]);
        assert_eq!(replay["bootstrap_complete"], true);
    }

    #[test]
    fn unfinished_bootstraps_keep_the_active_scan_limit() {
        let (_t, c, u, _) = setup();
        let home = auth::scope_root(&c, &u, "home").unwrap();
        for name in ["a", "b"] {
            fs::write(home.join(name), b"bytes").unwrap();
        }
        sync_catalog::reconcile(&c, &u, "home").unwrap();
        let mut cursors = Vec::new();
        for _ in 0..8 {
            let page = feed(&c, &u, "home", "", 1, "");
            assert_eq!(page["has_more"], true);
            cursors.push(page["cursor"].as_str().unwrap().to_owned());
        }
        assert_eq!(
            sync_catalog::changes_v2(&c, &u, "home", "", 1, "").unwrap_err().to_string(),
            "sync-bootstrap-capacity"
        );
        assert_eq!(feed(&c, &u, "home", &cursors[0], 1, "")["bootstrap_complete"], true);
        assert_eq!(feed(&c, &u, "home", "", 1, "")["has_more"], true);
        assert_eq!(
            sync_catalog::changes_v2(&c, &u, "home", "", 1, "").unwrap_err().to_string(),
            "sync-bootstrap-capacity"
        );
    }

    #[test]
    fn no_change_query_uses_constant_work_with_a_million_retained_events() {
        // This is a DB query contract, not a claim about a million real files or
        // filesystem watcher throughput. VM work is deterministic across CPUs.
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE sync_namespace_changes(seq INTEGER PRIMARY KEY,namespace TEXT NOT NULL,file_id TEXT NOT NULL,kind TEXT NOT NULL,path TEXT NOT NULL,old_path TEXT,revision INTEGER NOT NULL,size INTEGER NOT NULL,mtime_ns INTEGER NOT NULL,ctime_ns INTEGER NOT NULL);CREATE INDEX sync_namespace_changes_seq_idx ON sync_namespace_changes(namespace,seq);WITH RECURSIVE numbers(n) AS(SELECT 1 UNION ALL SELECT n+1 FROM numbers WHERE n<1000000) INSERT INTO sync_namespace_changes SELECT n,'shared',CAST(n AS TEXT),'create','file-'||n,NULL,1,1,1,1 FROM numbers;").unwrap();
        let mut statement = conn.prepare(PAGE_QUERY).unwrap();
        let items = statement
            .query_map(params!["shared", 1_000_000, 1_000_000, "", "", "", "", "", MAX_CHANGES + 1], change_json)
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(items.is_empty());
        assert_eq!(statement.get_status(rusqlite::StatementStatus::FullscanStep), 0);
        assert_eq!(statement.get_status(rusqlite::StatementStatus::Sort), 0);
        assert!(
            statement.get_status(rusqlite::StatementStatus::VmStep) < 100,
            "an unchanged feed must seek to its cursor without visiting history"
        );
    }
}
