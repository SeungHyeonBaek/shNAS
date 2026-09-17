use crate::{auth, config::Config, content_identity, db, files, fulltext, jobs, paths, perf};
use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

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
}

fn ns_time(sec: i64, nsec: i64) -> i64 {
    sec.saturating_mul(1_000_000_000).saturating_add(nsec)
}

fn visible_path(path: &Path) -> bool {
    !path.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
}

fn text_limit() -> u64 { std::env::var("NAS_CATALOG_TEXT_LIMIT").ok().and_then(|v|v.parse().ok()).unwrap_or(65_536).clamp(4096,262_144) }

fn text_searchable(path: &Path, size: u64) -> bool {
    if size > text_limit() { return false; }
    matches!(
        path.extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase().as_str(),
        "txt"|"md"|"log"|"csv"|"tsv"|"json"|"yml"|"yaml"|"xml"|"ini"|"conf"|"toml"|"sql"|"js"|"mjs"|"ts"|"py"|"java"|"c"|"cc"|"cpp"|"h"|"hpp"|"go"|"rs"|"rb"|"php"|"sh"|"css"|"html"|"htm"
    )
}

fn search_text(path: &Path, size: u64) -> String {
    if !text_searchable(path, size) { return String::new(); }
    let Ok(mut file) = File::open(path) else { return String::new(); };
    let limit=text_limit();
    let mut data = Vec::with_capacity(size.min(limit) as usize);
    if (&mut file).take(limit).read_to_end(&mut data).is_err() { return String::new(); }
    String::from_utf8_lossy(&data).to_lowercase()
}

fn entry(path: &Path, root: &Path, include_text: bool) -> Result<Entry> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || (!meta.is_file() && !meta.is_dir()) { bail!("catalog-unsupported-file"); }
    let relative = files::rel(path, root)?;
    let parent = path.parent().and_then(|p| files::rel(p, root).ok()).unwrap_or_else(|| ".".to_owned());
    let name = path.file_name().and_then(|v| v.to_str()).context("catalog-invalid-name")?.to_owned();
    let modified_ns = ns_time(meta.mtime(), meta.mtime_nsec());
    let ctime_ns = ns_time(meta.ctime(), meta.ctime_nsec());
    let mime = if meta.is_dir() { "inode/directory".to_owned() } else { files::mime_for(&name) };
    Ok(Entry {
        path: relative,
        parent,
        name_fold: name.to_lowercase(),
        name,
        directory: meta.is_dir(),
        size: if meta.is_file() { meta.len() } else { 0 },
        modified_ns,
        ctime_ns,
        device: meta.dev(),
        inode: meta.ino(),
        mime,
        search_text: if include_text && meta.is_file() { search_text(path, meta.len()) } else { String::new() },
    })
}

fn terms(row:&Entry)->Vec<String>{
    let mut terms=std::collections::BTreeSet::new();for source in [&row.name_fold,row.path.as_str(),row.search_text.as_str()]{for token in source.split(|c:char|!c.is_alphanumeric()).filter(|v|v.chars().count()>=2){terms.insert(token.to_lowercase());if terms.len()>=256{return terms.into_iter().collect()}}}terms.into_iter().collect()
}

fn upsert(tx: &rusqlite::Transaction<'_>, namespace: &str, row: &Entry, now: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO file_catalog(namespace,path,parent,name,name_fold,directory,size,modified_ns,ctime_ns,device,inode,mime,search_text,deleted,updated)
         VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,0,?)
         ON CONFLICT(namespace,path) DO UPDATE SET
           parent=excluded.parent,name=excluded.name,name_fold=excluded.name_fold,directory=excluded.directory,
           size=excluded.size,modified_ns=excluded.modified_ns,ctime_ns=excluded.ctime_ns,
           device=excluded.device,inode=excluded.inode,mime=excluded.mime,
           search_text=CASE WHEN excluded.search_text<>'' THEN excluded.search_text ELSE file_catalog.search_text END,
           deleted=0,updated=excluded.updated",
        params![
            namespace, row.path, row.parent, row.name, row.name_fold, row.directory as i64,
            i64::try_from(row.size)?, row.modified_ns, row.ctime_ns,
            i64::try_from(row.device)?, i64::try_from(row.inode)?, row.mime, row.search_text, now,
        ],
    )?;
    tx.execute("DELETE FROM catalog_terms WHERE namespace=? AND path=?",params![namespace,row.path])?;
    if !row.directory{for token in terms(row){tx.execute("INSERT OR IGNORE INTO catalog_terms(namespace,token,path) VALUES(?,?,?)",params![namespace,token,row.path])?;}}
    Ok(())
}

