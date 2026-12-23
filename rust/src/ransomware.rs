//! Ransomware guard.
//!
//! Every maintenance tick looks at the last minute of file change events in
//! core_events, grouped by namespace and actor. A group that changes many files
//! and also shows ransomware traits (known encrypted extensions, ransom notes,
//! mass extension swaps, or freshly written high-entropy content) opens an
//! incident, alerts admins, takes a protective snapshot of the scope and, when
//! enabled, disables the actor and revokes their sessions.
use crate::{auth, config::Config, db};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::OpenOptions,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
};

const WINDOW: i64 = 60;
const COOLDOWN: i64 = 3600;
const SAMPLE_FILES: usize = 8;
const SAMPLE_BYTES: usize = 64 * 1024;
const EVENT_LIMIT: i64 = 50_000;
const RANSOM_EXT: &[&str] = &[
    "locked",
    "encrypted",
    "enc",
    "crypt",
    "crypted",
    "crypto",
    "cry",
    "wnry",
    "wncry",
    "wcry",
    "lockbit",
    "locky",
    "zepto",
    "cerber",
    "ryuk",
    "conti",
    "akira",
    "blackcat",
    "hive",
    "djvu",
    "phobos",
    "dharma",
    "stop",
    "basta",
    "royal",
    "clop",
    "kraken",
    "crab",
    "ecc",
    "ezz",
    "exx",
    "xyz",
    "zzz",
    "aaa",
    "abc",
    "micro",
    "vvv",
    "ttt",
    "lol",
];
const COMPRESSED_EXT: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "avif", "mp4", "mkv", "mov", "avi", "webm", "mp3", "m4a",
    "aac", "ogg", "opus", "flac", "zip", "7z", "rar", "gz", "tgz", "xz", "zst", "bz2", "br", "lz4", "apk", "jar",
    "docx", "xlsx", "pptx", "odt", "ods", "odp", "pdf", "epub", "woff", "woff2", "dmg", "iso", "deb", "rpm", "msi",
];

fn setting(conn: &Connection, name: &str, default: &str) -> Result<String> {
    Ok(conn
        .query_row("SELECT value FROM settings WHERE name=?", params![name], |r| r.get(0))
        .optional()?
        .unwrap_or_else(|| default.to_owned()))
}
fn min_changes(conn: &Connection) -> Result<i64> {
    Ok(setting(conn, "ransomware_min_changes", "60")?.parse::<i64>().unwrap_or(60).clamp(10, 10_000))
}

fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}
fn ransom_note(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let stem = name.split('.').next().unwrap_or("");
    let hint = stem.contains("decrypt")
        || stem.contains("ransom")
        || ((stem.contains("restore") || stem.contains("recover") || stem.contains("unlock"))
            && stem.contains("files"));
    hint && matches!(name.rsplit('.').next(), Some("txt" | "html" | "htm" | "hta" | "url" | "rtf"))
}

/// Shannon entropy in bits per byte.
pub fn entropy(data: &[u8]) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let mut counts = [0u64; 256];
    for b in data {
        counts[*b as usize] += 1
    }
    let n = data.len() as f64;
    counts
        .iter()
        .filter(|c| **c > 0)
        .map(|c| {
            let p = *c as f64 / n;
            -p * p.log2()
        })
        .sum()
}

#[derive(Default, Debug)]
struct Group {
    events: i64,
    renames: i64,
    ext_changed: i64,
    suspicious_ext: i64,
    notes: i64,
    samples: Vec<String>,
}

fn namespace_root(conn: &Connection, config: &Config, namespace: &str) -> Option<PathBuf> {
    let default = if namespace == "shared" {
        config.root.join("shared")
    } else if let Some(uid) = namespace.strip_prefix("home:") {
        config.root.join("homes").join(uid)
    } else if let Some(team) = namespace.strip_prefix("team:") {
        let storage: String = conn
            .query_row("SELECT storage FROM team_folders WHERE id=?", params![team], |r| r.get(0))
            .optional()
            .ok()??;
        config.root.join("teams").join(storage)
    } else {
        return None;
    };
    crate::namespace_move::resolve_root(conn, config, namespace, &default, false).ok()
}

