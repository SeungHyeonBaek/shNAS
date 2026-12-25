use crate::{
    auth::{self, SessionUser},
    config::Config,
    content_identity, db, files, paths, security,
};
use anyhow::{Context, Result, bail};
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    os::unix::fs::MetadataExt,
    path::Path,
};

const COMMENT_MAX_CHARS: usize = 4_000;
const COMMENT_PAGE_MAX: usize = 200;
static MENTION: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?:^|[^A-Za-z0-9._-])@([A-Za-z0-9._-]{1,64})").expect("mention regex"));

#[derive(Debug)]
struct CommentRow {
    seq: i64,
    id: String,
    namespace: String,
    path: String,
    target_device: i64,
    target_inode: i64,
    author_id: Option<String>,
    author_name: String,
    body: Option<String>,
    parent_id: Option<String>,
    created: i64,
    updated: i64,
    deleted: bool,
}

fn comment_body(raw: &str) -> Result<String> {
    let value = raw.trim();
    if value.is_empty()
        || value.chars().count() > COMMENT_MAX_CHARS
        || value.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        bail!("invalid-comment-body")
    }
    Ok(value.to_owned())
}

fn mention_names(body: &str) -> BTreeSet<String> {
    MENTION
        .captures_iter(body)
        .filter_map(|capture| capture.get(1))
        .filter(|value| {
            body.as_bytes()
                .get(value.end())
                .is_none_or(|byte| !byte.is_ascii_alphanumeric() && !matches!(*byte, b'.' | b'_' | b'-'))
        })
        .filter_map(|value| {
            let name = value.as_str().trim_end_matches('.');
            (!name.is_empty()).then(|| name.to_ascii_lowercase())
        })
        .collect()
}

fn target(config: &Config, user: &SessionUser, scope: &str, raw_path: &str) -> Result<(String, String, i64, i64)> {
    if user.guest {
        bail!("forbidden")
    }
    let root = auth::scope_root(config, user, scope)?;
    let path = paths::safe_path(&root, raw_path)?;
    let metadata = fs::symlink_metadata(&path).context("not-found")?;
    if metadata.file_type().is_symlink() || (!metadata.is_file() && !metadata.is_dir()) {
        bail!("not-found")
    }
    let relative = files::rel(&path, &root)?;
    if relative.is_empty() {
        bail!("invalid-comment-target")
    }
    let internal = Path::new(&relative)
        .components()
        .next()
        .and_then(|component| match component {
            std::path::Component::Normal(value) => value.to_str(),
            _ => None,
        })
        .is_some_and(|name| {
            matches!(name, ".trash" | ".versions" | ".uploads" | ".thumbs" | ".previews" | ".shnas-sync-state")
        });
    if internal {
        bail!("invalid-comment-target")
    }
    Ok((content_identity::namespace(&user.id, scope), relative, metadata.dev() as i64, metadata.ino() as i64))
}

fn scope_for_namespace(user: &SessionUser, namespace: &str) -> Result<String> {
    if namespace == "shared" {
        Ok("shared".into())
    } else if namespace.starts_with("team:") {
        Ok(namespace.to_owned())
    } else if let Some(owner) = namespace.strip_prefix("home:") {
        if owner == user.id {
            Ok("home".into())
        } else if user.role == "admin" {
            Ok(namespace.to_owned())
        } else {
            bail!("forbidden")
        }
    } else {
        bail!("forbidden")
    }
}

fn ensure_namespace_access(config: &Config, user: &SessionUser, namespace: &str) -> Result<String> {
    let scope = scope_for_namespace(user, namespace)?;
    auth::scope_root(config, user, &scope)?;
    Ok(scope)
}

fn visible_target(config: &Config, user: &SessionUser, namespace: &str, path: &str, device: i64, inode: i64) -> bool {
    let Ok(scope) = ensure_namespace_access(config, user, namespace) else { return false };
    target(config, user, &scope, path)
        .is_ok_and(|(_, _, actual_device, actual_inode)| actual_device == device && actual_inode == inode)
}