fn directory_ttl() -> i64 {
    std::env::var("NAS_CATALOG_DIRECTORY_TTL").ok().and_then(|v| v.parse().ok()).unwrap_or(3).clamp(1, 60)
}

fn scope_ttl() -> i64 {
    std::env::var("NAS_CATALOG_SCOPE_TTL").ok().and_then(|v| v.parse().ok()).unwrap_or(30).clamp(5, 3600)
}

pub fn refresh_directory(config: &Config, namespace: &str, root: &Path, directory: &Path) -> Result<i64> {
    let meta = fs::symlink_metadata(directory)?;
    if meta.file_type().is_symlink() || !meta.is_dir() { bail!("not-directory"); }
    let key = files::rel(directory, root)?;
    let mtime_ns = ns_time(meta.mtime(), meta.mtime_nsec());
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let recorded = conn.query_row(
        "SELECT generation,last_scan,mtime_ns FROM catalog_directories WHERE namespace=? AND path=?",
        params![namespace,key],
        |r| Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?)),
    ).optional()?;
    if let Some((generation,last_scan,known_mtime)) = recorded {
        if known_mtime == mtime_ns && last_scan >= now-directory_ttl() { return Ok(generation); }
    }
    let tx = conn.transaction()?;
    let previous_generation = recorded.map(|(generation,_,_)|generation).unwrap_or(0);
    // The generation stamps list cursors, so bumping it invalidates every page
    // a client is currently walking. A TTL lapse alone is not a change in
    // ordering, so only a directory whose contents actually moved earns a new
    // generation; an unchanged directory keeps its cursors valid.
    let unchanged_mtime = recorded.is_some_and(|(_,_,known_mtime)|known_mtime==mtime_ns);
    // Rewriting every child on every refresh is what made large directories
    // slow: a 10k-entry folder cost 10k row rewrites plus a delete-and-reinsert
    // of each row's search tokens every time the 3 s directory TTL lapsed, so a
    // repeated browse of one big folder was dominated by catalog writes rather
    // than by the read it was serving. Load the rows already recorded for this
    // parent, then write only the entries whose identity actually changed.
    // Unchanged entries keep their existing row and their token rows untouched.
    let mut known:std::collections::HashMap<String,(i64,i64,i64,i64,i64,bool)>=std::collections::HashMap::new();
    {
        // Restrict to live rows: a tombstoned row must be rewritten (which
        // clears `deleted`) rather than treated as already correct.
        let mut statement=tx.prepare("SELECT path,size,modified_ns,ctime_ns,device,inode,directory FROM file_catalog WHERE namespace=? AND parent=? AND deleted=0")?;
        let mut rows=statement.query(params![namespace,key])?;
        while let Some(row)=rows.next()?{
            known.insert(row.get::<_,String>(0)?,(row.get::<_,i64>(1)?,row.get::<_,i64>(2)?,row.get::<_,i64>(3)?,row.get::<_,i64>(4)?,row.get::<_,i64>(5)?,row.get::<_,i64>(6)?!=0));
        }
    }
    let mut present:std::collections::HashSet<String>=std::collections::HashSet::with_capacity(known.len());
    let mut entries=0usize;
    for child in fs::read_dir(directory)?{
        let child=child?;let name=child.file_name().to_string_lossy().into_owned();if name.starts_with('.'){continue}
        let ty=child.file_type()?;if ty.is_symlink(){continue}
        if !(ty.is_file()||ty.is_dir()){continue}
        let row=entry(&child.path(),root,false)?;
        entries=entries.saturating_add(1);
        let identity=(i64::try_from(row.size).unwrap_or(-1),row.modified_ns,row.ctime_ns,i64::try_from(row.device).unwrap_or(-1),i64::try_from(row.inode).unwrap_or(-1),row.directory);
        let unchanged=known.get(&row.path).is_some_and(|current|*current==identity);
        present.insert(row.path.clone());
        if unchanged{continue}
        upsert(&tx,namespace,&row,now)?;
    }
    // Only children that disappeared need tombstoning, so a steady-state
    // refresh of an unchanged directory writes nothing to file_catalog at all.
    // `upsert` already clears `deleted` for every child it wrote, so a row that
    // was tombstoned and is present again was necessarily rewritten above.
    let mut vanished=0usize;
    for gone in known.keys().filter(|path|!present.contains(path.as_str())){
        tx.execute("UPDATE file_catalog SET deleted=1,updated=? WHERE namespace=? AND path=? AND deleted=0",params![now,namespace,gone])?;
        vanished=vanished.saturating_add(1);
    }
    let appeared=present.iter().filter(|path|!known.contains_key(path.as_str())).count();
    let membership_changed=vanished>0||appeared>0;
    let generation=if unchanged_mtime&&!membership_changed{previous_generation.max(1)}else{previous_generation.saturating_add(1)};
    perf::catalog_directory_scan(entries);
    tx.execute(
        "INSERT INTO catalog_directories(namespace,path,generation,last_scan,mtime_ns,updated) VALUES(?,?,?,?,?,?)
         ON CONFLICT(namespace,path) DO UPDATE SET generation=excluded.generation,last_scan=excluded.last_scan,mtime_ns=excluded.mtime_ns,updated=excluded.updated",
        params![namespace,key,generation,now,mtime_ns,now],
    )?;
    tx.execute("INSERT INTO core_events(namespace,kind,path,detail,created) VALUES(?,'catalog.directory-refreshed',?,'{}',?)", params![namespace,key,now])?;
    perf::core_event();
    tx.commit()?;
    Ok(generation)
}