/// Read the head of a scope file without following symlinks or leaving the scope.
fn sample(root: &Path, relative: &str) -> Option<f64> {
    let rel = Path::new(relative);
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) || crate::paths::reserved_scope_path(rel) {
        return None;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(root.join(rel))
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut buffer = vec![0u8; SAMPLE_BYTES];
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(_) => return None,
        }
    }
    if filled < 4096 {
        return None;
    }
    Some(entropy(&buffer[..filled]))
}

/// The verdict for one namespace/actor group. Returns (detected, high_entropy, sampled).
fn judge(group: &Group, threshold: i64, root: Option<&Path>) -> (bool, i64, i64) {
    if group.events < threshold {
        return (false, 0, 0);
    }
    let (mut high, mut sampled) = (0i64, 0i64);
    if let Some(root) = root {
        for path in &group.samples {
            if let Some(e) = sample(root, path) {
                sampled += 1;
                if e > 7.5 {
                    high += 1
                }
            }
        }
    }
    let encrypted_content = sampled >= 4 && high * 4 >= sampled * 3;
    let strong = group.suspicious_ext * 5 >= group.events
        || group.ext_changed * 2 >= group.events
        || (group.notes >= 1 && group.suspicious_ext + group.ext_changed >= 10);
    let detected = strong
        || (encrypted_content && (group.suspicious_ext + group.ext_changed + group.notes) >= 3)
        || (encrypted_content && group.events >= threshold * 3);
    (detected, high, sampled)
}

fn admin_id(conn: &Connection) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT id FROM users WHERE role='admin' AND state='active' ORDER BY created,id LIMIT 1", [], |r| {
            r.get(0)
        })
        .optional()?)
}

fn protect(config: &Config, conn: &Connection, namespace: &str, now: i64) -> (Option<String>, String) {
    let (owner, scope) = if let Some(uid) = namespace.strip_prefix("home:") {
        (Some(uid.to_owned()), "home".to_owned())
    } else {
        (admin_id(conn).ok().flatten(), if namespace == "shared" { "shared".to_owned() } else { namespace.to_owned() })
    };
    let Some(owner) = owner else { return (None, "no-snapshot-owner".into()) };
    let label = format!("ransomware-guard {now}");
    match crate::snapshots::load_user(config, &owner)
        .and_then(|user| crate::snapshots::create(config, &user, &scope, &label))
    {
        Ok(value) => (value.get("id").and_then(Value::as_str).map(str::to_owned), String::new()),
        Err(error) => (None, format!("snapshot-failed: {error}").chars().take(200).collect()),
    }
}

fn lock_actor(conn: &Connection, actor: &str) -> Result<bool> {
    let changed = conn.execute("UPDATE users SET state='disabled',session_epoch=session_epoch+1 WHERE id=? AND state='active' AND (role<>'admin' OR (SELECT count(*) FROM users WHERE role='admin' AND state='active')>1)", params![actor])?;
    if changed > 0 {
        conn.execute("UPDATE sessions SET revoked=1 WHERE user_id=?", params![actor])?;
    }
    Ok(changed > 0)
}