fn user_can_access_namespace(conn: &Connection, user_id: &str, namespace: &str) -> Result<bool> {
    if namespace == "shared" {
        return Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE id=? AND guest=0 AND state IN ('active','password_change_required'))",params![user_id],|r|r.get::<_,i64>(0))?!=0);
    }
    if let Some(owner) = namespace.strip_prefix("home:") {
        return Ok(owner == user_id);
    }
    let Some(folder) = namespace.strip_prefix("team:") else { return Ok(false) };
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM team_folders f WHERE f.id=? AND (f.created_by=? OR EXISTS(SELECT 1 FROM folder_grants g WHERE g.folder_id=f.id AND ((g.subject_kind='user' AND g.subject_id=?) OR (g.subject_kind='group' AND g.subject_id IN (SELECT group_id FROM group_members WHERE user_id=?))))))",
        params![folder,user_id,user_id,user_id],|r|r.get::<_,i64>(0))?!=0)
}

fn resolve_mentions(conn: &Connection, namespace: &str, author_id: &str, body: &str) -> Result<Vec<(String, String)>> {
    let names = mention_names(body);
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let mut statement=conn.prepare("SELECT id,username FROM users WHERE username=? COLLATE NOCASE AND guest=0 AND state IN ('active','password_change_required')")?;
    for name in names {
        let row =
            statement.query_row(params![name], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).optional()?;
        if let Some((id, username)) = row {
            if id != author_id && user_can_access_namespace(conn, &id, namespace)? {
                out.push((id, username));
            }
        }
    }
    Ok(out)
}

fn notify_mention(
    tx: &Transaction<'_>,
    comment_id: &str,
    user_id: &str,
    author: &str,
    namespace: &str,
    path: &str,
) -> Result<()> {
    let enabled = tx
        .query_row("SELECT enabled FROM notification_config WHERE user_id=?", params![user_id], |r| r.get::<_, bool>(0))
        .optional()?
        .unwrap_or(false);
    if enabled {
        let now = auth::now();
        // Their own folder has another name for themselves.
        let namespace = if namespace == format!("home:{user_id}") { "home" } else { namespace };
        let payload = json!({"version":1,"payload":{"text":format!("{author} mentioned you on {path}"),"comment_id":comment_id,"author":author,"scope":namespace,"path":path}});
        tx.execute("INSERT OR IGNORE INTO notification_events(id,owner_id,kind,payload,delivery_key,state,created,updated) VALUES(?,?,?,?,?,'queued',?,?)",params![security::random_token(18),user_id,"comment.mention",payload.to_string(),format!("comment:{comment_id}:mention:{user_id}"),now,now])?;
    }
    Ok(())
}