pub fn reconcile_namespace(config: &Config, namespace: &str, root: &Path) -> Result<usize> {
    if !root.is_dir(){return Ok(0)}let now=auth::now();let mut conn=db::open(&config.db)?;
    conn.execute_batch("DROP TABLE IF EXISTS temp.catalog_stage;DROP TABLE IF EXISTS temp.catalog_term_stage;CREATE TEMP TABLE catalog_stage(path TEXT PRIMARY KEY,parent TEXT NOT NULL,name TEXT NOT NULL,name_fold TEXT NOT NULL,directory INTEGER NOT NULL,size INTEGER NOT NULL,modified_ns INTEGER NOT NULL,ctime_ns INTEGER NOT NULL,device INTEGER NOT NULL,inode INTEGER NOT NULL,mime TEXT NOT NULL,search_text TEXT NOT NULL);CREATE TEMP TABLE catalog_term_stage(token TEXT NOT NULL,path TEXT NOT NULL,PRIMARY KEY(token,path));")?;
    let mut count=0usize;for item in walkdir::WalkDir::new(root).min_depth(1).follow_links(false).into_iter(){let item=item?;let rel=item.path().strip_prefix(root)?;if !visible_path(rel){continue}if item.file_type().is_symlink()||(!item.file_type().is_file()&&!item.file_type().is_dir()){continue}let row=entry(item.path(),root,true)?;conn.execute("INSERT OR REPLACE INTO temp.catalog_stage(path,parent,name,name_fold,directory,size,modified_ns,ctime_ns,device,inode,mime,search_text) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",params![row.path,row.parent,row.name,row.name_fold,row.directory as i64,i64::try_from(row.size)?,row.modified_ns,row.ctime_ns,i64::try_from(row.device)?,i64::try_from(row.inode)?,row.mime,row.search_text])?;if !row.directory{for token in terms(&row){conn.execute("INSERT OR IGNORE INTO temp.catalog_term_stage(token,path) VALUES(?,?)",params![token,row.path])?;}}count=count.saturating_add(1)}perf::catalog_scope_scan(count);
    let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;tx.execute("UPDATE file_catalog SET deleted=1,updated=? WHERE namespace=? AND deleted=0",params![now,namespace])?;
    tx.execute("INSERT INTO file_catalog(namespace,path,parent,name,name_fold,directory,size,modified_ns,ctime_ns,device,inode,mime,search_text,deleted,updated) SELECT ?,path,parent,name,name_fold,directory,size,modified_ns,ctime_ns,device,inode,mime,search_text,0,? FROM temp.catalog_stage WHERE 1 ON CONFLICT(namespace,path) DO UPDATE SET parent=excluded.parent,name=excluded.name,name_fold=excluded.name_fold,directory=excluded.directory,size=excluded.size,modified_ns=excluded.modified_ns,ctime_ns=excluded.ctime_ns,device=excluded.device,inode=excluded.inode,mime=excluded.mime,search_text=excluded.search_text,deleted=0,updated=excluded.updated",params![namespace,now])?;
    tx.execute("DELETE FROM catalog_terms WHERE namespace=?",params![namespace])?;tx.execute("INSERT INTO catalog_terms(namespace,token,path) SELECT ?,token,path FROM temp.catalog_term_stage",params![namespace])?;
    let generation=tx.query_row("SELECT generation FROM catalog_state WHERE namespace=?",params![namespace],|r|r.get::<_,i64>(0)).optional()?.unwrap_or(0).saturating_add(1);tx.execute("INSERT INTO catalog_state(namespace,generation,last_scan,dirty,updated) VALUES(?,?,?,0,?) ON CONFLICT(namespace) DO UPDATE SET generation=excluded.generation,last_scan=excluded.last_scan,dirty=0,updated=excluded.updated",params![namespace,generation,now,now])?;
    tx.execute("UPDATE catalog_directories SET generation=generation+1,last_scan=0,updated=? WHERE namespace=?",params![now,namespace])?;tx.execute("INSERT INTO core_events(namespace,kind,path,detail,created) VALUES(?,'catalog.scope-reconciled','.',?,?)",params![namespace,json!({"entries":count}).to_string(),now])?;perf::core_event();tx.execute("DELETE FROM core_events WHERE created<? OR seq<(SELECT COALESCE(MAX(seq),0)-100000 FROM core_events)",params![now-30*86400])?;tx.commit()?;conn.execute_batch("DROP TABLE IF EXISTS temp.catalog_stage;DROP TABLE IF EXISTS temp.catalog_term_stage;")?;fulltext::schedule_namespace(config,namespace)?;Ok(count)
}