/// One guard pass. Returns the number of incidents opened.
pub fn scan(config: &Config, now: i64) -> Result<usize> {
    let conn = db::open(&config.db)?;
    if setting(&conn, "ransomware_guard", "1")? != "1" {
        return Ok(0);
    }
    let threshold = min_changes(&conn)?;
    let checkpoint: Option<i64> =
        conn.query_row("SELECT checkpoint_seq FROM ransomware_state WHERE id=1", [], |r| r.get(0)).optional()?;
    let checkpoint = match checkpoint {
        Some(v) => v,
        None => {
            // First run: start from the event that opens the current window.
            let start: i64 = conn.query_row("SELECT COALESCE(min(seq)-1,(SELECT COALESCE(max(seq),0) FROM core_events)) FROM core_events WHERE created>=?", params![now - WINDOW], |r| r.get(0))?;
            conn.execute("INSERT OR REPLACE INTO ransomware_state(id,checkpoint_seq) VALUES(1,?)", params![start])?;
            start
        }
    };
    let mut groups: HashMap<(String, String), Group> = HashMap::new();
    let mut window_start: Option<i64> = None;
    let mut last = checkpoint;
    {
        let mut stmt = conn.prepare("SELECT seq,namespace,kind,path,old_path,COALESCE(actor_id,''),created FROM core_events WHERE seq>? ORDER BY seq LIMIT ?")?;
        let mut rows = stmt.query(params![checkpoint, EVENT_LIMIT])?;
        while let Some(r) = rows.next()? {
            let seq: i64 = r.get(0)?;
            last = seq;
            let created: i64 = r.get(6)?;
            if created < now - WINDOW {
                continue;
            }
            if window_start.is_none() {
                window_start = Some(seq - 1)
            }
            let kind: String = r.get(2)?;
            if !kind.starts_with("file.") {
                continue;
            }
            let (namespace, path, old_path, actor): (String, String, Option<String>, String) =
                (r.get(1)?, r.get(3)?, r.get(4)?, r.get(5)?);
            let g = groups.entry((namespace, actor)).or_default();
            g.events += 1;
            let ext = extension(&path);
            if matches!(kind.as_str(), "file.rename" | "file.renamed" | "file.move" | "file.moved") {
                g.renames += 1;
                if let Some(old) = &old_path {
                    let before = extension(old);
                    if !before.is_empty() && before != ext {
                        g.ext_changed += 1
                    }
                }
            }
            if RANSOM_EXT.contains(&ext.as_str()) {
                g.suspicious_ext += 1
            }
            if ransom_note(&path) {
                g.notes += 1
            }
            if !kind.contains("delete")
                && !COMPRESSED_EXT.contains(&ext.as_str())
                && g.samples.len() < SAMPLE_FILES
                && !g.samples.contains(&path)
            {
                g.samples.push(path)
            }
        }
    }
    // Next pass re-reads the open window so a slow attack spanning ticks still adds up.
    conn.execute(
        "INSERT OR REPLACE INTO ransomware_state(id,checkpoint_seq) VALUES(1,?)",
        params![window_start.unwrap_or(last)],
    )?;
    let mut opened = 0;
    for ((namespace, actor), group) in groups {
        if group.events < threshold {
            continue;
        }
        let recent: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM ransomware_incidents WHERE namespace=? AND detected>=?)",
            params![namespace, now - COOLDOWN],
            |r| r.get(0),
        )?;
        if recent {
            continue;
        }
        let root = namespace_root(&conn, config, &namespace);
        let (detected, high, sampled) = judge(&group, threshold, root.as_deref());
        if !detected {
            continue;
        }
        // Upload and rename events do not always carry the actor. In a home
        // folder the owner's credentials are the ones being used, so attribute it there.
        let actor = if actor.is_empty() { namespace.strip_prefix("home:").unwrap_or("").to_owned() } else { actor };
        let (snapshot, snapshot_error) = protect(config, &conn, &namespace, now);
        let locked =
            !actor.is_empty() && setting(&conn, "ransomware_lock_actor", "0")? == "1" && lock_actor(&conn, &actor)?;
        let detail = json!({"sampled":sampled,"ext_changed":group.ext_changed,"notes":group.notes,"actor_locked":locked,"snapshot_error":snapshot_error});
        let id = uuid::Uuid::new_v4().to_string();
        conn.execute("INSERT INTO ransomware_incidents(id,namespace,actor_id,detected,events,renames,suspicious_ext,high_entropy,snapshot_id,state,detail) VALUES(?,?,?,?,?,?,?,?,?,'open',?)",
            params![id, namespace, actor, now, group.events, group.renames, group.suspicious_ext, high, snapshot, detail.to_string()])?;
        conn.execute(
            "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)",
            params![
                if actor.is_empty() { None } else { Some(actor.as_str()) },
                "security.ransomware.detected",
                namespace,
                json!({"incident":id,"events":group.events,"snapshot":snapshot,"actor_locked":locked}).to_string(),
                now
            ],
        )?;
        let text = format!(
            "shNAS: possible ransomware activity in {namespace} ({} file changes in {WINDOW}s). {}{}",
            group.events,
            if snapshot.is_some() { "A protective snapshot was taken. " } else { "Protective snapshot failed. " },
            if locked { "The account was disabled." } else { "" }
        );
        let mut stmt = conn.prepare("SELECT u.id FROM users u JOIN notification_config c ON c.user_id=u.id WHERE u.role='admin' AND u.state='active' AND c.enabled=1")?;
        let admins: Vec<String> = stmt.query_map([], |r| r.get(0))?.filter_map(std::result::Result::ok).collect();
        for owner in admins {
            let payload = json!({"version":1,"payload":{"text":text,"incident":id,"namespace":namespace}});
            conn.execute("INSERT OR IGNORE INTO notification_events(id,owner_id,kind,payload,delivery_key,state,created,updated) VALUES(?,?,'security.ransomware',?,?,'queued',?,?)",
                params![crate::security::random_token(18), owner, payload.to_string(), format!("ransomware:{id}:{owner}"), now, now])?;
        }
        opened += 1;
    }
    Ok(opened)
}

