use crate::{auth, config::Config, content_identity, db, files, paths, perf};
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
    if let Some((generation,last_scan,known_mtime)) = conn.query_row(
        "SELECT generation,last_scan,mtime_ns FROM catalog_directories WHERE namespace=? AND path=?",
        params![namespace,key],
        |r| Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?)),
    ).optional()? {
        if known_mtime == mtime_ns && last_scan >= now-directory_ttl() { return Ok(generation); }
    }
    let mut rows = Vec::new();
    for child in fs::read_dir(directory)? {
        let child = child?;
        let name = child.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') { continue; }
        let ty = child.file_type()?;
        if ty.is_symlink() { continue; }
        if ty.is_file() || ty.is_dir() { rows.push(entry(&child.path(), root, false)?); }
    }
    perf::catalog_directory_scan(rows.len());
    let tx = conn.transaction()?;
    let generation = tx.query_row(
        "SELECT generation FROM catalog_directories WHERE namespace=? AND path=?",
        params![namespace,key], |r| r.get::<_,i64>(0),
    ).optional()?.unwrap_or(0).saturating_add(1);
    tx.execute("UPDATE file_catalog SET deleted=1,updated=? WHERE namespace=? AND parent=? AND deleted=0", params![now,namespace,key])?;
    for row in &rows { upsert(&tx, namespace, row, now)?; }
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
    if !root.is_dir() { return Ok(0); }
    let now = auth::now();
    let mut rows = Vec::new();
    for item in walkdir::WalkDir::new(root).min_depth(1).follow_links(false).into_iter() {
        let item = item?;
        let rel = item.path().strip_prefix(root)?;
        if !visible_path(rel) { continue; }
        if item.file_type().is_symlink() || (!item.file_type().is_file() && !item.file_type().is_dir()) { continue; }
        rows.push(entry(item.path(), root, true)?);
    }
    perf::catalog_scope_scan(rows.len());
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    tx.execute("UPDATE file_catalog SET deleted=1,updated=? WHERE namespace=? AND deleted=0", params![now,namespace])?;
    for row in &rows { upsert(&tx, namespace, row, now)?; }
    let generation = tx.query_row("SELECT generation FROM catalog_state WHERE namespace=?", params![namespace], |r| r.get::<_,i64>(0)).optional()?.unwrap_or(0).saturating_add(1);
    tx.execute(
        "INSERT INTO catalog_state(namespace,generation,last_scan,dirty,updated) VALUES(?,?,?,0,?)
         ON CONFLICT(namespace) DO UPDATE SET generation=excluded.generation,last_scan=excluded.last_scan,dirty=0,updated=excluded.updated",
        params![namespace,generation,now,now],
    )?;
    tx.execute("INSERT INTO core_events(namespace,kind,path,detail,created) VALUES(?,'catalog.scope-reconciled','.',?,?)", params![namespace,json!({"entries":rows.len()}).to_string(),now])?;
    perf::core_event();
    tx.execute("DELETE FROM core_events WHERE created<? OR seq<(SELECT COALESCE(MAX(seq),0)-100000 FROM core_events)",params![now-30*86400])?;
    tx.commit()?;
    Ok(rows.len())
}

pub fn ensure_scope_fresh(config: &Config, namespace: &str, root: &Path) -> Result<()> {
    let conn = db::open_readonly(&config.db)?;
    let last = conn.query_row("SELECT last_scan FROM catalog_state WHERE namespace=? AND dirty=0", params![namespace], |r| r.get::<_,i64>(0)).optional()?.unwrap_or(0);
    drop(conn);
    if last < auth::now()-scope_ttl() { reconcile_namespace(config, namespace, root)?; }
    Ok(())
}

pub fn search_paths(config: &Config, namespace: &str, root: &Path, query: &str, limit: usize) -> Result<Vec<String>> {
    ensure_scope_fresh(config, namespace, root)?;
    let q = query.to_lowercase();
    let pattern = format!("%{}%", q.replace('%', "\\%").replace('_', "\\_"));
    let conn = db::open_readonly(&config.db)?;
    let mut statement = conn.prepare(
        "SELECT path FROM file_catalog
         WHERE namespace=? AND deleted=0 AND directory=0
           AND (?='' OR name_fold LIKE ? ESCAPE '\\' OR lower(path) LIKE ? ESCAPE '\\' OR search_text LIKE ? ESCAPE '\\')
         ORDER BY name_fold,path LIMIT ?"
    )?;
    Ok(statement.query_map(params![namespace,q,pattern,pattern,pattern,i64::try_from(limit)?], |r| r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)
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

pub fn mark_dirty(config: &Config, namespace: &str, path: &str, kind: &str, old_path: Option<&str>) -> Result<()> {
    let now = auth::now();
    let conn = db::open(&config.db)?;
    conn.execute("INSERT INTO catalog_state(namespace,generation,last_scan,dirty,updated) VALUES(?,0,0,1,?) ON CONFLICT(namespace) DO UPDATE SET dirty=1,updated=excluded.updated",params![namespace,now])?;
    conn.execute("INSERT INTO core_events(namespace,kind,path,old_path,detail,created) VALUES(?,?,?,?,?,?)",params![namespace,kind,path,old_path,"{}",now])?;
    perf::core_event();
    Ok(())
}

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
    }
}