pub fn ensure_scope_fresh(config: &Config, namespace: &str, _root: &Path) -> Result<()> {
    let conn = db::open_readonly(&config.db)?;
    let state = conn.query_row("SELECT last_scan,dirty FROM catalog_state WHERE namespace=?", params![namespace], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional()?;
    drop(conn);
    let stale=state.is_none_or(|(last,dirty)|dirty!=0||last<auth::now()-scope_ttl());
    if stale{perf::catalog_stale_served();let _=jobs::enqueue(config,"catalog.reconcile",Some(namespace),&json!({"namespace":namespace}),8)?;}
    Ok(())
}

pub fn search_paths(config: &Config, namespace: &str, root: &Path, query: &str, limit: usize) -> Result<Vec<String>> {
    ensure_scope_fresh(config, namespace, root)?;
    let q=query.to_lowercase();let query_terms=q.split(|c:char|!c.is_alphanumeric()).filter(|v|v.chars().count()>=2).collect::<Vec<_>>();let conn=db::open_readonly(&config.db)?;
    if !query_terms.is_empty(){let mut intersection:Option<std::collections::BTreeSet<String>>=None;for term in query_terms{let mut statement=conn.prepare("SELECT t.path FROM catalog_terms t JOIN file_catalog f ON f.namespace=t.namespace AND f.path=t.path WHERE t.namespace=? AND t.token=? AND f.deleted=0 AND f.directory=0 ORDER BY t.path LIMIT ?")?;let found=statement.query_map(params![namespace,term,i64::try_from(limit.max(1024))?],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<std::collections::BTreeSet<_>>>()?;intersection=Some(match intersection{None=>found,Some(current)=>current.intersection(&found).cloned().collect()});if intersection.as_ref().is_some_and(|v|v.is_empty()){break}}
        let indexed=intersection.unwrap_or_default().into_iter().take(limit).collect::<Vec<_>>();if !indexed.is_empty(){return Ok(indexed)}
    }
    let pattern=format!("%{}%",q.replace('%',"\\%").replace('_',"\\_"));let mut statement=conn.prepare("SELECT path FROM file_catalog WHERE namespace=? AND deleted=0 AND directory=0 AND (?='' OR name_fold LIKE ? ESCAPE '\\' OR lower(path) LIKE ? ESCAPE '\\' OR search_text LIKE ? ESCAPE '\\') ORDER BY name_fold,path LIMIT ?")?;
    Ok(statement.query_map(params![namespace,q,pattern,pattern,pattern,i64::try_from(limit)?],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn duplicate_candidates(config: &Config, namespace: &str, root: &Path, minimum: u64, maximum: usize) -> Result<(Vec<(u64,Vec<String>)>,usize)> {
    ensure_scope_fresh(config, namespace, root)?;
    let conn = db::open_readonly(&config.db)?;
    let scanned: i64 = conn.query_row("SELECT count(*) FROM file_catalog WHERE namespace=? AND deleted=0 AND directory=0 AND size>=?", params![namespace,i64::try_from(minimum)?], |r| r.get(0))?;
    let mut sizes = conn.prepare(
        "SELECT size FROM file_catalog WHERE namespace=? AND deleted=0 AND directory=0 AND size>=? GROUP BY size HAVING count(*)>1 ORDER BY size DESC LIMIT ?"
    )?;
    let values = sizes.query_map(params![namespace,i64::try_from(minimum)?,i64::try_from(maximum)?], |r| r.get::<_,i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for size in values {
        let mut paths = conn.prepare("SELECT path FROM file_catalog WHERE namespace=? AND deleted=0 AND directory=0 AND size=? ORDER BY path")?;
        let paths = paths.query_map(params![namespace,size], |r| r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        out.push((u64::try_from(size)?, paths));
    }
    Ok((out, usize::try_from(scanned.max(0)).unwrap_or(usize::MAX)))
}

pub fn list_page(config: &Config, namespace: &str, root: &Path, directory: &Path, cursor: &str, limit: usize, sort: &str, ascending: bool) -> Result<Value> {
    let generation = refresh_directory(config, namespace, root, directory)?;
    let offset = if cursor.is_empty() { 0usize } else {
        let mut parts = cursor.split('.');
        if parts.next()!=Some("c1") { bail!("invalid-list-cursor"); }
        let cursor_generation = parts.next().context("invalid-list-cursor")?.parse::<i64>().context("invalid-list-cursor")?;
        let offset = parts.next().context("invalid-list-cursor")?.parse::<usize>().context("invalid-list-cursor")?;
        if parts.next().is_some() || cursor_generation!=generation { bail!("invalid-list-cursor"); }
        offset
    };
    let key = files::rel(directory, root)?;
    let order = match sort {
        "modified" => "modified_ns",
        "size" => "size",
        "kind" => "mime",
        "name"|"" => "name_fold",
        _ => bail!("invalid-list-sort"),
    };
    let direction = if ascending { "ASC" } else { "DESC" };
    let sql = format!("SELECT path,name,directory,size,modified_ns,mime FROM file_catalog WHERE namespace=? AND parent=? AND deleted=0 ORDER BY directory DESC,{order} {direction},name_fold {direction},path {direction} LIMIT ? OFFSET ?");
    let conn = db::open_readonly(&config.db)?;
    let total: i64 = conn.query_row("SELECT count(*) FROM file_catalog WHERE namespace=? AND parent=? AND deleted=0",params![namespace,key],|r|r.get(0))?;
    let folders: i64 = conn.query_row("SELECT count(*) FROM file_catalog WHERE namespace=? AND parent=? AND deleted=0 AND directory=1",params![namespace,key],|r|r.get(0))?;
    let mut statement = conn.prepare(&sql)?;
    let rows = statement.query_map(params![namespace,key,i64::try_from(limit)?,i64::try_from(offset)?], |r| {
        let modified_ns:i64=r.get(4)?;
        Ok(json!({
            "path":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"directory":r.get::<_,i64>(2)?!=0,
            "size":r.get::<_,i64>(3)?,"modified":modified_ns/1_000_000_000,"revision":modified_ns.to_string(),
            "type":r.get::<_,String>(5)?,"entries":Value::Null
        }))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    let end = offset.saturating_add(rows.len());
    let next = if end < usize::try_from(total.max(0)).unwrap_or(usize::MAX) { format!("c1.{generation}.{end}") } else { String::new() };
    Ok(json!({"path":key,"items":rows,"next_cursor":next,"total":total.max(0),"folders":folders.max(0),"catalog_generation":generation}))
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
    mark_dirty_releasing(config,namespace,path,kind,old_path,None)
}

/// `mark_dirty` that also retires a quota reservation in the same commit.
///
/// An upload holds a reservation while it writes and drops it once the payload
/// is published. Deleting that row separately is another commit, so another
/// fsync, on the critical path of every upload. Callers that are about to
/// release a reservation anyway can hand it over here and pay one sync total.
pub fn mark_dirty_releasing(config: &Config, namespace: &str, path: &str, kind: &str, old_path: Option<&str>, reservation: Option<&str>) -> Result<()> {
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute("INSERT INTO catalog_state(namespace,generation,last_scan,dirty,updated) VALUES(?,0,0,1,?) ON CONFLICT(namespace) DO UPDATE SET dirty=1,updated=excluded.updated",params![namespace,now])?;
    tx.execute("INSERT INTO core_events(namespace,kind,path,old_path,detail,created) VALUES(?,?,?,?,?,?)",params![namespace,kind,path,old_path,"{}",now])?;
    if let Some(id)=reservation{tx.execute("DELETE FROM quota_reservations WHERE id=?",params![id])?;}
    let queued = jobs::enqueue_in(&tx,"catalog.reconcile",Some(namespace),&json!({"namespace":namespace}),8)?;
    // Every write path lands here, so this is the one place that can offer a new
    // or changed file to the scanner without each caller remembering to. It rides
    // the transaction that is already being committed, so a write pays no extra
    // fsync for it. Deletes and whole-namespace marks are not scan candidates,
    // and with no scanner installed nothing is written at all.
    if path != "." && !kind.contains("delete") && crate::antivirus::enabled(config) {
        crate::antivirus::enqueue_in(&tx, namespace, path, "upload", now)?;
    }
    tx.commit()?;
    perf::core_event();
    if queued { perf::job_enqueued(); }
    Ok(())
}

pub(crate) fn namespace_root(config:&Config,namespace:&str)->Result<PathBuf>{
    if namespace=="shared"{return Ok(config.root.join("shared"))}
    if let Some(owner)=namespace.strip_prefix("home:"){return Ok(config.root.join("homes").join(owner))}
    if let Some(team)=namespace.strip_prefix("team:"){let conn=db::open_readonly(&config.db)?;let storage=conn.query_row("SELECT storage FROM team_folders WHERE id=?",params![team],|r|r.get::<_,String>(0)).optional()?.context("catalog-namespace-missing")?;return Ok(config.root.join("teams").join(storage))}
    bail!("catalog-namespace-missing")
}
pub fn process_jobs(config:&Config,owner:&str,limit:usize)->Result<usize>{
    let _=jobs::recover(config)?;let mut processed=0usize;for _ in 0..limit{let Some(job)=jobs::claim(config,"catalog.reconcile",owner,120)? else{break};let namespace=job.payload.get("namespace").and_then(Value::as_str).unwrap_or("").to_owned();let result=namespace_root(config,&namespace).and_then(|root|reconcile_namespace(config,&namespace,&root));match result{Ok(_)=>{let _=jobs::succeed(config,&job,owner)?;}Err(error)=>{let _=jobs::fail(config,&job,owner,&error.to_string())?;}}processed+=1;}let _=jobs::prune(config)?;Ok(processed)
}
pub fn mark_all_dirty(config:&Config,kind:&str)->Result<usize>{let conn=db::open(&config.db)?;let mut statement=conn.prepare("SELECT namespace FROM catalog_state UNION SELECT 'shared' UNION SELECT 'home:'||id FROM users WHERE state IN ('active','password_change_required')")?;let namespaces=statement.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<std::collections::BTreeSet<_>>>()?;drop(statement);drop(conn);for namespace in &namespaces{let _=mark_dirty(config,namespace,".",kind,None);}Ok(namespaces.len())}

pub fn reconcile_all(config: &Config) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let users = { let mut statement=conn.prepare("SELECT id FROM users WHERE state IN ('active','password_change_required')")?; statement.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()? };
    drop(conn);
    let mut details = Vec::new();
    let shared = config.root.join("shared");
    details.push(json!({"namespace":"shared","entries":reconcile_namespace(config,"shared",&shared)?}));
    for user in users {
        let namespace = content_identity::namespace(&user,"home");
        let root = config.root.join("homes").join(&user);
        details.push(json!({"namespace":namespace,"entries":reconcile_namespace(config,&namespace,&root)?}));
    }
    Ok(json!({"v":1,"namespaces":details}))
}

pub fn namespace(user: &crate::auth::SessionUser, scope: &str) -> String {
    content_identity::namespace(&user.id, scope)
}

pub fn safe_catalog_path(root: &Path, raw: &str) -> Result<PathBuf> { paths::safe_path(root, raw) }

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn paged_listing_is_catalog_backed_and_generation_guarded(){
        let dir=tempfile::tempdir().unwrap();let config=Config::test(dir.path());db::initialize(&config).unwrap();let root=dir.path().join("home");std::fs::create_dir_all(&root).unwrap();for name in ["a.txt","b.txt","c.txt"]{std::fs::write(root.join(name),name.as_bytes()).unwrap();}
        let first=list_page(&config,"home:u1",&root,&root,"",2,"name",true).unwrap();assert_eq!(first["total"],3);assert_eq!(first["items"].as_array().unwrap().len(),2);let cursor=first["next_cursor"].as_str().unwrap().to_owned();assert!(!cursor.is_empty());
        let second=list_page(&config,"home:u1",&root,&root,&cursor,2,"name",true).unwrap();assert_eq!(second["items"].as_array().unwrap().len(),1);
        std::fs::write(root.join("d.txt"),b"d").unwrap();std::thread::sleep(std::time::Duration::from_secs(4));let error=list_page(&config,"home:u1",&root,&root,&cursor,2,"name",true).unwrap_err();assert!(error.to_string().contains("invalid-list-cursor"));
    }
    #[test]
    fn search_and_duplicate_candidates_use_persistent_catalog(){
        let dir=tempfile::tempdir().unwrap();let config=Config::test(dir.path());db::initialize(&config).unwrap();let root=dir.path().join("home");std::fs::create_dir_all(&root).unwrap();std::fs::write(root.join("note.txt"),b"needle in indexed content").unwrap();std::fs::write(root.join("one.bin"),b"same-size").unwrap();std::fs::write(root.join("two.bin"),b"different").unwrap();
        reconcile_namespace(&config,"home:u1",&root).unwrap();let found=search_paths(&config,"home:u1",&root,"needle",10).unwrap();assert_eq!(found,vec!["note.txt".to_owned()]);let(groups,scanned)=duplicate_candidates(&config,"home:u1",&root,1,100).unwrap();assert!(scanned>=3);assert!(groups.iter().any(|(size,paths)|*size==9&&paths.len()>=2));
        let conn=db::open(&config.db).unwrap();assert!(conn.query_row("SELECT count(*) FROM catalog_terms WHERE namespace='home:u1' AND token='needle'",[],|r|r.get::<_,i64>(0)).unwrap()>=1);
    }
    #[test]
    fn stale_request_serves_catalog_and_defers_tree_scan_to_durable_job(){
        let dir=tempfile::tempdir().unwrap();let config=Config::test(dir.path());db::initialize(&config).unwrap();let owner="u1";let conn=db::open(&config.db).unwrap();conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?, 'user','x',0,'active',1)",params![owner,"catalog-user"]).unwrap();drop(conn);
        let root=config.root.join("homes").join(owner);std::fs::create_dir_all(&root).unwrap();std::fs::write(root.join("stale.txt"),b"stale needle payload").unwrap();reconcile_namespace(&config,"home:u1",&root).unwrap();std::fs::remove_file(root.join("stale.txt")).unwrap();mark_dirty(&config,"home:u1","stale.txt","file.external-delete",None).unwrap();
        let stale=search_paths(&config,"home:u1",&root,"needle",10).unwrap();assert_eq!(stale,vec!["stale.txt".to_owned()],"request path must serve the durable catalog instead of walking the filesystem");let conn=db::open(&config.db).unwrap();assert_eq!(conn.query_row("SELECT count(*) FROM core_jobs WHERE kind='catalog.reconcile' AND state='queued'",[],|r|r.get::<_,i64>(0)).unwrap(),1);drop(conn);
        assert_eq!(process_jobs(&config,"catalog-test",8).unwrap(),1);assert!(search_paths(&config,"home:u1",&root,"needle",10).unwrap().is_empty());
    }
}