pub fn status(config: &Config) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let mut stmt = conn.prepare("SELECT i.id,i.namespace,i.actor_id,COALESCE(u.username,''),i.detected,i.events,i.renames,i.suspicious_ext,i.high_entropy,i.snapshot_id,i.state,i.detail FROM ransomware_incidents i LEFT JOIN users u ON u.id=i.actor_id ORDER BY i.detected DESC LIMIT 50")?;
    let incidents = stmt.query_map([], |r| Ok(json!({"id":r.get::<_,String>(0)?,"namespace":r.get::<_,String>(1)?,"actor_id":r.get::<_,String>(2)?,"actor":r.get::<_,String>(3)?,"detected":r.get::<_,i64>(4)?,"events":r.get::<_,i64>(5)?,"renames":r.get::<_,i64>(6)?,"suspicious_ext":r.get::<_,i64>(7)?,"high_entropy":r.get::<_,i64>(8)?,"snapshot_id":r.get::<_,Option<String>>(9)?,"state":r.get::<_,String>(10)?,"detail":serde_json::from_str::<Value>(&r.get::<_,String>(11)?).unwrap_or(Value::Null)})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(
        json!({"v":1,"enabled":setting(&conn,"ransomware_guard","1")?=="1","lock_actor":setting(&conn,"ransomware_lock_actor","0")?=="1","min_changes":min_changes(&conn)?,"window_seconds":WINDOW,"incidents":incidents}),
    )
}

pub fn dismiss(config: &Config, actor: &str, id: &str) -> Result<bool> {
    let conn = db::open(&config.db)?;
    let changed =
        conn.execute("UPDATE ransomware_incidents SET state='dismissed' WHERE id=? AND state='open'", params![id])?;
    if changed > 0 {
        conn.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'security.ransomware.dismissed','',?,?)", params![actor, json!({"incident":id}).to_string(), auth::now()])?;
    }
    Ok(changed > 0)
}