fn sync_mentions(
    tx: &Transaction<'_>,
    comment_id: &str,
    namespace: &str,
    author_id: &str,
    author_name: &str,
    path: &str,
    body: &str,
) -> Result<Vec<String>> {
    let previous = {
        let mut statement = tx.prepare("SELECT user_id FROM comment_mentions WHERE comment_id=?")?;
        statement
            .query_map(params![comment_id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<BTreeSet<_>>>()?
    };
    let resolved = resolve_mentions(tx, namespace, author_id, body)?;
    let current = resolved.iter().map(|(id, _)| id.clone()).collect::<BTreeSet<_>>();
    for removed in previous.difference(&current) {
        tx.execute("DELETE FROM comment_mentions WHERE comment_id=? AND user_id=?", params![comment_id, removed])?;
    }
    for (id, _) in &resolved {
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO comment_mentions(comment_id,user_id,created,read_at) VALUES(?,?,?,0)",
            params![comment_id, id, auth::now()],
        )?;
        if inserted == 1 {
            notify_mention(tx, comment_id, id, author_name, namespace, path)?;
        }
    }
    Ok(resolved.into_iter().map(|(_, username)| username).collect())
}

fn row_from_sql(row: &rusqlite::Row<'_>) -> rusqlite::Result<CommentRow> {
    Ok(CommentRow {
        seq: row.get(0)?,
        id: row.get(1)?,
        namespace: row.get(2)?,
        path: row.get(3)?,
        target_device: row.get(4)?,
        target_inode: row.get(5)?,
        author_id: row.get(6)?,
        author_name: row.get(7)?,
        body: row.get(8)?,
        parent_id: row.get(9)?,
        created: row.get(10)?,
        updated: row.get(11)?,
        deleted: row.get::<_, i64>(12)? != 0,
    })
}

fn mention_map(conn: &Connection, ids: &[String]) -> Result<HashMap<String, Vec<String>>> {
    let mut map = HashMap::new();
    let mut statement=conn.prepare("SELECT u.username FROM comment_mentions m JOIN users u ON u.id=m.user_id WHERE m.comment_id=? ORDER BY u.username COLLATE NOCASE")?;
    for id in ids {
        let names =
            statement.query_map(params![id], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        map.insert(id.clone(), names);
    }
    Ok(map)
}

fn dto(row: &CommentRow, mentions: &HashMap<String, Vec<String>>, viewer: &SessionUser) -> Value {
    json!({"seq":row.seq,"id":row.id,"scope_namespace":row.namespace,"path":row.path,"body":if row.deleted{Value::Null}else{row.body.clone().map(Value::String).unwrap_or(Value::Null)},"parent_id":row.parent_id,"author":{"id":row.author_id,"username":row.author_name},"mentions":mentions.get(&row.id).cloned().unwrap_or_default(),"created":row.created,"updated":row.updated,"deleted":row.deleted,"editable":!row.deleted&&(row.author_id.as_deref()==Some(&viewer.id)||viewer.role=="admin")})
}

pub fn list(config: &Config, user: &SessionUser, scope: &str, path: &str, cursor: i64, limit: usize) -> Result<Value> {
    let (namespace, path, device, inode) = target(config, user, scope, path)?;
    let limit = limit.clamp(1, COMMENT_PAGE_MAX);
    let conn = db::open_readonly(&config.db)?;
    let rows = {
        let mut statement=conn.prepare("SELECT seq,id,namespace,path,target_device,target_inode,author_id,author_name,body,parent_id,created,updated,deleted FROM file_comments WHERE namespace=? AND path=? AND target_device=? AND target_inode=? AND seq>? ORDER BY seq LIMIT ?")?;
        statement
            .query_map(params![namespace, path, device, inode, cursor.max(0), limit as i64], row_from_sql)?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mentions = mention_map(&conn, &rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>())?;
    let next = rows.last().map(|row| row.seq).unwrap_or(cursor.max(0));
    Ok(
        json!({"v":1,"scope":scope,"path":path,"comments":rows.iter().map(|row|dto(row,&mentions,user)).collect::<Vec<_>>(),"next_cursor":next,"has_more":rows.len()==limit}),
    )
}

pub fn create(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    path: &str,
    raw_body: &str,
    parent_id: Option<&str>,
) -> Result<Value> {
    let (namespace, path, device, inode) = target(config, user, scope, path)?;
    let body = comment_body(raw_body)?;
    let now = auth::now();
    let id = security::random_token(24);
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    if let Some(parent) = parent_id.filter(|value| !value.is_empty()) {
        let valid:i64=tx.query_row("SELECT EXISTS(SELECT 1 FROM file_comments WHERE id=? AND namespace=? AND path=? AND target_device=? AND target_inode=?)",params![parent,namespace,path,device,inode],|r|r.get(0))?;
        if valid == 0 {
            bail!("comment-parent-not-found")
        }
    }
    tx.execute("INSERT INTO file_comments(id,namespace,path,target_device,target_inode,author_id,author_name,body,parent_id,created,updated,deleted) VALUES(?,?,?,?,?,?,?,?,?,?,?,0)",params![id,namespace,path,device,inode,user.id,user.username,body,parent_id.filter(|v|!v.is_empty()),now,now])?;
    let mentions = sync_mentions(&tx, &id, &namespace, &user.id, &user.username, &path, &body)?;
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'comment.created',?,?,?)",
        params![user.id, path, json!({"comment_id":id,"namespace":namespace,"mentions":mentions}).to_string(), now],
    )?;
    tx.commit()?;
    Ok(
        json!({"v":1,"comment":{"id":id,"scope_namespace":namespace,"path":path,"body":body,"parent_id":parent_id.filter(|v|!v.is_empty()),"author":{"id":user.id,"username":user.username},"mentions":mentions,"created":now,"updated":now,"deleted":false,"editable":true}}),
    )
}

fn owned_comment(config: &Config, user: &SessionUser, id: &str) -> Result<CommentRow> {
    let conn = db::open_readonly(&config.db)?;
    let row=conn.query_row("SELECT seq,id,namespace,path,target_device,target_inode,author_id,author_name,body,parent_id,created,updated,deleted FROM file_comments WHERE id=?",params![id],row_from_sql).optional()?.context("comment-not-found")?;
    if !visible_target(config, user, &row.namespace, &row.path, row.target_device, row.target_inode) {
        bail!("comment-not-found")
    }
    if row.author_id.as_deref() != Some(&user.id) && user.role != "admin" {
        bail!("forbidden")
    }
    Ok(row)
}

pub fn update(config: &Config, user: &SessionUser, id: &str, raw_body: &str) -> Result<Value> {
    let row = owned_comment(config, user, id)?;
    if row.deleted {
        bail!("comment-deleted")
    };
    let body = comment_body(raw_body)?;
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    if tx.execute("UPDATE file_comments SET body=?,updated=? WHERE id=? AND deleted=0", params![body, now, id])? != 1 {
        bail!("comment-not-found")
    }
    let mentions = sync_mentions(
        &tx,
        id,
        &row.namespace,
        row.author_id.as_deref().unwrap_or(&user.id),
        &row.author_name,
        &row.path,
        &body,
    )?;
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'comment.updated',?,?,?)",
        params![user.id, row.path, json!({"comment_id":id,"namespace":row.namespace}).to_string(), now],
    )?;
    tx.commit()?;
    Ok(json!({"v":1,"comment":{"id":id,"body":body,"mentions":mentions,"updated":now}}))
}