pub fn configure(config: &Config, actor: &str, body: &Value) -> Result<Value> {
    let conn = db::open(&config.db)?;
    let set = |name: &str, value: String| {
        conn.execute(
            "INSERT INTO settings(name,value) VALUES(?,?) ON CONFLICT(name) DO UPDATE SET value=excluded.value",
            params![name, value],
        )
    };
    if let Some(v) = body.get("enabled").and_then(Value::as_bool) {
        set("ransomware_guard", if v { "1" } else { "0" }.into())?;
    }
    if let Some(v) = body.get("lock_actor").and_then(Value::as_bool) {
        set("ransomware_lock_actor", if v { "1" } else { "0" }.into())?;
    }
    if let Some(v) = body.get("min_changes").and_then(Value::as_i64) {
        set("ransomware_min_changes", v.clamp(10, 10_000).to_string())?;
    }
    conn.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'security.ransomware.configured','',?,?)",
        params![actor, body.to_string().chars().take(256).collect::<String>(), auth::now()],
    )?;
    drop(conn);
    status(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn noise(len: usize, mut seed: u64) -> Vec<u8> {
        (0..len)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 24) as u8
            })
            .collect()
    }
    fn setup() -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = Config::test(&root);
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('rg-admin','rg-admin','admin','x',0,'active',1)", []).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('u1','u1','user','x',0,'active',2)", []).unwrap();
        fs::create_dir_all(root.join("homes/u1")).unwrap();
        (dir, config)
    }
    fn event(conn: &Connection, kind: &str, path: &str, old: Option<&str>, now: i64) {
        conn.execute("INSERT INTO core_events(namespace,kind,path,old_path,detail,created,actor_id) VALUES('home:u1',?,?,?,'{}',?,'')", params![kind, path, old, now]).unwrap();
    }
    #[test]
    fn entropy_separates_plain_and_encrypted_bytes() {
        assert!(entropy(&vec![b'a'; 8192]) < 0.01);
        assert!(entropy(b"hello world, this is an ordinary text file. ".repeat(200).as_slice()) < 4.5);
        assert!(entropy(&noise(65536, 7)) > 7.9);
        assert!(
            ransom_note("docs/HOW_TO_DECRYPT.txt")
                && ransom_note("README_FOR_DECRYPT.html")
                && ransom_note("RESTORE_FILES.txt")
        );
        assert!(!ransom_note("notes/readme.txt") && !ransom_note("how_to_install.txt") && !ransom_note("decrypt.rs"));
        assert_eq!(extension("a/b/report.docx.LOCKED"), "locked");
        assert_eq!(extension(".bashrc"), "");
    }
    #[test]
    fn mass_encryption_opens_one_incident_with_snapshot_and_lock() {
        let (_d, config) = setup();
        let now = auth::now();
        let home = config.root.join("homes/u1");
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO settings(name,value) VALUES('ransomware_lock_actor','1')", []).unwrap();
        scan(&config, now).unwrap();
        for i in 0..80 {
            fs::write(home.join(format!("doc{i}.txt.locked")), noise(16384, i + 1)).unwrap();
            event(&conn, "file.rename", &format!("doc{i}.txt.locked"), Some(&format!("doc{i}.txt")), now);
        }
        fs::write(home.join("HOW_TO_DECRYPT.txt"), b"pay").unwrap();
        event(&conn, "file.created", "HOW_TO_DECRYPT.txt", None, now);
        assert_eq!(scan(&config, now).unwrap(), 1);
        assert_eq!(scan(&config, now + 5).unwrap(), 0, "cooldown prevents duplicate incidents");
        let (snapshot, high, state): (Option<String>, i64, String) = conn
            .query_row(
                "SELECT snapshot_id,high_entropy,(SELECT state FROM users WHERE id=actor_id) FROM ransomware_incidents",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        let detail: String = conn.query_row("SELECT detail FROM ransomware_incidents", [], |r| r.get(0)).unwrap();
        assert!(snapshot.is_some(), "protective snapshot: {detail}");
        assert!(high >= 4);
        assert_eq!(state, "disabled");
        let audit: i64 = conn
            .query_row("SELECT count(*) FROM audit_log WHERE action='security.ransomware.detected'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(audit, 1);
        let v = status(&config).unwrap();
        assert_eq!(v["incidents"].as_array().unwrap().len(), 1);
        let id = v["incidents"][0]["id"].as_str().unwrap().to_owned();
        assert!(dismiss(&config, "rg-admin", &id).unwrap());
        assert!(!dismiss(&config, "rg-admin", &id).unwrap());
    }
    #[test]
    fn ordinary_bulk_work_is_not_flagged() {
        let (_d, config) = setup();
        let now = auth::now();
        let home = config.root.join("homes/u1");
        let conn = db::open(&config.db).unwrap();
        scan(&config, now).unwrap();
        for i in 0..150 {
            fs::write(home.join(format!("note{i}.md")), b"meeting notes and plans ".repeat(400)).unwrap();
            event(&conn, "file.uploaded", &format!("note{i}.md"), None, now);
        }
        for i in 0..150 {
            event(&conn, "file.uploaded", &format!("IMG_{i}.jpg"), None, now);
        }
        for i in 0..80 {
            event(&conn, "file.renamed", &format!("photos/{i}.jpg"), Some(&format!("{i}.jpg")), now);
        }
        assert_eq!(scan(&config, now).unwrap(), 0);
        let old = now - 600;
        for i in 0..100 {
            event(&conn, "file.renamed", &format!("x{i}.locked"), Some(&format!("x{i}.txt")), old);
        }
        assert_eq!(scan(&config, now).unwrap(), 0, "events outside the window are ignored");
        conn.execute("INSERT INTO settings(name,value) VALUES('ransomware_guard','0')", []).unwrap();
        for i in 0..100 {
            event(&conn, "file.renamed", &format!("y{i}.locked"), Some(&format!("y{i}.txt")), now);
        }
        assert_eq!(scan(&config, now).unwrap(), 0, "disabled guard does nothing");
    }
}