pub fn delete(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    let row = owned_comment(config, user, id)?;
    if row.deleted {
        return Ok(json!({"v":1,"id":id,"deleted":true}));
    }
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    tx.execute("UPDATE file_comments SET body=NULL,deleted=1,updated=? WHERE id=? AND deleted=0", params![now, id])?;
    tx.execute("DELETE FROM comment_mentions WHERE comment_id=?", params![id])?;
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'comment.deleted',?,?,?)",
        params![user.id, row.path, json!({"comment_id":id,"namespace":row.namespace}).to_string(), now],
    )?;
    tx.commit()?;
    Ok(json!({"v":1,"id":id,"deleted":true,"updated":now}))
}

pub fn inbox(config: &Config, user: &SessionUser, cursor: i64, limit: usize, unread_only: bool) -> Result<Value> {
    if user.guest {
        bail!("forbidden")
    };
    let limit = limit.clamp(1, COMMENT_PAGE_MAX);
    let conn = db::open_readonly(&config.db)?;
    let sql = if unread_only {
        "SELECT m.seq,m.comment_id,m.created,m.read_at,c.namespace,c.path,c.target_device,c.target_inode,c.body,c.author_name,c.created FROM comment_mentions m JOIN file_comments c ON c.id=m.comment_id WHERE m.user_id=? AND m.seq>? AND m.read_at=0 AND c.deleted=0 ORDER BY m.seq LIMIT ?"
    } else {
        "SELECT m.seq,m.comment_id,m.created,m.read_at,c.namespace,c.path,c.target_device,c.target_inode,c.body,c.author_name,c.created FROM comment_mentions m JOIN file_comments c ON c.id=m.comment_id WHERE m.user_id=? AND m.seq>? AND c.deleted=0 ORDER BY m.seq LIMIT ?"
    };
    let fetch_limit = (limit * 4).min(COMMENT_PAGE_MAX * 4);
    let candidates = {
        let mut statement = conn.prepare(sql)?;
        statement
            .query_map(params![user.id, cursor.max(0), fetch_limit as i64], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, i64>(10)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let scanned_more = candidates.len() == fetch_limit;
    let mut items = Vec::new();
    let mut next = cursor.max(0);
    for row in candidates {
        next = next.max(row.0);
        if !visible_target(config, user, &row.4, &row.5, row.6, row.7) {
            continue;
        }
        items.push(json!({"seq":row.0,"comment_id":row.1,"mentioned":row.2,"read":row.3!=0,"scope_namespace":row.4,"path":row.5,"body":row.8,"author":{"username":row.9},"comment_created":row.10}));
        if items.len() == limit {
            break;
        }
    }
    let unread_targets = {
        let mut statement=conn.prepare("SELECT c.namespace,c.path,c.target_device,c.target_inode,count(*) FROM comment_mentions m JOIN file_comments c ON c.id=m.comment_id WHERE m.user_id=? AND m.read_at=0 AND c.deleted=0 GROUP BY c.namespace,c.path,c.target_device,c.target_inode")?;
        statement
            .query_map(params![user.id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut unread = 0i64;
    for (namespace, path, device, inode, count) in unread_targets {
        if visible_target(config, user, &namespace, &path, device, inode) {
            unread = unread.saturating_add(count)
        }
    }
    Ok(json!({"v":1,"mentions":items,"next_cursor":next,"has_more":items.len()==limit||scanned_more,"unread":unread}))
}

pub fn mark_read(config: &Config, user: &SessionUser, comment_id: Option<&str>) -> Result<Value> {
    if user.guest {
        bail!("forbidden")
    };
    let now = auth::now();
    let conn = db::open(&config.db)?;
    let changed = if let Some(id) = comment_id.filter(|value| !value.is_empty()) {
        conn.execute(
            "UPDATE comment_mentions SET read_at=? WHERE user_id=? AND comment_id=? AND read_at=0",
            params![now, user.id, id],
        )?
    } else {
        conn.execute("UPDATE comment_mentions SET read_at=? WHERE user_id=? AND read_at=0", params![now, user.id])?
    };
    Ok(json!({"v":1,"read":changed,"at":now}))
}

/// Files are given by device and inode.
///
/// Saving puts a new file under the name of the old one, and the comments are about the name. A file that
/// is deleted keeps them to itself, so that a new one with its name starts without.
pub fn replaced(config: &Config, namespace: &str, path: &str, old: (u64, u64), new: (u64, u64)) {
    let follow = || -> Result<()> {
        let (device, inode) = (old.0 as i64, old.1 as i64);
        let about = "namespace=? AND path=? AND target_device=? AND target_inode=?";
        let any = format!("SELECT EXISTS(SELECT 1 FROM file_comments WHERE {about})");
        let known = db::open_readonly(&config.db)?
            .query_row(&any, params![namespace, path, device, inode], |r| r.get::<_, bool>(0))?;
        if known {
            db::open(&config.db)?.execute(
                &format!("UPDATE file_comments SET target_device=?,target_inode=? WHERE {about}"),
                params![new.0 as i64, new.1 as i64, namespace, path, device, inode],
            )?;
        }
        Ok(())
    };
    if let Err(error) = follow() {
        eprintln!("the comments of a saved file were not kept: {error:#}")
    }
}

pub fn rename_tx(conn: &Connection, namespace: &str, old_path: &str, new_path: &str) -> Result<usize> {
    let descendants = conn.execute(
        "UPDATE file_comments SET path=?||substr(path,?) WHERE namespace=? AND instr(path,?)=1",
        params![new_path, (old_path.chars().count() + 1) as i64, namespace, format!("{old_path}/")],
    )?;
    let exact = conn.execute(
        "UPDATE file_comments SET path=? WHERE namespace=? AND path=?",
        params![new_path, namespace, old_path],
    )?;
    Ok(descendants + exact)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn user(id: &str, username: &str, role: &str) -> SessionUser {
        SessionUser {
            id: id.into(),
            username: username.into(),
            role: role.into(),
            state: "active".into(),
            quota_bytes: 0,
            must_change_password: false,
            session_epoch: 0,
            guest: false,
            created: 1,
            password_changed: 1,
            privacy_mode: false,
            csrf: "csrf".into(),
            sid: "sid".into(),
            restricted: false,
            device_id: "device".into(),
            display_name: String::new(),
            email: String::new(),
            timezone: String::new(),
            locale: String::new(),
        }
    }
    #[test]
    fn mention_parser_is_bounded_case_insensitive_and_deduplicated() {
        assert_eq!(
            mention_names("Hi @Alice, @alice and mail@example.com @bob."),
            BTreeSet::from(["alice".to_owned(), "bob".to_owned()])
        );
        assert!(
            mention_names("@this_name_is_far_too_long_because_it_has_more_than_sixty_four_ascii_characters_123456789")
                .is_empty()
        );
    }
    #[test]
    fn comment_body_rejects_empty_oversize_and_controls() {
        assert!(comment_body("  ").is_err());
        assert!(comment_body(&"x".repeat(COMMENT_MAX_CHARS + 1)).is_err());
        assert!(comment_body("ok\u{0}bad").is_err());
        assert_eq!(comment_body("  hello\nworld  ").unwrap(), "hello\nworld");
    }
    #[test]
    fn comment_thread_mentions_read_state_permissions_and_rename_are_consistent() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        let (admin_id, admin_name): (String, String) = conn
            .query_row("SELECT id,username FROM users WHERE role='admin' LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        conn.execute("UPDATE users SET state='active',must_change_password=0 WHERE id=?", params![admin_id]).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('alice-id','alice','user','x',0,'active',1)",[]).unwrap();
        drop(conn);
        fs::create_dir_all(config.root.join("homes/alice-id")).unwrap();
        fs::write(config.root.join("shared/report.txt"), b"report").unwrap();
        let admin = user(&admin_id, &admin_name, "admin");
        let alice = user("alice-id", "alice", "user");
        let created = create(&config, &admin, "shared", "report.txt", "Please review @Alice.", None).unwrap();
        let id = created["comment"]["id"].as_str().unwrap().to_owned();
        assert_eq!(created["comment"]["mentions"], json!(["alice"]));
        let listed = list(&config, &alice, "shared", "report.txt", 0, 100).unwrap();
        assert_eq!(listed["comments"].as_array().unwrap().len(), 1);
        assert_eq!(listed["comments"][0]["editable"], false);
        assert_eq!(inbox(&config, &alice, 0, 100, true).unwrap()["unread"], 1);
        assert_eq!(mark_read(&config, &alice, Some(&id)).unwrap()["read"], 1);
        assert_eq!(inbox(&config, &alice, 0, 100, true).unwrap()["unread"], 0);
        assert!(update(&config, &alice, &id, "unauthorized edit").unwrap_err().to_string().contains("forbidden"));
        fs::rename(config.root.join("shared/report.txt"), config.root.join("shared/final.txt")).unwrap();
        let conn = db::open(&config.db).unwrap();
        rename_tx(&conn, "shared", "report.txt", "final.txt").unwrap();
        drop(conn);
        assert_eq!(list(&config, &admin, "shared", "final.txt", 0, 100).unwrap()["comments"][0]["path"], "final.txt");
        let replacement_comment =
            create(&config, &admin, "shared", "final.txt", "Bound to this exact file", None).unwrap();
        let replacement_id = replacement_comment["comment"]["id"].as_str().unwrap().to_owned();
        fs::rename(config.root.join("shared/final.txt"), config.root.join("shared/detached.txt")).unwrap();
        fs::write(config.root.join("shared/final.txt"), b"replacement").unwrap();
        assert!(
            list(&config, &admin, "shared", "final.txt", 0, 100).unwrap()["comments"].as_array().unwrap().is_empty()
        );
        assert!(
            update(&config, &admin, &replacement_id, "must stay hidden")
                .unwrap_err()
                .to_string()
                .contains("comment-not-found")
        );
        fs::remove_file(config.root.join("shared/final.txt")).unwrap();
        fs::rename(config.root.join("shared/detached.txt"), config.root.join("shared/final.txt")).unwrap();
        delete(&config, &admin, &id).unwrap();
        let tombstone = list(&config, &alice, "shared", "final.txt", 0, 100).unwrap();
        assert_eq!(tombstone["comments"][0]["deleted"], true);
        assert!(tombstone["comments"][0]["body"].is_null());

        fs::create_dir_all(config.root.join("shared/.trash/item")).unwrap();
        fs::write(config.root.join("shared/.trash/item/internal.txt"), b"internal").unwrap();
        assert!(
            create(&config, &admin, "shared", ".trash/item/internal.txt", "hidden", None)
                .unwrap_err()
                .to_string()
                .contains("invalid-comment-target")
        );

        let folder = "12345678-1234-1234-1234-123456789126";
        let conn = db::open(&config.db).unwrap();
        conn.execute(
            "INSERT INTO team_folders(id,name,storage,created,created_by) VALUES(?,'Review Team','review-team',1,?)",
            params![folder, admin.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES(?,'user',?,'read',1)",
            params![folder, alice.id],
        )
        .unwrap();
        drop(conn);
        fs::create_dir_all(config.root.join("teams/review-team")).unwrap();
        fs::write(config.root.join("teams/review-team/plan.txt"), b"plan").unwrap();
        let scope = format!("team:{folder}");
        create(&config, &admin, &scope, "plan.txt", "Private review @alice", None).unwrap();
        assert_eq!(inbox(&config, &alice, 0, 100, true).unwrap()["unread"], 1);
        let conn = db::open(&config.db).unwrap();
        conn.execute(
            "DELETE FROM folder_grants WHERE folder_id=? AND subject_kind='user' AND subject_id=?",
            params![folder, alice.id],
        )
        .unwrap();
        drop(conn);
        let revoked = inbox(&config, &alice, 0, 100, true).unwrap();
        assert_eq!(revoked["unread"], 0);
        assert!(revoked["mentions"].as_array().unwrap().is_empty());
    }
}
