use crate::{
    auth, catalog, config::Config, content_identity, db, dlna, files, fulltext, jobs, lifecycle, link_rules, mutations,
    nfs, paths, perf, retention, scheduler, security, sftp, smb, storage_health, storage_pools,
};
use anyhow::{Context, Result, bail};
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode},
    response::Response,
};
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    net::IpAddr,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::Mutex,
};

const WORKER_FEATURES: [&str; 5] = ["backup", "restore", "media", "dedupe", "smart_ingest"];
static STORAGE_METADATA_INTEGRITY_CACHE: Lazy<Mutex<Option<(i64, Value)>>> = Lazy::new(|| Mutex::new(None));
static RESOURCE_SNAPSHOT_CACHE: Lazy<Mutex<Option<(i64, Value)>>> = Lazy::new(|| Mutex::new(None));
const COMMON_PASSWORDS: [&str; 24] = [
    "admin",
    "password",
    "password1",
    "password1!",
    "password123",
    "password123!",
    "passw0rd",
    "passw0rd!",
    "12345678",
    "123456789",
    "1234567890",
    "qwerty123",
    "qwerty1234",
    "letmein",
    "letmein123",
    "welcome1",
    "welcome123",
    "changeme",
    "changeme1",
    "iloveyou",
    "administrator",
    "abc12345",
    "nas12345",
    "p@ssw0rd",
];
static GROUP_NAME: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9 _.-]{0,63}$").unwrap());
static USERNAME: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$").unwrap());
static EMAIL: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[^@\s]+@[A-Za-z0-9]([A-Za-z0-9.-]*[A-Za-z0-9])?\.[A-Za-z]{2,63}$").unwrap());
static TIMEZONE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9+_-]*(?:/[A-Za-z0-9+_.-]+){0,2}$").unwrap());
// Only settings made for this purpose; the environment also holds the keys of the server.
static DEST_ENV: Lazy<Regex> = Lazy::new(|| Regex::new(r"^NAS_NOTIFICATION_[A-Z0-9_]{1,100}$").unwrap());
// Reset requests and redemptions are both unauthenticated, so they get their own
// budget rather than sharing the signup one: exhausting signups must not close the
// recovery path, and hammering recovery must not close signups.
static RESET_ATTEMPTS: Lazy<Mutex<HashMap<IpAddr, Vec<i64>>>> = Lazy::new(|| Mutex::new(HashMap::new()));

fn err(code: &str, status: StatusCode) -> Response {
    auth::v2_error(code, status)
}
fn result_error(error: anyhow::Error) -> Response {
    let code = error.to_string();
    let status = match code.as_str() {
        "namespace-move-retention-active" | "namespace-location-changed" => StatusCode::CONFLICT,
        "namespace-move-write-barrier" => StatusCode::LOCKED,
        "namespace-move-activating"
        | "namespace-location-identity-changed"
        | "namespace-location-authentication-failed" => StatusCode::SERVICE_UNAVAILABLE,
        "forbidden" | "shared-owner-required" | "guest-scope-forbidden" | "guest-access-disabled" | "reserved-path" => {
            StatusCode::FORBIDDEN
        }
        "not-found"
        | "group-not-found"
        | "folder-not-found"
        | "user-not-found"
        | "signup-not-found"
        | "storage-pool-not-found" => StatusCode::NOT_FOUND,
        // The agent being down is a server-side condition, not operator error:
        // returning 400 would suggest the request was malformed.
        "storage-pool-agent-unavailable"
        | "storage-pool-agent-stale"
        | "storage-pool-encryption-unavailable"
        | "storage-pool-healing-unavailable" => StatusCode::SERVICE_UNAVAILABLE,
        "storage-pool-not-ready"
        | "storage-pool-device-claimed"
        | "storage-pool-attach-occupied"
        | "storage-pool-attach-in-use"
        | "storage-pool-not-active"
        | "storage-pool-attach-not-visible"
        | "storage-pool-not-attached"
        | "storage-pool-grow-degraded"
        | "storage-pool-member-size-unknown"
        | "storage-pool-spare-not-redundant" => StatusCode::CONFLICT,
        "group-exists" | "folder-exists" | "username-exists" | "signup-already-requested" | "folder-not-empty" => {
            StatusCode::CONFLICT
        }
        "last-active-admin" | "self-retire-unsupported" | "self-purge-unsupported" => StatusCode::CONFLICT,
        "invalid-credentials" | "two-factor-replayed" => StatusCode::UNAUTHORIZED,
        "step-up-required"
        | "step-up-session-invalid"
        | "step-up-existing-factor-required"
        | "step-up-forbidden"
        | "step-up-method-unavailable" => StatusCode::FORBIDDEN,
        "step-up-capacity" | "step-up-throttled" | "security-budget-capacity" => StatusCode::TOO_MANY_REQUESTS,
        "totp-enrollment-missing" | "totp-enrollment-expired" | "totp-enrollment-conflict" | "totp-not-enabled" => {
            StatusCode::CONFLICT
        }
        "two-factor-unavailable" => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::BAD_REQUEST,
    };
    let mut response = err(&code, status);
    if status == StatusCode::TOO_MANY_REQUESTS {
        response.headers_mut().insert("retry-after", HeaderValue::from_static("60"));
    }
    response
}
fn audit_tx(conn: &Connection, actor: Option<&str>, action: &str, path: &str, detail: Value) -> Result<()> {
    let text = serde_json::to_string(&detail).unwrap_or_else(|_| "{}".to_owned());
    conn.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)",
        params![actor, action, path, text.chars().take(512).collect::<String>(), auth::now()],
    )?;
    Ok(())
}
fn setting(config: &Config, name: &str, default: &str) -> Result<String> {
    let conn = db::open_readonly(&config.db)?;
    Ok(conn
        .query_row("SELECT value FROM settings WHERE name=?", params![name], |r| r.get(0))
        .optional()?
        .unwrap_or_else(|| default.to_owned()))
}
fn set_setting(conn: &Connection, name: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings(name,value) VALUES(?,?) ON CONFLICT(name) DO UPDATE SET value=excluded.value",
        params![name, value],
    )?;
    Ok(())
}
pub fn feature_enabled(config: &Config, name: &str) -> Result<bool> {
    let conn = db::open_readonly(&config.db)?;
    Ok(conn
        .query_row("SELECT enabled FROM feature_flags WHERE name=?", params![name], |r| r.get::<_, i64>(0))
        .optional()?
        .unwrap_or(0)
        != 0)
}
fn guest_enabled(config: &Config) -> Result<bool> {
    Ok(setting(config, "guest_access", "0")? == "1")
}

fn password_policy(config: &Config) -> Value {
    let min = std::env::var("NAS_PASSWORD_MIN_LENGTH").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(8).max(8);
    let classes =
        std::env::var("NAS_PASSWORD_CLASSES").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(2).clamp(1, 4);
    let idle = std::env::var("NAS_ACCOUNT_MAX_IDLE").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    json!({"v":1,"min_length":min,"classes":classes,"max_age_days":if config.password_max_age>0{config.password_max_age/86400}else{0},"max_idle_days":if idle>0{idle/86400}else{0}})
}
fn check_password(config: &Config, password: &str, username: &str) -> Result<()> {
    let policy = password_policy(config);
    let min = policy["min_length"].as_u64().unwrap_or(8) as usize;
    let max = std::env::var("NAS_PASSWORD_MAX_LENGTH").ok().and_then(|v| v.parse().ok()).unwrap_or(256usize);
    let classes_needed = policy["classes"].as_u64().unwrap_or(2) as usize;
    if password.chars().count() < min || password.len() > max {
        bail!("password-too-short")
    };
    let lower = password.to_lowercase();
    if COMMON_PASSWORDS.contains(&lower.as_str()) {
        bail!("password-too-common")
    };
    if !username.is_empty() && (lower == username.to_lowercase() || lower.contains(&username.to_lowercase())) {
        bail!("password-contains-username")
    };
    let classes = [
        password.chars().any(|c| c.is_lowercase()),
        password.chars().any(|c| c.is_uppercase()),
        password.chars().any(|c| c.is_ascii_digit()),
        password.chars().any(|c| !c.is_alphanumeric()),
    ]
    .into_iter()
    .filter(|v| *v)
    .count();
    if classes < classes_needed || password.chars().collect::<BTreeSet<_>>().len() < 4 {
        bail!("password-too-simple")
    };
    Ok(())
}
fn profile_field(value: &Value, key: &str, limit: usize) -> Result<String> {
    let text = value.get(key).and_then(Value::as_str).unwrap_or("").trim().to_owned();
    if text.chars().any(|c| (c as u32) < 0x20 || (c as u32) == 0x7f) {
        bail!("invalid-profile")
    };
    if text.len() > limit {
        bail!("profile-too-long")
    };
    Ok(text)
}
fn validate_profile(body: &Value) -> Result<Value> {
    let display = profile_field(body, "display_name", 64)?;
    let email = profile_field(body, "email", 254)?;
    if !email.is_empty() && !EMAIL.is_match(&email) {
        bail!("invalid-email")
    };
    let zone = profile_field(body, "timezone", 64)?;
    if !zone.is_empty() && !TIMEZONE.is_match(&zone) {
        bail!("invalid-timezone")
    };
    let locale = profile_field(body, "locale", 8)?;
    if !matches!(locale.as_str(), "" | "ko" | "en") {
        bail!("invalid-locale")
    };
    Ok(json!({"display_name":display,"email":email,"timezone":zone,"locale":locale}))
}
fn metadata(
    config: &Config,
    user: &auth::SessionUser,
    scope: &str,
    selected: &[String],
) -> Result<HashMap<String, (Vec<String>, bool, i64)>> {
    let mut out = HashMap::new();
    if selected.is_empty() {
        return Ok(out);
    }
    let conn = db::open_readonly(&config.db)?;
    for batch in selected.chunks(256) {
        let mut values: Vec<rusqlite::types::Value> = vec![user.id.clone().into(), scope.to_owned().into()];
        values.extend(batch.iter().cloned().map(Into::into));
        let placeholders = vec!["?"; batch.len()].join(",");
        let sql = format!(
            "SELECT path,tags,favorite,accessed FROM file_metadata WHERE owner_id=? AND scope=? AND path IN ({placeholders})"
        );
        let mut statement = conn.prepare_cached(&sql)?;
        for result in statement.query_map(rusqlite::params_from_iter(values), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, bool>(2)?, row.get::<_, i64>(3)?))
        })? {
            let (path, tags, favorite, accessed) = result?;
            out.insert(path, (serde_json::from_str(&tags).unwrap_or_default(), favorite, accessed));
        }
    }
    Ok(out)
}
fn search_files(
    config: &Config,
    user: &auth::SessionUser,
    scope: &str,
    root: &Path,
    query: &str,
    limit: usize,
    tag: &str,
    favorite: bool,
) -> Result<Vec<Value>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let namespace = catalog::namespace(user, scope);
    let filter = catalog::SearchFilter { user, scope, tag, favorite };
    catalog::search_authorized(config, &filter)?;
    catalog::ensure_scope_fresh(config, &namespace, root)?;
    let mut conn = db::open_readonly(&config.db)?;
    let tx = conn.transaction()?;
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();
    let mut stale = BTreeSet::new();
    // Ranking contract: current FTS BM25, then exact/partial metadata names. Both
    // streams are filtered before LIMIT. One read snapshot plus follow-up pages
    // prevents overlap or rejected stale files from hiding later valid results.
    for fulltext_phase in [true, false] {
        let mut offset = 0usize;
        loop {
            if found.len() >= limit {
                break;
            }
            let page_size = limit.max(32);
            let page = if fulltext_phase {
                fulltext::search_in(&tx, &namespace, query, Some(&filter), page_size, offset)?
                    .into_iter()
                    .map(|hit| {
                        (
                            catalog::SearchCandidate {
                                path: hit.path,
                                file_id: hit.file_id,
                                content_version: hit.content_version,
                            },
                            Some((hit.snippet, hit.score, hit.locations, hit.language, hit.method)),
                        )
                    })
                    .collect::<Vec<_>>()
            } else {
                catalog::search_candidates_in(&tx, &namespace, query, Some(&filter), page_size, offset)?
                    .into_iter()
                    .map(|hit| (hit, None))
                    .collect::<Vec<_>>()
            };
            let complete = page.len() < page_size;
            offset = offset.checked_add(page.len()).context("invalid-search-query")?;
            for (candidate, snippet) in page {
                let key = if candidate.file_id.is_empty() {
                    format!("path:{}", candidate.path)
                } else {
                    candidate.file_id.clone()
                };
                if seen.contains(&key) {
                    continue;
                }
                let mut value = match catalog::validate_search_candidate(config, &namespace, root, &candidate, &filter)
                {
                    Ok(Some(value)) => value,
                    Ok(None) => continue,
                    Err(error) if error.to_string() == "catalog-search-source-changed" => {
                        stale.insert(candidate.path);
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                seen.insert(key);
                if let Some((snippet, score, locations, language, method)) = snippet {
                    value["match_kind"] = json!("fulltext");
                    value["snippet"] = json!(snippet);
                    value["search_score"] = json!(score);
                    value["source_locations"] = json!(locations);
                    value["text_language"] = json!(language);
                    value["extraction_method"] = json!(method);
                } else {
                    value["match_kind"] = json!("metadata");
                }
                found.push(value);
                if found.len() >= limit {
                    break;
                }
            }
            if complete {
                break;
            }
        }
    }
    drop(tx);
    drop(conn);
    for path in stale {
        catalog::mark_dirty(config, &namespace, &path, "file.search-observed-change", None)?;
    }
    catalog::search_authorized(config, &filter)?;
    Ok(found)
}
fn recent_files(
    config: &Config,
    user: &auth::SessionUser,
    scope: &str,
    root: &Path,
    limit: usize,
    only_accessed: bool,
) -> Result<Vec<Value>> {
    let filter = catalog::SearchFilter { user, scope, tag: "", favorite: false };
    catalog::search_authorized(config, &filter)?;
    let namespace = catalog::namespace(user, scope);
    let mut conn = db::open_readonly(&config.db)?;
    let tx = conn.transaction()?;
    let mut out = Vec::new();
    let mut offset = 0usize;
    loop {
        if out.len() >= limit {
            break;
        }
        let mut sql="SELECT metadata.path,metadata.tags,metadata.favorite,metadata.accessed FROM file_metadata metadata CROSS JOIN (SELECT ? AS namespace) f WHERE metadata.owner_id=? AND metadata.scope=? AND metadata.accessed>=?".to_owned();
        let mut values: Vec<rusqlite::types::Value> = vec![
            namespace.clone().into(),
            user.id.clone().into(),
            scope.to_owned().into(),
            i64::from(only_accessed).into(),
        ];
        catalog::append_search_filter(&mut sql, &mut values, Some(&filter))?;
        sql.push_str(" ORDER BY metadata.accessed DESC,metadata.path LIMIT ? OFFSET ?");
        let page_size = limit.max(32);
        values.extend([i64::try_from(page_size)?.into(), i64::try_from(offset)?.into()]);
        let rows = tx
            .prepare_cached(&sql)?
            .query_map(rusqlite::params_from_iter(values), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, bool>(2)?, row.get::<_, i64>(3)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let complete = rows.len() < page_size;
        offset += rows.len();
        for (path, tags, favorite, accessed) in rows {
            let target = match paths::user_path(root, &path) {
                Ok(value) => value,
                Err(_) => continue,
            };
            let file = match content_identity::open_nofollow(&target) {
                Ok(value) => value,
                Err(_) => continue,
            };
            let meta = file.metadata()?;
            let modified = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .unwrap_or_default();
            let tags: Vec<String> = serde_json::from_str(&tags).unwrap_or_default();
            out.push(json!({"name":target.file_name().and_then(|name|name.to_str()).unwrap_or(""),"path":path,"directory":false,"size":meta.len(),"modified":modified.as_secs(),"revision":modified.as_nanos().to_string(),"type":files::mime_for(target.file_name().and_then(|name|name.to_str()).unwrap_or("")),"scope":scope,"tags":tags,"favorite":favorite,"accessed":accessed}));
            if out.len() >= limit {
                break;
            }
        }
        if complete {
            break;
        }
    }
    drop(tx);
    catalog::search_authorized(config, &filter)?;
    Ok(out)
}
fn visible_tags(config: &Config, user: &auth::SessionUser, scope: &str) -> Result<Vec<String>> {
    let filter = catalog::SearchFilter { user, scope, tag: "", favorite: false };
    catalog::search_authorized(config, &filter)?;
    let mut sql="SELECT DISTINCT tag.value FROM file_metadata metadata CROSS JOIN (SELECT ? AS namespace) f JOIN json_each(CASE WHEN json_valid(metadata.tags) AND json_type(metadata.tags)='array' THEN metadata.tags ELSE '[]' END) tag WHERE metadata.owner_id=? AND metadata.scope=? AND tag.type='text'".to_owned();
    let mut values = vec![catalog::namespace(user, scope).into(), user.id.clone().into(), scope.to_owned().into()];
    catalog::append_search_filter(&mut sql, &mut values, Some(&filter))?;
    sql.push_str(" ORDER BY tag.value");
    let tags = db::open_readonly(&config.db)?
        .prepare_cached(&sql)?
        .query_map(rusqlite::params_from_iter(values), |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    catalog::search_authorized(config, &filter)?;
    Ok(tags)
}
fn duplicate_groups(
    config: &Config,
    user: &auth::SessionUser,
    scope: &str,
    root: &Path,
) -> Result<(Vec<Value>, usize)> {
    let min = std::env::var("NAS_DUPLICATE_MIN_BYTES").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(4096).max(1);
    let max =
        std::env::var("NAS_DUPLICATE_MAX_FILES").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(50000).max(100);
    let namespace = catalog::namespace(user, scope);
    let (candidates, scanned) = catalog::duplicate_candidates(config, &namespace, root, min, max)?;
    let mut groups = Vec::new();
    for (size, paths_v) in candidates {
        let mut hashes: HashMap<String, Vec<String>> = HashMap::new();
        for raw in paths_v {
            let path = match paths::user_path(root, &raw) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let identity = match content_identity::get_or_hash(config, &namespace, &raw, &path) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if identity.size != size {
                continue;
            }
            hashes.entry(identity.sha256).or_default().push(raw);
        }
        for (digest, mut paths_v) in hashes {
            if paths_v.len() < 2 {
                continue;
            };
            paths_v.sort();
            let count = paths_v.len();
            groups.push(json!({"digest":digest,"size":size,"count":count,"reclaimable":size*((count-1) as u64),"paths":paths_v}));
            if groups.len() >= 200 {
                return Ok((groups, scanned));
            }
        }
    }
    Ok((groups, scanned))
}

fn folder_access(config: &Config, user: &auth::SessionUser, folder: &str) -> Result<Option<String>> {
    let conn = db::open_readonly(&config.db)?;
    auth::team_access(&conn, folder, &user.id)
}
fn require_folder_manage(config: &Config, user: &auth::SessionUser, folder: &str) -> Result<()> {
    if user.role == "admin" || folder_access(config, user, folder)?.as_deref() == Some("manage") {
        Ok(())
    } else {
        bail!("forbidden")
    }
}
fn team_usage(config: &Config, folder: &str) -> Value {
    files::display_namespace_usage(config, &format!("team:{folder}"))
}

fn visible_groups(config: &Config, user: &auth::SessionUser, admin: bool) -> Result<Vec<Value>> {
    let conn = db::open_readonly(&config.db)?;
    let sql = if admin {
        "SELECT id,name,owner_id,quota_bytes FROM groups ORDER BY name"
    } else {
        "SELECT DISTINCT g.id,g.name,g.owner_id,g.quota_bytes FROM groups g LEFT JOIN group_members m ON m.group_id=g.id WHERE g.owner_id=? OR m.user_id=? ORDER BY g.name"
    };
    let mut stmt = conn.prepare(sql)?;
    let mut rows = if admin { stmt.query([])? } else { stmt.query(params![user.id, user.id])? };
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let name: String = row.get(1)?;
        let owner: Option<String> = row.get(2)?;
        let members = {
            let mut s = conn.prepare("SELECT user_id FROM group_members WHERE group_id=?")?;
            s.query_map(params![id], |r| r.get::<_, String>(0))?.filter_map(Result::ok).collect::<Vec<_>>()
        };
        let quota: i64 = row.get(3)?;
        let mut v = json!({"id":id,"name":name,"members":members});
        if admin {
            v["quota_bytes"] = json!(quota);
            v["usage_bytes"] = json!(mutations::group_usage(config, v["id"].as_str().unwrap_or("")).ok());
        }
        if !admin {
            v["owner_id"] = json!(owner);
            v["manageable"] = json!(user.role == "admin" || owner.as_deref() == Some(&user.id));
        }
        out.push(v)
    }
    Ok(out)
}
fn accessible_folders(config: &Config, user: &auth::SessionUser, admin: bool) -> Result<Vec<Value>> {
    let conn = db::open_readonly(&config.db)?;
    let mut stmt = conn.prepare("SELECT id,name,quota_bytes FROM team_folders ORDER BY name")?;
    let mut out = Vec::new();
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))? {
        let (id, name, quota) = row?;
        if admin {
            let usage = team_usage(config, &id);
            let grants = {
                let mut s =
                    conn.prepare("SELECT subject_kind,subject_id,access FROM folder_grants WHERE folder_id=?")?;
                s.query_map(params![id],|r|Ok(json!({"subject_kind":r.get::<_,String>(0)?,"subject_id":r.get::<_,String>(1)?,"access":r.get::<_,String>(2)?})))?.filter_map(Result::ok).collect::<Vec<_>>()
            };
            out.push(json!({"id":id,"name":name,"quota_bytes":quota,"usage_bytes":usage["bytes"],"usage_observation":usage["observation"],"grants":grants}));
            continue;
        };
        let Some(access) = folder_access(config, user, &id)? else { continue };
        let usage = team_usage(config, &id);
        let mut v = json!({"id":id,"name":name,"access":access,"manageable":access=="manage","quota_bytes":quota,"usage_bytes":usage["bytes"],"usage_observation":usage["observation"]});
        if access == "manage" {
            let grants = {
                let mut s =
                    conn.prepare("SELECT subject_kind,subject_id,access FROM folder_grants WHERE folder_id=?")?;
                s.query_map(params![id],|r|Ok(json!({"subject_kind":r.get::<_,String>(0)?,"subject_id":r.get::<_,String>(1)?,"access":r.get::<_,String>(2)?})))?.filter_map(Result::ok).collect::<Vec<_>>()
            };
            v["grants"] = json!(grants)
        }
        out.push(v)
    }
    Ok(out)
}

fn security_status(config: &Config, user: &auth::SessionUser) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let row=conn.query_row("SELECT totp_secret,CASE WHEN pending_session_id=? AND pending_session_epoch=? AND pending_factor_version=(SELECT factor_version FROM users WHERE id=security_credentials.user_id) THEN pending_totp_secret ELSE NULL END,pending_created FROM security_credentials WHERE user_id=?",params![user.sid,user.session_epoch,user.id],|r|Ok((r.get::<_,Option<Vec<u8>>>(0)?,r.get::<_,Option<Vec<u8>>>(1)?,r.get::<_,i64>(2)?))).optional()?;
    let (unused, total) = conn.query_row(
        "SELECT COALESCE(SUM(CASE WHEN used=0 THEN 1 ELSE 0 END),0),COUNT(*) FROM recovery_codes WHERE user_id=?",
        params![user.id],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
    )?;
    let now = auth::now();
    let pending = row.as_ref().is_some_and(|(_, p, c)| p.is_some() && *c > 0 && *c <= now && now - *c < 600);
    Ok(
        json!({"totp_enabled":row.as_ref().is_some_and(|(t,_,_)|t.is_some()),"totp_pending":pending,"totp_available":auth::totp_available(config),"recovery_unused":unused,"recovery_total":total}),
    )
}
fn notification_dto(
    enabled: bool,
    destination: &str,
    channel: &str,
    email_to: &str,
    smtp_host: &str,
    smtp_port: i64,
    smtp_security: &str,
    smtp_from: &str,
    smtp_username_env: &str,
    smtp_password_env: &str,
) -> Value {
    json!({"v":1,"enabled":enabled,"provider":match channel{"email"=>json!({"kind":"email","email_to":email_to,"smtp_host":smtp_host,"smtp_port":smtp_port,"smtp_security":smtp_security,"smtp_from":smtp_from,"smtp_username_env":smtp_username_env,"smtp_password_env":smtp_password_env}),"web_push"=>json!({"kind":"web_push"}),_=>json!({"kind":"webhook","destination_env":destination})}})
}
fn versioned(mut value: Value) -> Value {
    if let Some(map) = value.as_object_mut() {
        map.insert("v".into(), json!(1));
    }
    value
}

fn resource_snapshot(config: &Config) -> Result<Value> {
    let now = auth::now();
    let ttl = std::env::var("NAS_CONTROL_CACHE_TTL").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(2).clamp(1, 30);
    {
        let guard = RESOURCE_SNAPSHOT_CACHE.lock().unwrap();
        if let Some((stamp, value)) = guard.as_ref() {
            if now - *stamp < ttl {
                return Ok(value.clone());
            }
        }
    }
    let value = resource_snapshot_uncached(config)?;
    *RESOURCE_SNAPSHOT_CACHE.lock().unwrap() = Some((now, value.clone()));
    Ok(value)
}

pub fn sessionless_user(config: &Config, id: &str) -> Result<auth::SessionUser> {
    let conn = db::open_readonly(&config.db)?;
    conn.query_row("SELECT id,username,role,state,quota_bytes,must_change_password,session_epoch,guest,created,password_changed,privacy_mode,display_name,email,timezone,locale FROM users WHERE id=?",params![id],|r|Ok(auth::SessionUser{id:r.get(0)?,username:r.get(1)?,role:r.get(2)?,state:r.get(3)?,quota_bytes:r.get(4)?,must_change_password:r.get::<_,i64>(5)?!=0,session_epoch:r.get(6)?,guest:r.get::<_,i64>(7)?!=0,created:r.get(8)?,password_changed:r.get(9)?,privacy_mode:r.get::<_,i64>(10)?!=0,display_name:r.get(11)?,email:r.get(12)?,timezone:r.get(13)?,locale:r.get(14)?,csrf:String::new(),sid:String::new(),restricted:false,device_id:String::new()})).map_err(Into::into)
}
// Page-level corruption and referential damage are different failures and only the
// first was reported. A row that points at a deleted owner is invisible to
// quick_check, yet it keeps quota, trash and journal state alive for an account that
// no longer exists -- and it silently fails the integrity assertion every release
// gate makes. Both are now surfaced, with the orphan rows grouped by table so an
// operator can see the shape of the damage instead of a bare count.
const REFERENTIAL_ORPHAN_LIMIT: usize = 2000;
fn referential_orphans(conn: &rusqlite::Connection) -> Result<(i64, Vec<Value>)> {
    let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(2)?)))?
        .filter_map(Result::ok)
        .take(REFERENTIAL_ORPHAN_LIMIT)
        .collect::<Vec<_>>();
    let total = rows.len() as i64;
    let mut grouped: std::collections::BTreeMap<(String, String), i64> = std::collections::BTreeMap::new();
    for (table, parent) in rows {
        *grouped.entry((table, parent.unwrap_or_default())).or_default() += 1;
    }
    let detail = grouped
        .into_iter()
        .map(|((table, parent), count)| json!({"table":table,"references":parent,"rows":count}))
        .collect::<Vec<_>>();
    Ok((total, detail))
}
// Detecting orphans without being able to clear them leaves an operator stuck: the
// rows cannot be removed through any product surface, because every owner-scoped
// endpoint resolves the owner first and a deleted owner resolves to nothing. This
// deletes only rows whose parent key genuinely no longer exists, one table at a
// time, inside a single transaction so a partial repair cannot be observed.
//
// Storage payloads referenced by orphaned trash rows are removed first: dropping the
// row alone would leak the bytes with no remaining pointer to them.
// Exposed so the same repair is reachable without an admin session. A purged owner is
// exactly the situation where the web surface may be unusable -- and an appliance has to
// be repairable from the console, the way a commercial NAS offers an offline filesystem
// check. `dry_run` reports what would change and commits nothing, so an operator can look
// before touching a live database.
pub fn repair_referential_orphans_report(config: &Config, dry_run: bool) -> Result<Value> {
    repair_referential_orphans_inner(config, dry_run)
}
fn repair_referential_orphans(config: &Config) -> Result<Value> {
    repair_referential_orphans_inner(config, false)
}
fn repair_referential_orphans_inner(config: &Config, dry_run: bool) -> Result<Value> {
    let mut conn = db::open(&config.db)?;
    let (before, tables) = referential_orphans(&conn)?;
    if before == 0 {
        return Ok(
            json!({"v":1,"dry_run":dry_run,"orphans_before":0,"orphans_after":0,"removed":0,"tables":[],"storage_removed":0}),
        );
    }
    // Trash payloads live under the owner's home, which is already gone for a purged
    // account, so the sweep tolerates a missing file instead of failing the repair.
    let leaked = {
        let mut q = conn.prepare("SELECT owner_id,storage FROM trash WHERE owner_id NOT IN (SELECT id FROM users)")?;
        q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .filter_map(Result::ok)
            .collect::<Vec<_>>()
    };
    let mut storage_removed = 0usize;
    // A dry run must not delete bytes either, so it only counts the payloads that exist.
    for (owner, storage) in &leaked {
        if crate::namespace_move::require_deletion_allowed(&conn, &format!("home:{owner}")).is_err() {
            continue;
        }
        let home = config.root.join("homes").join(owner);
        if let Ok(payload) = paths::safe_path(&home, storage) {
            if dry_run {
                if payload.is_file() {
                    storage_removed += 1
                }
            } else if fs::remove_file(payload).is_ok() {
                storage_removed += 1
            }
        }
    }
    let tx = conn.transaction()?;
    let statements = [
        "DELETE FROM trash WHERE owner_id NOT IN (SELECT id FROM users)",
        "DELETE FROM trash_journal WHERE actor_id NOT IN (SELECT id FROM users)",
        "DELETE FROM mutation_journal WHERE actor_id NOT IN (SELECT id FROM users)",
        "DELETE FROM user_usage WHERE user_id NOT IN (SELECT id FROM users)",
        // app_installs.installed_by is declared ON DELETE SET NULL, so the row is
        // kept and only the dangling attribution is cleared.
        "UPDATE app_installs SET installed_by=NULL WHERE installed_by IS NOT NULL AND installed_by NOT IN (SELECT id FROM users)",
        "DELETE FROM versions WHERE owner_id NOT IN (SELECT id FROM users)",
        "DELETE FROM file_metadata WHERE owner_id NOT IN (SELECT id FROM users)",
        "DELETE FROM quota_reservations WHERE user_id NOT IN (SELECT id FROM users)",
        "DELETE FROM upload_sessions WHERE owner_id NOT IN (SELECT id FROM users)",
        "DELETE FROM upload_publications WHERE owner_id NOT IN (SELECT id FROM users)",
        "DELETE FROM shares WHERE owner_id NOT IN (SELECT id FROM users)",
        "DELETE FROM encrypted_vault_items WHERE user_id NOT IN (SELECT id FROM users)",
        "DELETE FROM encrypted_vault_folders WHERE user_id NOT IN (SELECT id FROM users)",
        "DELETE FROM encrypted_vaults WHERE user_id NOT IN (SELECT id FROM users)",
        "DELETE FROM pim_objects WHERE collection_id NOT IN (SELECT id FROM pim_collections)",
        "DELETE FROM pim_collections WHERE owner_id NOT IN (SELECT id FROM users)",
    ];
    let mut removed = 0usize;
    for sql in statements {
        removed += tx.execute(sql, []).unwrap_or(0);
    }
    let (after, _) = referential_orphans(&tx)?;
    // Rolling back is what makes the dry run trustworthy: the statements really ran, so
    // the reported counts are measured rather than predicted, and then nothing persists.
    if dry_run {
        drop(tx);
        return Ok(
            json!({"v":1,"dry_run":true,"orphans_before":before,"orphans_after":after,"removed":removed,"tables":tables,"storage_removed":storage_removed}),
        );
    }
    audit_tx(
        &tx,
        None,
        "admin.integrity.repaired",
        "",
        json!({"orphans_before":before,"orphans_after":after,"removed":removed,"storage_removed":storage_removed}),
    )?;
    tx.commit()?;
    // The cached snapshot would otherwise keep reporting the pre-repair count for up
    // to five minutes, which reads as a failed repair.
    if let Ok(mut cache) = STORAGE_METADATA_INTEGRITY_CACHE.lock() {
        *cache = None;
    }
    Ok(
        json!({"v":1,"dry_run":false,"orphans_before":before,"orphans_after":after,"removed":removed,"tables":tables,"storage_removed":storage_removed}),
    )
}
fn metadata_integrity(config: &Config) -> Value {
    let now = auth::now();
    if let Ok(cache) = STORAGE_METADATA_INTEGRITY_CACHE.lock() {
        if let Some((checked, value)) = &*cache {
            if now - *checked < 300 {
                return value.clone();
            }
        }
    }
    let value=(||->Result<Value>{
        let conn=db::open(&config.db)?;
        let mut stmt=conn.prepare("PRAGMA quick_check(20)")?;
        let rows=stmt.query_map([],|r|r.get::<_,String>(0))?.filter_map(Result::ok).take(20).collect::<Vec<_>>();
        let pages_ok=rows.len()==1&&rows[0].eq_ignore_ascii_case("ok");
        drop(stmt);
        // A referential scan can be refused (locked database) without the page check
        // failing, so an unavailable result is reported rather than read as clean.
        let (orphans,orphan_tables,references_ok)=match referential_orphans(&conn){
            Ok((total,detail))=>(json!(total),json!(detail),Some(total==0)),
            Err(_)=>(json!("unavailable"),json!([]),None),
        };
        let status=if !pages_ok{"critical"}else{match references_ok{Some(true)=>"ok",Some(false)=>"degraded",None=>"unknown"}};
        Ok(json!({"checked":now,"status":status,
            "sqlite_quick_check":if pages_ok{json!("ok")}else{json!(rows)},
            "referential_orphans":orphans,"referential_orphan_tables":orphan_tables}))
    })().unwrap_or_else(|_|json!({"checked":now,"status":"critical","sqlite_quick_check":"unavailable","referential_orphans":"unavailable","referential_orphan_tables":[]}));
    if let Ok(mut cache) = STORAGE_METADATA_INTEGRITY_CACHE.lock() {
        *cache = Some((now, value.clone()));
    }
    value
}
fn host_storage_observation(config: &Config) -> Option<Value> {
    let path = config.root.join(".storage-health/host-observation.json");
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 4 * 1024 * 1024 {
        return None;
    }
    let value: Value = serde_json::from_reader(fs::File::open(path).ok()?).ok()?;
    (value.get("v").and_then(Value::as_i64) == Some(1)).then_some(value)
}
fn storage_health_history(config: &Config) -> Vec<Value> {
    let path = config.root.join(".storage-health/history.jsonl");
    let Ok(meta) = fs::metadata(&path) else { return Vec::new() };
    if !meta.is_file() || meta.len() > 16 * 1024 * 1024 {
        return Vec::new();
    }
    let Ok(text) = fs::read_to_string(path) else { return Vec::new() };
    let mut rows = text
        .lines()
        .rev()
        .take(145)
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|v| v.get("v").and_then(Value::as_i64) == Some(1))
        .collect::<Vec<_>>();
    rows.reverse();
    rows
}
// `series` says which time series the row came from, which `source_kind` cannot: the host
// file's own devices report "kernel-counters", while `record_smart` rewrites database rows
// to "host-collector". Trend comparisons must stay inside one series, so the origin has to
// be recorded by whoever read it rather than inferred from the payload.
fn smart_row(device: String, observed: i64, payload: &Value, series: &str) -> Value {
    json!({
        "series":series,
        "device":device,"observed":observed,"age":(auth::now()-observed).max(0),
        "health":payload.get("health").cloned().unwrap_or(Value::Null),
        "reallocated_sectors":payload.get("reallocated_sectors").cloned().unwrap_or(Value::Null),
        "pending_sectors":payload.get("pending_sectors").cloned().unwrap_or(Value::Null),
        "offline_uncorrectable":payload.get("offline_uncorrectable").cloned().unwrap_or(Value::Null),
        "temperature":payload.get("temperature").cloned().unwrap_or(Value::Null),
        "power_on_hours":payload.get("power_on_hours").cloned().unwrap_or(Value::Null),
        "source_kind":payload.get("source_kind").cloned().unwrap_or(Value::Null),
        "smart_capability":payload.get("smart_capability").cloned().unwrap_or(Value::Null),
        "io_errors":payload.get("io_errors").cloned().unwrap_or(Value::Null),
        "media_errors":payload.get("media_errors").cloned().unwrap_or(Value::Null),
        "unsafe_shutdowns":payload.get("unsafe_shutdowns").cloned().unwrap_or(Value::Null),
        "percentage_used":payload.get("percentage_used").cloned().unwrap_or(Value::Null),
        "device_state":payload.get("device_state").cloned().unwrap_or(Value::Null),
        "virtual":payload.get("virtual").cloned().unwrap_or(Value::Null)
    })
}
fn smart_reports(config: &Config) -> Result<Vec<Value>> {
    let conn = db::open_readonly(&config.db)?;
    let mut stmt =
        conn.prepare("SELECT device,observed,payload FROM smart_observations ORDER BY device,observed DESC")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)))?
        .filter_map(Result::ok)
        .collect::<Vec<_>>();
    let mut latest: HashMap<String, Value> = HashMap::new();
    for (device, observed, raw) in rows {
        if latest.contains_key(&device) {
            continue;
        }
        let payload: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
        latest.insert(device.clone(), smart_row(device, observed, &payload, "observations"));
    }
    if let Some(host) = host_storage_observation(config) {
        let observed = host.get("observed").and_then(Value::as_i64).unwrap_or(0);
        for payload in host.get("devices").and_then(Value::as_array).into_iter().flatten() {
            let Some(device) = payload.get("name").and_then(Value::as_str) else { continue };
            let replace =
                latest.get(device).and_then(|v| v.get("observed")).and_then(Value::as_i64).unwrap_or(0) <= observed;
            if replace {
                latest.insert(device.to_owned(), smart_row(device.to_owned(), observed, payload, "host-history"));
            }
        }
    }
    let mut out = latest.into_values().collect::<Vec<_>>();
    out.sort_by_key(|v| v.get("device").and_then(Value::as_str).unwrap_or("").to_owned());
    Ok(out)
}
// The reading immediately before the newest one for this device. A cumulative counter is
// only meaningful as a difference, so the comparison needs the previous sample; with fewer
// than two samples there is no trend to report, which is different from a trend of zero.
//
// The previous sample must come from the same series as the current one. Two independent
// series feed this: rows pushed to `smart_observations`, and the host collector's
// `history.jsonl`. `smart_reports` prefers whichever is newer, so comparing a host
// reading against a stale database row invents a trend that neither series contains --
// observed here as 26 -> 57 "rising" while all 1008 host samples were a flat 57.
fn smart_previous_io_errors(config: &Config, device: &str, series: &str, observed: i64) -> Result<Option<i64>> {
    if device.is_empty() {
        return Ok(None);
    }
    if series == "host-history" {
        // The newest host entry is the current reading, so the comparison point is the one
        // before it within the same file.
        let mut seen = Vec::new();
        for entry in storage_health_history(config) {
            let at = entry.get("observed").and_then(Value::as_i64).unwrap_or(0);
            if at >= observed {
                continue;
            }
            if let Some(devices) = entry.get("devices").and_then(Value::as_array) {
                if let Some(row) = devices.iter().find(|v| v.get("name").and_then(Value::as_str) == Some(device)) {
                    if let Some(value) = row.get("io_errors").and_then(Value::as_i64) {
                        seen.push((at, value))
                    }
                }
            }
        }
        seen.sort_by_key(|(at, _)| *at);
        return Ok(seen.last().map(|(_, value)| *value));
    }
    let conn = db::open(&config.db)?;
    let mut stmt=conn.prepare("SELECT payload FROM smart_observations WHERE device=? AND observed<? ORDER BY observed DESC,rowid DESC LIMIT 1")?;
    let rows = stmt
        .query_map(params![device, observed], |r| r.get::<_, String>(0))?
        .filter_map(Result::ok)
        .collect::<Vec<_>>();
    let Some(raw) = rows.first() else { return Ok(None) };
    let previous: Value = serde_json::from_str(raw).unwrap_or_else(|_| json!({}));
    Ok(previous.get("io_errors").and_then(Value::as_i64))
}
fn smart_alerts(config: &Config) -> Result<Vec<Value>> {
    let now = auth::now();
    let stale = std::env::var("NAS_SMART_STALE").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(30 * 60);
    let reallocated = std::env::var("NAS_SMART_WARN_REALLOCATED").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(1);
    let pending = std::env::var("NAS_SMART_WARN_PENDING").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(1);
    let temp = std::env::var("NAS_SMART_WARN_TEMPERATURE").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(55);
    let wear = std::env::var("NAS_SMART_WARN_PERCENTAGE_USED").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(90);
    let mut out = Vec::new();
    for row in smart_reports(config)? {
        let mut reasons = Vec::new();
        if let Some(h) = row["health"].as_str() {
            if !h.is_empty() && !matches!(h.to_lowercase().as_str(), "passed" | "ok" | "healthy") {
                reasons.push(json!({"code":"smart-health","severity":"critical","value":h.to_lowercase()}))
            }
        }
        if row["reallocated_sectors"].as_i64().is_some_and(|v| v >= reallocated) {
            reasons.push(json!({"code":"smart-reallocated","severity":"critical","value":row["reallocated_sectors"]}))
        }
        if row["pending_sectors"].as_i64().is_some_and(|v| v >= pending) {
            reasons.push(json!({"code":"smart-pending","severity":"critical","value":row["pending_sectors"]}))
        }
        if row["offline_uncorrectable"].as_i64().is_some_and(|v| v > 0) {
            reasons
                .push(json!({"code":"smart-uncorrectable","severity":"critical","value":row["offline_uncorrectable"]}))
        }
        if row["media_errors"].as_i64().is_some_and(|v| v > 0) {
            reasons.push(json!({"code":"smart-media-errors","severity":"critical","value":row["media_errors"]}))
        }
        // Unlike the SMART counters above, the kernel's `ioerr_cnt` is cumulative for the
        // life of the device and is commonly non-zero from boot or hypervisor history, so a
        // positive value alone does not mean the disk is failing now. Treating it as
        // critical pinned this appliance's health to "critical" permanently on an otherwise
        // healthy disk (57 lifetime errors against 10.1M completed operations), which
        // trains an operator to ignore the indicator -- the opposite of what a health light
        // is for. `observability_collector.py` already alerts only when the counter rises
        // between samples; this applies the same rule, using the recorded history rather
        // than a single reading.
        if let Some(current) = row["io_errors"].as_i64() {
            let series = row["series"].as_str().unwrap_or("");
            let observed = row["observed"].as_i64().unwrap_or(now);
            match smart_previous_io_errors(config, row["device"].as_str().unwrap_or(""), series, observed)? {
                Some(previous) if current > previous => reasons.push(
                    json!({"code":"device-io-errors-rising","severity":"critical","value":current,"previous":previous}),
                ),
                // No earlier sample means there is nothing to compare against yet. A
                // lifetime count is still worth showing, but as information, not an alarm.
                None if current > 0 => {
                    reasons.push(json!({"code":"device-io-errors-lifetime","severity":"unknown","value":current}))
                }
                _ => {}
            }
        }
        if row["temperature"].as_i64().is_some_and(|v| v >= temp) {
            reasons.push(json!({"code":"smart-temperature","severity":"warning","value":row["temperature"]}))
        }
        if row["percentage_used"].as_i64().is_some_and(|v| v >= wear) {
            reasons.push(json!({"code":"smart-wear","severity":"warning","value":row["percentage_used"]}))
        }
        if let Some(state) = row["device_state"].as_str() {
            if !state.is_empty()
                && !matches!(state.to_ascii_lowercase().as_str(), "running" | "active" | "online" | "live")
            {
                reasons.push(json!({"code":"device-state","severity":"warning","value":state}))
            }
        }
        if now - row["observed"].as_i64().unwrap_or(now) > stale {
            reasons.push(json!({"code":"smart-stale","severity":"warning","value":row["observed"]}))
        }
        if !reasons.is_empty() {
            out.push(json!({"device":row["device"],"observed":row["observed"],"reasons":reasons}))
        }
    }
    Ok(out)
}
fn sys_text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default().trim().to_owned()
}
fn block_devices() -> Vec<Value> {
    let root = Path::new("/sys/block");
    let mut out = Vec::new();
    let Ok(read) = fs::read_dir(root) else { return out };
    let mut names =
        read.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().to_string()).collect::<Vec<_>>();
    names.sort();
    for name in names {
        if ["loop", "ram", "zram"].iter().any(|p| name.starts_with(p)) {
            continue;
        };
        let base = root.join(&name);
        let Ok(sectors) = sys_text(&base.join("size")).parse::<u64>() else { continue };
        if sectors == 0 {
            continue;
        };
        let model = format!("{} {}", sys_text(&base.join("device/vendor")), sys_text(&base.join("device/model")))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let mut partitions = Vec::new();
        if let Ok(children) = fs::read_dir(&base) {
            let mut children = children.filter_map(Result::ok).collect::<Vec<_>>();
            children.sort_by_key(|e| e.file_name());
            for e in children {
                let child = e.file_name().to_string_lossy().to_string();
                if child.starts_with(&name) && e.path().join("partition").exists() {
                    let size = sys_text(&e.path().join("size")).parse::<u64>().unwrap_or(0) * 512;
                    partitions.push(json!({"name":child,"size":size}))
                }
            }
        }
        let stat =
            sys_text(&base.join("stat")).split_whitespace().filter_map(|v| v.parse::<u64>().ok()).collect::<Vec<_>>();
        let io =
            if stat.len() >= 7 { json!({"read_bytes":stat[2]*512,"write_bytes":stat[6]*512}) } else { Value::Null };
        out.push(json!({"name":name,"model":if model.is_empty(){Value::Null}else{json!(model)},"size":sectors*512,"rotational":sys_text(&base.join("queue/rotational"))=="1","removable":sys_text(&base.join("removable"))=="1","read_only":sys_text(&base.join("ro"))=="1","partitions":partitions,"io":io}))
    }
    out
}
fn host_fs_for_device<'a>(host: Option<&'a Value>, device: &str) -> Option<&'a Value> {
    host?.get("filesystems")?.as_array()?.iter().find(|v| v.get("device").and_then(Value::as_str) == Some(device))
}
fn mounted_filesystems(config: &Config) -> Vec<Value> {
    let text = fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    let kinds = BTreeSet::from([
        "ext2", "ext3", "ext4", "xfs", "btrfs", "zfs", "f2fs", "vfat", "exfat", "ntfs", "jfs", "reiserfs",
    ]);
    let mut seen: HashMap<String, (String, String, String)> = HashMap::new();
    for line in text.lines() {
        let p = line.split_whitespace().collect::<Vec<_>>();
        if p.len() < 4 || !p[0].starts_with("/dev/") || !kinds.contains(p[2]) {
            continue;
        };
        let target = p[1].replace("\\040", " ");
        if seen.get(p[0]).is_none_or(|(old, _, _)| target.len() < old.len()) {
            seen.insert(p[0].to_owned(), (target, p[2].to_owned(), p[3].to_owned()));
        }
    }
    let notice = std::env::var("NAS_STORAGE_NOTICE_PERCENT").ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(80.0);
    let warn = std::env::var("NAS_STORAGE_WARN_PERCENT").ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(90.0);
    let critical =
        std::env::var("NAS_STORAGE_CRITICAL_PERCENT").ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(95.0);
    let host = host_storage_observation(config);
    let mut out = Vec::new();
    for (device, (mount, kind, options)) in seen {
        let c = std::ffi::CString::new(mount.clone()).ok();
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        if c.is_none() || unsafe { libc::statvfs(c.unwrap().as_ptr(), &mut stat) } != 0 {
            continue;
        };
        let total = stat.f_blocks as u64 * stat.f_frsize as u64;
        let free = stat.f_bavail as u64 * stat.f_frsize as u64;
        let used = total.saturating_sub(free);
        let percent = if total > 0 { ((used as f64 / total as f64) * 1000.0).round() / 10.0 } else { 0.0 };
        let inode_total = stat.f_files as u64;
        let inode_free = stat.f_favail as u64;
        let inode_used = inode_total.saturating_sub(inode_free);
        let inode_percent =
            (inode_total > 0).then(|| ((inode_used as f64 / inode_total as f64) * 1000.0).round() / 10.0);
        let host_fs = host_fs_for_device(host.as_ref(), &device);
        let read_only = options.split(',').any(|v| v == "ro")
            || host_fs.and_then(|v| v.get("read_only")).and_then(Value::as_bool).unwrap_or(false);
        let errors = host_fs.and_then(|v| v.get("filesystem_errors")).and_then(Value::as_i64);
        let health =
            storage_health::filesystem_health(percent, inode_percent, read_only, errors, notice, warn, critical);
        let status = health.get("status").and_then(Value::as_str).unwrap_or("unknown");
        out.push(json!({"device":device,"mount":mount,"filesystem":kind,"options":options,"total":total,"used":used,"free":free,"percent":percent,"inode_total":inode_total,"inode_used":inode_used,"inode_free":inode_free,"inode_percent":inode_percent,"read_only":read_only,"filesystem_errors":errors,"status":status,"reasons":health["reasons"],"warning":matches!(status,"warning"|"critical")}))
    }
    out.sort_by_key(|v| v["device"].as_str().unwrap_or("").to_owned());
    out
}
fn raid_arrays() -> Vec<Value> {
    let text = fs::read_to_string("/proc/mdstat").unwrap_or_default();
    let header = Regex::new(r"^(md\d+)\s*:\s*(\S+)\s+(\S+)\s+(.*)$").unwrap();
    let counts = Regex::new(r"\[(\d+)/(\d+)\]").unwrap();
    let progress = Regex::new(r"(resync|recovery|reshape|check)\s*=\s*([\d.]+)%").unwrap();
    let mut out: Vec<Value> = Vec::new();
    for line in text.lines() {
        if let Some(c) = header.captures(line) {
            let members = c[4].split_whitespace().map(|v| v.split('[').next().unwrap_or(v)).collect::<Vec<_>>();
            out.push(json!({"name":&c[1],"state":&c[2],"level":&c[3],"members":members,"degraded":Value::Null,"total":Value::Null,"active":Value::Null,"resync":Value::Null,"status":"unknown"}));
            continue;
        }
        let Some(last) = out.last_mut() else { continue };
        if let Some(c) = counts.captures(line) {
            let total = c[1].parse::<i64>().unwrap_or(0);
            let active = c[2].parse::<i64>().unwrap_or(0);
            last["total"] = json!(total);
            last["active"] = json!(active);
            last["degraded"] = json!(active < total);
            last["status"] = json!(if active < total { "critical" } else { "ok" })
        }
        if let Some(c) = progress.captures(line) {
            last["resync"] = json!({"action":&c[1],"percent":c[2].parse::<f64>().unwrap_or(0.0)});
            if last["status"] != "critical" {
                last["status"] = json!("warning")
            }
        }
    }
    out
}
fn block_chain_visit(name: &str, out: &mut Vec<String>, seen: &mut BTreeSet<String>) {
    if name.is_empty() || !seen.insert(name.to_owned()) {
        return;
    }
    out.push(name.to_owned());
    let base = Path::new("/sys/class/block").join(name);
    if let Ok(children) = fs::read_dir(base.join("slaves")) {
        let mut names =
            children.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().to_string()).collect::<Vec<_>>();
        names.sort();
        for child in names {
            block_chain_visit(&child, out, seen)
        }
    }
    if base.join("partition").exists() {
        if let Ok(real) = fs::canonicalize(&base) {
            if let Some(parent) = real.parent().and_then(|p| p.file_name()).and_then(|v| v.to_str()) {
                block_chain_visit(parent, out, seen)
            }
        }
    }
}
fn data_device_chain(device: &str) -> Vec<String> {
    let path = fs::canonicalize(device).unwrap_or_else(|_| PathBuf::from(device));
    let name = path.file_name().and_then(|v| v.to_str()).unwrap_or_else(|| device.trim_start_matches("/dev/"));
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    block_chain_visit(name, &mut out, &mut seen);
    out
}
fn compact_health_history(history: &[Value], data_device: &str, data_chain: &[String]) -> Vec<Value> {
    let chain = data_chain.iter().map(String::as_str).collect::<BTreeSet<_>>();
    history.iter().rev().take(48).rev().map(|entry|{let fsrow=entry.get("filesystems").and_then(Value::as_array).and_then(|rows|rows.iter().find(|v|v.get("device").and_then(Value::as_str)==Some(data_device)));let total=fsrow.and_then(|v|v.get("total")).and_then(Value::as_u64).unwrap_or(0);let used=fsrow.and_then(|v|v.get("used")).and_then(Value::as_u64).unwrap_or(0);let inode_total=fsrow.and_then(|v|v.get("inode_total")).and_then(Value::as_u64).unwrap_or(0);let inode_used=fsrow.and_then(|v|v.get("inode_used")).and_then(Value::as_u64).unwrap_or(0);let devices=entry.get("devices").and_then(Value::as_array).cloned().unwrap_or_default();let max_counter=|key:&str|devices.iter().filter(|v|v.get("name").and_then(Value::as_str).is_some_and(|n|chain.contains(n))).filter_map(|v|v.get(key).and_then(Value::as_u64)).max().unwrap_or(0);json!({"observed":entry.get("observed").cloned().unwrap_or(Value::Null),"percent":if total>0{Some(((used as f64/total as f64)*1000.0).round()/10.0)}else{None},"inode_percent":if inode_total>0{Some(((inode_used as f64/inode_total as f64)*1000.0).round()/10.0)}else{None},"filesystem_errors":fsrow.and_then(|v|v.get("filesystem_errors")).cloned().unwrap_or(Value::Null),"io_errors":max_counter("io_errors"),"media_errors":max_counter("media_errors"),"unsafe_shutdowns":max_counter("unsafe_shutdowns")})}).collect()
}
// ---------------------------------------------------------------------------
// Storage pools
//
// The API never runs mdadm. It validates a request against the last device
// inventory the host agent published, records an intent row, and lets the
// host-side agent execute it. That keeps privileged work outside the
// unprivileged API container while still giving the UI a single place to look
// for progress.
// ---------------------------------------------------------------------------

fn pool_agent_inventory(config: &Config) -> Option<Value> {
    let path = config.root.join(".storage-health").join("device-inventory.json");
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str::<Value>(&raw).ok()
}

/// Whether the agent of this server can do something. An older one would make a plain pool without saying so.
fn pool_agent_can(config: &Config, what: &str) -> bool {
    pool_agent_inventory(config).is_some_and(|seen| seen["tools"][what] == true)
}

/// Devices the host agent reported, joined with pool ownership from the database.
fn pool_devices(config: &Config) -> Result<(Vec<storage_pools::Device>, Option<i64>)> {
    let observation = pool_agent_inventory(config);
    let observed = observation.as_ref().and_then(|v| v.get("observed")).and_then(Value::as_i64);
    let claims = {
        let conn = db::open_readonly(&config.db)?;
        let mut stmt = conn.prepare("SELECT device,pool_id FROM storage_pool_members WHERE role!='failed'")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.filter_map(std::result::Result::ok).collect::<HashMap<String, String>>()
    };
    let mut out = Vec::new();
    if let Some(list) = observation.as_ref().and_then(|v| v.get("devices")).and_then(Value::as_array) {
        for row in list {
            let Some(name) = row.get("name").and_then(Value::as_str) else { continue };
            out.push(storage_pools::Device {
                name: name.to_owned(),
                size_bytes: row.get("size_bytes").and_then(Value::as_u64).unwrap_or(0),
                in_use: row.get("in_use").and_then(Value::as_bool).unwrap_or(true),
                system: row.get("system").and_then(Value::as_bool).unwrap_or(true),
                pool_id: claims.get(name).cloned(),
            });
        }
    }
    Ok((out, observed))
}

/// Snapshot for the admin storage tab.
///
/// The agent staleness flag is reported rather than hidden: if the host agent
/// stopped, the device list is a lie and the UI must say so instead of offering
/// to build an array from stale data.
pub fn storage_pool_snapshot(config: &Config) -> Result<Value> {
    let (devices, observed) = pool_devices(config)?;
    // Kernel rebuild state, keyed by array device. Read once per snapshot.
    let arrays: HashMap<String, Value> = pool_agent_inventory(config)
        .and_then(|v| v.get("arrays").cloned())
        .and_then(|v| v.as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()))
        .unwrap_or_default();
    let conn = db::open_readonly(&config.db)?;
    let mut pools = Vec::new();
    {
        let mut stmt=conn.prepare(&format!("SELECT id,name,{},device,filesystem,mount_point,state,usable_bytes,raw_bytes,created,attach_path,attach_state,encrypted FROM storage_pools WHERE state!='removed' ORDER BY created DESC", storage_pools::LEVEL_SQL))?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, String>(10)?,
                r.get::<_, String>(11)?,
                r.get::<_, bool>(12)?,
            ))
        })?;
        let collected = rows.filter_map(std::result::Result::ok).collect::<Vec<_>>();
        for row in collected {
            let (
                id,
                name,
                level,
                device,
                filesystem,
                mount_point,
                state,
                usable,
                raw,
                created,
                attach_path,
                attach_state,
                encrypted,
            ) = row;
            let mut members = Vec::new();
            let mut mstmt = conn.prepare(
                "SELECT device,role,size_bytes,added FROM storage_pool_members WHERE pool_id=? ORDER BY device",
            )?;
            let mrows=mstmt.query_map(params![id],|r|Ok(json!({"device":r.get::<_,String>(0)?,"role":r.get::<_,String>(1)?,"size_bytes":r.get::<_,i64>(2)?,"added":r.get::<_,i64>(3)?})))?;
            for member in mrows.filter_map(std::result::Result::ok) {
                members.push(member)
            }
            // Fault tolerance is a property of the data members only. A hot spare
            // is standby capacity, not a mirror leg, so counting it here would
            // report a 2-disk raid1 with one spare as surviving two losses when it
            // survives one. The spare shortens the window, it does not widen it.
            let active_members =
                members.iter().filter(|m| m.get("role").and_then(serde_json::Value::as_str) == Some("active")).count();
            let spare_members =
                members.iter().filter(|m| m.get("role").and_then(serde_json::Value::as_str) == Some("spare")).count();
            let tolerance = storage_pools::Level::parse(&level).map(|l| l.fault_tolerance(active_members)).unwrap_or(0);
            let failed_members =
                members.iter().filter(|m| m.get("role").and_then(serde_json::Value::as_str) == Some("failed")).count();
            // A brand new parity array spends its first minutes in resync and
            // reports itself degraded the whole time. Treating that as a lost disk
            // means every pool anyone creates fires a false alarm, so the rebuild
            // action from the kernel is carried alongside the classification.
            let rebuild =
                arrays.get(&device).and_then(|v| v.get("action")).and_then(Value::as_str).map(ToOwned::to_owned);
            let rebuild_percent = arrays.get(&device).and_then(|v| v.get("percent")).and_then(Value::as_f64);
            let health = storage_pools::classify_health(&state, failed_members, spare_members);
            // Counted here rather than inside json! because a braced block in
            // that macro parses as a JSON object, not as Rust.
            let folder_count: i64 = conn
                .query_row("SELECT count(*) FROM team_folders WHERE pool_id=?", params![id], |r| r.get(0))
                .unwrap_or(0);
            pools.push(json!({
                "id":id,"name":name,"level":level,"device":device,"filesystem":filesystem,
                "mount_point":mount_point,"state":state,"encrypted":encrypted,"usable_bytes":usable,"raw_bytes":raw,
                "created":created,"members":members,"fault_tolerance":tolerance,
                "active_members":active_members,"spare_members":spare_members,
                "failed_members":failed_members,
                // Derived rather than stored: a pool that reads active while a dead
                // disk is still installed needs a human, and "active" alone hides that.
                "health":health.as_str(),
                // Suppressed while the kernel is actively rebuilding or resyncing:
                // that is work in progress, not a disk waiting to be replaced.
                "needs_operator":storage_pools::needs_operator_now(health,rebuild.as_deref()),
                "rebuild":rebuild,"rebuild_percent":rebuild_percent,
                "damage":arrays.get(&device).and_then(|v| v.get("damage")),
                "problem":arrays.get(&device).and_then(|v| v.get("problem")).and_then(Value::as_str),
                "attach_path":attach_path,"attach_state":attach_state,
                "serves_data":storage_pools::Attach::parse(&attach_state).is_some_and(storage_pools::Attach::serves_data),
                "needs_restart":storage_pools::Attach::parse(&attach_state).is_some_and(storage_pools::Attach::needs_restart),
                "team_folders":folder_count,
                // Whether the UI should offer expansion at all. raid0 and raid10
                // are excluded because the agent will not reshape them.
                "can_grow":storage_pools::Level::parse(&level).is_some_and(storage_pools::can_grow),
                "can_spare":storage_pools::Level::parse(&level).is_some_and(|l|l.fault_tolerance(l.min_devices())>0)
            }));
        }
    }
    let mut intents = Vec::new();
    {
        let mut stmt=conn.prepare("SELECT id,pool_id,operation,state,requested,started,finished,detail FROM storage_pool_intents ORDER BY requested DESC LIMIT 25")?;
        let rows = stmt.query_map([], |r| {
            Ok(json!({
                "id":r.get::<_,String>(0)?,"pool_id":r.get::<_,Option<String>>(1)?,"operation":r.get::<_,String>(2)?,
                "state":r.get::<_,String>(3)?,"requested":r.get::<_,i64>(4)?,"started":r.get::<_,Option<i64>>(5)?,
                "finished":r.get::<_,Option<i64>>(6)?,"detail":r.get::<_,String>(7)?
            }))
        })?;
        for row in rows.filter_map(std::result::Result::ok) {
            intents.push(row)
        }
    }
    drop(conn);
    let age = observed.map(|t| (auth::now() - t).max(0));
    let stale_after = std::env::var("NAS_POOL_AGENT_STALE").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(300);
    // What is on a disk now, so that nobody gives away one with files by mistake.
    let inventory = pool_agent_inventory(config).unwrap_or_default();
    let holds = |name: &str| {
        let rows = inventory["devices"].as_array()?;
        rows.iter().find(|row| row["name"] == name)?["filesystem"].as_str().map(ToOwned::to_owned)
    };
    let device_rows = devices
        .iter()
        .map(|d| {
            json!({
                "name":d.name,"size_bytes":d.size_bytes,"in_use":d.in_use,"system":d.system,
                "filesystem":holds(&d.name).unwrap_or_default(),
                "pool_id":d.pool_id,"eligible":!d.system&&!d.in_use&&d.size_bytes>0&&d.pool_id.is_none()
            })
        })
        .collect::<Vec<_>>();
    let eligible = devices.iter().filter(|d| !d.system && !d.in_use && d.size_bytes > 0 && d.pool_id.is_none()).count();
    let suggested = storage_pools::suggest_level(eligible).map(|l| l.as_str());
    let stale = match age {
        None => true,
        Some(value) => value > stale_after,
    };
    Ok(json!({
        "v":1,
        "pools":pools,
        "intents":intents,
        "devices":device_rows,
        "eligible_devices":eligible,
        "suggested_level":suggested,
        "support_matrix":storage_pools::support_matrix(),
        "levels":[
            {"level":"healing","min_devices":2,"redundant":true},
            {"level":"raid1","min_devices":2,"redundant":true},
            {"level":"raid5","min_devices":3,"redundant":true},
            {"level":"raid6","min_devices":4,"redundant":true},
            {"level":"raid10","min_devices":4,"redundant":true},
            {"level":"raid0","min_devices":2,"redundant":false},
            {"level":"linear","min_devices":2,"redundant":false}
        ],
        "agent":{"observed":observed,"age":age,"stale":stale,"encryption":pool_agent_can(config, "encryption"),"healing":pool_agent_can(config, "healing")}
    }))
}

/// Preview capacity for a candidate selection without recording anything.
fn storage_pool_preview(config: &Config, level: &str, devices: &[String]) -> Result<Value> {
    let (inventory, _) = pool_devices(config)?;
    match storage_pools::plan_create("preview", level, devices, &inventory) {
        Ok(plan) => Ok(
            json!({"v":1,"ok":true,"level":plan.level.as_str(),"capacity":plan.capacity.to_json(),"fault_tolerance":plan.level.fault_tolerance(plan.members.len())}),
        ),
        Err(code) => Ok(json!({"v":1,"ok":false,"error":code})),
    }
}

fn storage_pool_create(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    let name = body.get("name").and_then(Value::as_str).unwrap_or("").trim().to_owned();
    let level = body.get("level").and_then(Value::as_str).unwrap_or("").to_owned();
    let filesystem = body.get("filesystem").and_then(Value::as_str).unwrap_or("ext4").to_owned();
    if !matches!(filesystem.as_str(), "ext4" | "xfs" | "btrfs") {
        bail!("storage-pool-unsupported-filesystem")
    }
    let encrypted = body.get("encrypted").and_then(Value::as_bool).unwrap_or(false);
    if encrypted && !pool_agent_can(config, "encryption") {
        bail!("storage-pool-encryption-unavailable")
    }
    let healing = level == "healing";
    if healing && !pool_agent_can(config, "healing") {
        bail!("storage-pool-healing-unavailable")
    }
    let filesystem = if healing { "btrfs".to_owned() } else { filesystem };
    let devices = body
        .get("devices")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(Value::as_str).map(ToOwned::to_owned).collect::<Vec<_>>())
        .unwrap_or_default();
    let (inventory, observed) = pool_devices(config)?;
    // Refuse to act on a stale inventory: building an array from a device list
    // that no longer reflects reality is how disks get wiped by accident.
    let stale_after = std::env::var("NAS_POOL_AGENT_STALE").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(300);
    match observed {
        None => bail!("storage-pool-agent-unavailable"),
        Some(t) if (auth::now() - t).max(0) > stale_after => bail!("storage-pool-agent-stale"),
        Some(_) => {}
    }
    let plan = storage_pools::plan_create(&name, &level, &devices, &inventory).map_err(anyhow::Error::msg)?;
    let id = uuid::Uuid::new_v4().to_string();
    let intent_id = uuid::Uuid::new_v4().to_string();
    let (engine, stored_level) = plan.level.stored();
    let payload =
        json!({"name":plan.name,"level":stored_level,"devices":devices,"filesystem":filesystem,"encrypted":encrypted});
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    // The name of a pool that was deleted, or could not be made, is free again.
    tx.execute("DELETE FROM storage_pools WHERE name=? AND state='removed'", params![plan.name])?;
    tx.execute(
        "INSERT INTO storage_pools(id,name,level,device,filesystem,mount_point,state,usable_bytes,raw_bytes,created,created_by,encrypted,engine) VALUES(?,?,?,'',?,'','creating',?,?,?,?,?,?)",
        params![id,plan.name,stored_level,filesystem,plan.capacity.usable as i64,plan.capacity.raw as i64,auth::now(),user.id,encrypted,engine]
    )?;
    tx.execute(
        "INSERT INTO storage_pool_intents(id,pool_id,operation,payload,state,requested,requested_by) VALUES(?,?,'create',?,'pending',?,?)",
        params![intent_id,id,payload.to_string(),auth::now(),user.id]
    )?;
    audit_tx(
        &tx,
        Some(user.id.as_str()),
        "storage-pool-create",
        &plan.name,
        json!({"level":plan.level.as_str(),"devices":devices,"usable_bytes":plan.capacity.usable,"encrypted":encrypted}),
    )?;
    tx.commit()?;
    Ok(
        json!({"v":1,"pool":{"id":id,"name":plan.name,"level":plan.level.as_str(),"state":"creating","capacity":plan.capacity.to_json()},"intent":intent_id}),
    )
}

/// Expand a pool by adding members and reshaping it.
///
/// The gain is computed and returned before the reshape starts. A reshape can
/// run for hours and cannot be undone partway, so the operator has to be able to
/// see what it produces first.
fn storage_pool_grow(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    let pool_id = body.get("pool").and_then(Value::as_str).unwrap_or("").to_owned();
    if pool_id.is_empty() {
        bail!("storage-pool-required")
    }
    let requested: Vec<String> = body
        .get("devices")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(ToOwned::to_owned).collect())
        .unwrap_or_default();
    let conn = db::open(&config.db)?;
    let row = conn
        .query_row(
            &format!(
                "SELECT device,name,{},state FROM storage_pools WHERE id=? AND state!='removed'",
                storage_pools::LEVEL_SQL
            ),
            params![pool_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)),
        )
        .optional()?;
    let existing: Vec<u64> = {
        let mut stmt = conn
            .prepare("SELECT size_bytes FROM storage_pool_members WHERE pool_id=? AND role='active' ORDER BY device")?;
        let rows = stmt.query_map(params![pool_id], |r| r.get::<_, i64>(0))?;
        rows.filter_map(std::result::Result::ok).map(|v| v.max(0) as u64).collect()
    };
    drop(conn);
    let Some((array, pool_name, level, state)) = row else { bail!("storage-pool-not-found") };
    if array.is_empty() || state == "creating" {
        bail!("storage-pool-not-ready")
    }
    // Member sizes are recorded as 0 by the create path, so fall back to the
    // inventory rather than planning against zeroes, which would make every
    // expansion look like a gain.
    let (inventory, _) = pool_devices(config)?;
    let existing = if existing.iter().any(|v| *v == 0) {
        let conn = db::open(&config.db)?;
        let mut stmt = conn.prepare("SELECT device FROM storage_pool_members WHERE pool_id=? AND role='active'")?;
        let names: Vec<String> =
            stmt.query_map(params![pool_id], |r| r.get::<_, String>(0))?.filter_map(std::result::Result::ok).collect();
        drop(stmt);
        names.iter().map(|n| inventory.iter().find(|d| &d.name == n).map(|d| d.size_bytes).unwrap_or(0)).collect()
    } else {
        existing
    };
    if existing.iter().any(|v| *v == 0) {
        bail!("storage-pool-member-size-unknown")
    }
    let plan =
        storage_pools::plan_grow(&level, &state, &existing, &requested, &inventory).map_err(anyhow::Error::msg)?;
    let payload = json!({"array":array,"devices":requested});
    let intent_id = uuid::Uuid::new_v4().to_string();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO storage_pool_intents(id,pool_id,operation,payload,state,requested,requested_by) VALUES(?,?,'grow',?,'pending',?,?)",
        params![intent_id,pool_id,payload.to_string(),auth::now(),user.id]
    )?;
    audit_tx(
        &tx,
        Some(user.id.as_str()),
        "storage-pool-grow",
        &pool_name,
        json!({"array":array,"devices":requested,"gained_bytes":plan.gained()}),
    )?;
    tx.commit()?;
    Ok(json!({"v":1,"intent":intent_id,"plan":plan.to_json()}))
}

/// Preview an expansion without committing to it.
fn storage_pool_grow_preview(config: &Config, body: &Value) -> Result<Value> {
    let pool_id = body.get("pool").and_then(Value::as_str).unwrap_or("").to_owned();
    if pool_id.is_empty() {
        bail!("storage-pool-required")
    }
    let requested: Vec<String> = body
        .get("devices")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(ToOwned::to_owned).collect())
        .unwrap_or_default();
    let conn = db::open(&config.db)?;
    let row = conn
        .query_row(
            &format!("SELECT {},state FROM storage_pools WHERE id=? AND state!='removed'", storage_pools::LEVEL_SQL),
            params![pool_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    let names: Vec<String> = {
        let mut stmt = conn.prepare("SELECT device FROM storage_pool_members WHERE pool_id=? AND role='active'")?;
        stmt.query_map(params![pool_id], |r| r.get::<_, String>(0))?.filter_map(std::result::Result::ok).collect()
    };
    drop(conn);
    let Some((level, state)) = row else { bail!("storage-pool-not-found") };
    let (inventory, _) = pool_devices(config)?;
    let existing: Vec<u64> =
        names.iter().map(|n| inventory.iter().find(|d| &d.name == n).map(|d| d.size_bytes).unwrap_or(0)).collect();
    let plan =
        storage_pools::plan_grow(&level, &state, &existing, &requested, &inventory).map_err(anyhow::Error::msg)?;
    Ok(json!({"v":1,"plan":plan.to_json()}))
}
/// Record a member-level operation (add spare, fail, remove) or a scrub.
fn storage_pool_operate(config: &Config, user: &auth::SessionUser, operation: &str, body: &Value) -> Result<Value> {
    // Refuse anything not declared, so a typo in a route cannot queue an intent
    // the host agent will silently ignore.
    if !storage_pools::is_pool_operation(operation) {
        bail!("storage-pool-unknown-operation")
    }
    let pool_id = body.get("pool").and_then(Value::as_str).unwrap_or("").to_owned();
    if pool_id.is_empty() {
        bail!("storage-pool-required")
    }
    let conn = db::open(&config.db)?;
    let row = conn
        .query_row(
            "SELECT device,name,state FROM storage_pools WHERE id=? AND state!='removed'",
            params![pool_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
        )
        .optional()?;
    drop(conn);
    let Some((array, pool_name, state)) = row else { bail!("storage-pool-not-found") };
    if array.is_empty() || state == "creating" {
        bail!("storage-pool-not-ready")
    }
    let mut payload = json!({"array":array});
    if operation != "scrub" {
        let device = body.get("device").and_then(Value::as_str).unwrap_or("").to_owned();
        if device.is_empty() {
            bail!("storage-pool-device-required")
        }
        if operation == "add-spare" {
            // Only validate replacements against the inventory. Failing or
            // removing a device that has already disappeared must stay possible,
            // otherwise a dead disk could never be cleared.
            //
            // plan_spare also refuses levels that cannot rebuild: a spare on
            // raid0 or linear would consume a disk and change nothing about
            // survivability, which is worth saying rather than accepting.
            let (inventory, _) = pool_devices(config)?;
            let conn = db::open(&config.db)?;
            let level: String = conn.query_row(
                &format!("SELECT {} FROM storage_pools WHERE id=?", storage_pools::LEVEL_SQL),
                params![pool_id],
                |r| r.get(0),
            )?;
            drop(conn);
            storage_pools::plan_spare(&level, &device, &inventory).map_err(anyhow::Error::msg)?;
        }
        payload["device"] = json!(device);
    }
    let intent_id = uuid::Uuid::new_v4().to_string();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO storage_pool_intents(id,pool_id,operation,payload,state,requested,requested_by) VALUES(?,?,?,?,'pending',?,?)",
        params![intent_id,pool_id,operation,payload.to_string(),auth::now(),user.id]
    )?;
    audit_tx(&tx, Some(user.id.as_str()), &format!("storage-pool-{operation}"), &pool_name, payload.clone())?;
    tx.commit()?;
    Ok(json!({"v":1,"intent":intent_id,"operation":operation}))
}

/// Tear down a pool. Requires the operator to retype the pool name: this
/// destroys every byte on the array, and a checkbox is too easy to hit.
fn storage_pool_delete(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    let pool_id = body.get("pool").and_then(Value::as_str).unwrap_or("").to_owned();
    let confirm = body.get("confirm").and_then(Value::as_str).unwrap_or("").trim().to_owned();
    let wipe = body.get("wipe").and_then(Value::as_bool).unwrap_or(false);
    if pool_id.is_empty() {
        bail!("storage-pool-required")
    }
    let conn = db::open(&config.db)?;
    let row = conn
        .query_row(
            "SELECT name,device,mount_point FROM storage_pools WHERE id=? AND state!='removed'",
            params![pool_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
        )
        .optional()?;
    drop(conn);
    let Some((name, array, mount_point)) = row else { bail!("storage-pool-not-found") };
    if confirm != name {
        bail!("storage-pool-confirmation-mismatch")
    }
    let payload = json!({"array":array,"mount_point":mount_point,"wipe":wipe});
    let intent_id = uuid::Uuid::new_v4().to_string();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO storage_pool_intents(id,pool_id,operation,payload,state,requested,requested_by) VALUES(?,?,'delete',?,'pending',?,?)",
        params![intent_id,pool_id,payload.to_string(),auth::now(),user.id]
    )?;
    audit_tx(&tx, Some(user.id.as_str()), "storage-pool-delete", &name, json!({"array":array,"wipe":wipe}))?;
    tx.commit()?;
    Ok(json!({"v":1,"intent":intent_id,"pool":pool_id,"wipe":wipe}))
}

/// Promote a pool so it actually holds served data.
///
/// This is the step that turns a built array into storage the product uses. It
/// records an intent; the host agent mounts the array under the data root and
/// reports whether the running API containers can see it. They often cannot: the
/// data root is bind-mounted with rprivate propagation, so a mount made after a
/// container started is invisible until the container is recreated. That is why
/// the attach state has a distinct awaiting-restart value instead of pretending
/// success.
fn storage_pool_attach(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    let pool_id = body.get("pool").and_then(Value::as_str).unwrap_or("").to_owned();
    if pool_id.is_empty() {
        bail!("storage-pool-required")
    }
    let conn = db::open(&config.db)?;
    let row = conn
        .query_row(
            "SELECT name,device,state,filesystem,attach_state FROM storage_pools WHERE id=? AND state!='removed'",
            params![pool_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    drop(conn);
    let Some((name, array, state, filesystem, attach_state)) = row else { bail!("storage-pool-not-found") };
    if array.is_empty() {
        bail!("storage-pool-not-ready")
    }
    storage_pools::can_attach(&state, &attach_state).map_err(anyhow::Error::msg)?;
    // Default to the pool's own name so the common case needs no path input.
    let requested = body
        .get("attach_path")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("{}{}", storage_pools::ATTACH_PREFIX, name));
    let relative = storage_pools::attach_path(&requested).map_err(anyhow::Error::msg)?;
    // Two pools must not target the same directory.
    let conn = db::open(&config.db)?;
    // failed is excluded alongside detached: a pool whose attach was refused
    // does not hold the path, and counting it blocked every retry.
    let taken:i64=conn.query_row("SELECT count(*) FROM storage_pools WHERE attach_path=? AND id!=? AND attach_state NOT IN ('detached','failed')",params![relative,pool_id],|r|r.get(0))?;
    drop(conn);
    if taken > 0 {
        bail!(storage_pools::ERR_ATTACH_OCCUPIED)
    }
    let payload = json!({
        "array":array,
        "attach_path":relative,
        "filesystem":filesystem,
    });
    let intent_id = uuid::Uuid::new_v4().to_string();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE storage_pools SET attach_state='attaching',attach_path=? WHERE id=?",
        params![relative, pool_id],
    )?;
    tx.execute(
        "INSERT INTO storage_pool_intents(id,pool_id,operation,payload,state,requested,requested_by) VALUES(?,?,'attach',?,'pending',?,?)",
        params![intent_id,pool_id,payload.to_string(),auth::now(),user.id]
    )?;
    audit_tx(&tx, Some(user.id.as_str()), "storage-pool-attach", &name, json!({"array":array,"attach_path":relative}))?;
    tx.commit()?;
    Ok(json!({"v":1,"intent":intent_id,"attach_path":relative}))
}

/// Stop serving data from a pool. Refused while team folders still live on it,
/// because unmounting would make their files vanish while the rows survive.
fn storage_pool_detach(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    let pool_id = body.get("pool").and_then(Value::as_str).unwrap_or("").to_owned();
    if pool_id.is_empty() {
        bail!("storage-pool-required")
    }
    let conn = db::open(&config.db)?;
    let row = conn
        .query_row(
            "SELECT name,attach_path,attach_state FROM storage_pools WHERE id=? AND state!='removed'",
            params![pool_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
        )
        .optional()?;
    let dependents: i64 =
        conn.query_row("SELECT count(*) FROM team_folders WHERE pool_id=?", params![pool_id], |r| r.get(0))?;
    drop(conn);
    let Some((name, attach_path, attach_state)) = row else { bail!("storage-pool-not-found") };
    storage_pools::can_detach(&attach_state, dependents.max(0) as usize).map_err(anyhow::Error::msg)?;
    // The data root is deliberately not sent: this process sees /data inside a
    // container, which does not exist on the host running the agent.
    let payload = json!({"attach_path":attach_path});
    let intent_id = uuid::Uuid::new_v4().to_string();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO storage_pool_intents(id,pool_id,operation,payload,state,requested,requested_by) VALUES(?,?,'detach',?,'pending',?,?)",
        params![intent_id,pool_id,payload.to_string(),auth::now(),user.id]
    )?;
    audit_tx(&tx, Some(user.id.as_str()), "storage-pool-detach", &name, json!({"attach_path":attach_path}))?;
    tx.commit()?;
    Ok(json!({"v":1,"intent":intent_id}))
}

/// Pools that can currently accept a new team folder.
///
/// Only a visible attachment qualifies. Offering a pool that the containers
/// cannot see would create a folder whose directory the API cannot reach.
pub fn storage_pool_placements(config: &Config) -> Result<Vec<Value>> {
    let conn = db::open(&config.db)?;
    let mut stmt=conn.prepare("SELECT id,name,attach_path,attach_state,state,usable_bytes FROM storage_pools WHERE attach_state='visible' AND state IN ('active','degraded') ORDER BY name")?;
    let rows = stmt.query_map([], |r| {
        Ok(json!({
            "id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"attach_path":r.get::<_,String>(2)?,
            "attach_state":r.get::<_,String>(3)?,"state":r.get::<_,String>(4)?,"usable_bytes":r.get::<_,i64>(5)?
        }))
    })?;
    Ok(rows.filter_map(std::result::Result::ok).collect())
}
pub fn disk_snapshot(config: &Config) -> Result<Value> {
    let filesystems = mounted_filesystems(config);
    let raid = raid_arrays();
    let smart = smart_reports(config)?;
    let smart_alerts = smart_alerts(config)?;
    let mut data_device = Value::Null;
    let root = config.root.to_string_lossy();
    let mut best = 0usize;
    for row in &filesystems {
        if let Some(mount) = row["mount"].as_str() {
            if (root == mount || root.starts_with(&(mount.trim_end_matches('/').to_owned() + "/")))
                && mount.len() >= best
            {
                best = mount.len();
                data_device = row["device"].clone()
            }
        }
    }
    let data_device_str = data_device.as_str().unwrap_or("");
    let chain = data_device_chain(data_device_str);
    let host = host_storage_observation(config);
    let smart_capability = storage_health::smart_capability(host.as_ref(), &chain);
    let data_fs = filesystems.iter().find(|v| v.get("device").and_then(Value::as_str) == data_device.as_str());
    let filesystem = data_fs.and_then(|v| v.get("filesystem")).and_then(Value::as_str).unwrap_or("unknown");
    let backend = storage_health::backend_profile(filesystem, data_device_str, &chain, &raid, &smart_capability);
    let history = storage_health_history(config);
    let trend = storage_health::history_trend(&history, data_device_str, &chain);
    let integrity = metadata_integrity(config);
    let mut health_reasons = trend.clone();
    if integrity.get("status").and_then(Value::as_str) == Some("critical") {
        health_reasons.push(json!({"code":"metadata-integrity-failed","severity":"critical"}))
    }
    let host_age =
        host.as_ref().and_then(|v| v.get("observed")).and_then(Value::as_i64).map(|t| (auth::now() - t).max(0));
    let stale =
        std::env::var("NAS_STORAGE_COLLECTOR_STALE").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(30 * 60);
    let health = storage_health::overall_health(
        data_fs,
        &raid,
        &smart_alerts,
        &chain,
        &smart_capability,
        host_age,
        stale,
        &health_reasons,
    );
    let collector=host.as_ref().map(|v|json!({"observed":v.get("observed").cloned().unwrap_or(Value::Null),"age":host_age,"tools":v.get("tools").cloned().unwrap_or_else(||json!({}))})).unwrap_or_else(||json!({"observed":null,"age":null,"tools":{}}));
    Ok(
        json!({"v":1,"disks":block_devices(),"filesystems":filesystems,"raid":raid,"smart":smart,"smart_alerts":smart_alerts,"data_root":root,"data_device":data_device,"data_device_chain":chain,"backend":backend,"health":health,"health_history":compact_health_history(&history,data_device_str,&chain),"trend":trend,"integrity":integrity,"collector":collector,"smart_ingest":feature_enabled(config,"smart_ingest")?}),
    )
}
fn resource_snapshot_uncached(config: &Config) -> Result<Value> {
    let load = fs::read_to_string("/proc/loadavg").ok().and_then(|s| {
        let v = s
            .split_whitespace()
            .take(3)
            .filter_map(|x| x.parse::<f64>().ok())
            .map(|v| (v * 100.0).round() / 100.0)
            .collect::<Vec<_>>();
        (v.len() == 3).then_some(v)
    });
    let mut mem = HashMap::new();
    if let Ok(text) = fs::read_to_string("/proc/meminfo") {
        for line in text.lines() {
            let mut p = line.split_whitespace();
            if let (Some(name), Some(value)) = (p.next(), p.next()) {
                if let Ok(v) = value.parse::<u64>() {
                    mem.insert(name.trim_end_matches(':').to_owned(), v * 1024);
                }
            }
        }
    }
    let memory = mem.get("MemTotal").map(|total| {
        let avail = *mem.get("MemAvailable").unwrap_or(&0);
        json!({"total":total,"available":avail,"used":total.saturating_sub(avail)})
    });
    let uptime = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .map(|v| v as i64);
    let disk = files::storage_summary(
        config,
        &sessionless_user(
            config,
            &db::open(&config.db)?.query_row(
                "SELECT id FROM users WHERE role='admin' ORDER BY created LIMIT 1",
                [],
                |r| r.get::<_, String>(0),
            )?,
        )?,
        "home",
    )
    .ok();
    let storage = disk
        .map(|d| {
            let total = d["physical_total"].as_u64().unwrap_or(0);
            let used = d["physical_used"].as_u64().unwrap_or(0);
            let free = d["physical_free"].as_u64().unwrap_or(0);
            let percent = if total > 0 { ((used as f64 / total as f64) * 1000.0).round() / 10.0 } else { 0.0 };
            vec![json!({"path":"/","total":total,"used":used,"free":free,"percent":percent,"warning":percent>=90.0})]
        })
        .unwrap_or_default();
    let disks = disk_snapshot(config).ok();
    let storage_health = disks.as_ref().and_then(|v| v.get("health")).cloned().unwrap_or(Value::Null);
    Ok(
        json!({"v":1,"storage":storage,"load":load,"memory":memory,"uptime":uptime,"cpu_count":std::thread::available_parallelism().map(|n|n.get()).unwrap_or(1),"smart_alerts":smart_alerts(config)?,"storage_health":storage_health,"performance":perf::snapshot(),"scheduler":scheduler::snapshot(),"shared_work_budget":scheduler::shared_snapshot(config),"core_jobs":jobs::snapshot(config).unwrap_or_else(|_|json!({}))}),
    )
}
fn record_smart(config: &Config, device: &str, mut payload: Value) -> Result<()> {
    if !feature_enabled(config, "smart_ingest")? {
        bail!("feature-disabled")
    };
    if device.is_empty() || device.contains('/') {
        bail!("smart-observer-source-required")
    };
    let allowed = std::env::var("NAS_SMART_ALLOWLIST")
        .unwrap_or_default()
        .split(',')
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
        .collect::<BTreeSet<_>>();
    if !allowed.contains(device) {
        bail!("smart-device-not-allowlisted")
    };
    if let Some(map) = payload.as_object_mut() {
        map.insert("source_kind".into(), json!("host-collector"));
    }
    let conn = db::open(&config.db)?;
    conn.execute(
        "INSERT INTO smart_observations(device,observed,payload,source) VALUES(?,?,?,'smart-observer')",
        params![device, auth::now(), serde_json::to_string(&payload)?],
    )?;
    Ok(())
}

const OBSERVABILITY_MAX_BYTES: u64 = 1024 * 1024;
fn read_observability_file(path: &Path, now: i64) -> Result<Value> {
    let meta = fs::symlink_metadata(path).context("observability-unavailable")?;
    if !meta.file_type().is_file() || meta.len() == 0 || meta.len() > OBSERVABILITY_MAX_BYTES {
        bail!("observability-invalid")
    }
    let text = fs::read_to_string(path).context("observability-unavailable")?;
    let mut value: Value = serde_json::from_str(&text).context("observability-invalid")?;
    if value.get("v").and_then(Value::as_i64) != Some(1) || !value.is_object() {
        bail!("observability-invalid")
    }
    let observed = value.get("observed").and_then(Value::as_i64).context("observability-invalid")?;
    if observed < 0 || observed > now + 300 {
        bail!("observability-invalid")
    }
    let age = (now - observed).max(0);
    let stale_after = std::env::var("NAS_OBSERVABILITY_STALE")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|v| *v >= 60 && *v <= 86400)
        .unwrap_or(15 * 60);
    let object = value.as_object_mut().context("observability-invalid")?;
    object.insert("server_age".into(), json!(age));
    object.insert("stale".into(), json!(age > stale_after));
    Ok(value)
}
fn observability_snapshot(config: &Config) -> Result<Value> {
    read_observability_file(&config.root.join(".observability/current.json"), auth::now())
}

#[cfg(test)]
mod phase7_observability_tests {
    use super::*;
    #[test]
    fn observability_file_is_bounded_regular_and_fresh() {
        let root = std::env::temp_dir().join(format!("shnas-phase7-observability-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).expect("root");
        let current = root.join("current.json");
        let now = 2_000_000i64;
        fs::write(
            &current,
            serde_json::to_vec(&json!({"v":1,"observed":now-10,"status":"warning","alerts":[]})).unwrap(),
        )
        .expect("write");
        let value = read_observability_file(&current, now).expect("read");
        assert_eq!(value["server_age"], 10);
        assert_eq!(value["stale"], false);
        let link = root.join("link.json");
        std::os::unix::fs::symlink(&current, &link).expect("symlink");
        assert!(read_observability_file(&link, now).is_err(), "symlink must fail closed");
        fs::write(&current, vec![b'x'; (OBSERVABILITY_MAX_BYTES + 1) as usize]).expect("oversize");
        assert!(read_observability_file(&current, now).is_err(), "oversize must fail closed");
        fs::write(&current, serde_json::to_vec(&json!({"v":1,"observed":now+301})).unwrap()).expect("future");
        assert!(read_observability_file(&current, now).is_err(), "future timestamp must fail closed");
        let _ = fs::remove_dir_all(root);
    }
    #[test]
    fn restricted_sessions_can_only_reach_the_password_rotation_post() {
        assert!(!post_requires_file_access("/api/v2/me/password"));
        assert!(!post_requires_file_access("/api/v2/admin/users"));
        assert!(post_requires_file_access("/api/v2/me/profile"));
        assert!(post_requires_file_access("/api/v2/groups"));
    }
}

// A purged owner used to leave rows behind that no product surface could reach, and
// `metadata_integrity` reported only `PRAGMA quick_check`, so the database looked healthy
// while quota, trash and journal state for a nonexistent account stayed live. These tests
// pin both halves: that the scan sees such rows, and that the repair clears exactly them.
#[cfg(test)]
mod referential_integrity_tests {
    use super::*;
    use std::net::IpAddr;
    use std::sync::Arc;

    #[test]
    fn a_failed_attach_does_not_block_retrying_the_same_path() {
        // Observed in production: an attach refused by the agent left the pool in
        // attaching, and the occupied query counted that row, so every retry came
        // back as storage-pool-attach-occupied. The agent now reverts to failed and
        // the query ignores failed rows. This asserts the query itself.
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO storage_pools(id,name,level,device,filesystem,mount_point,state,usable_bytes,raw_bytes,created,attach_path,attach_state) VALUES('p1','tank','raid5','/dev/md0','ext4','/srv/x','active',1,1,0,'teams/tank','failed')",[]).unwrap();
        let taken:i64=conn.query_row(
            "SELECT count(*) FROM storage_pools WHERE attach_path=? AND id!=? AND attach_state NOT IN ('detached','failed')",
            params!["teams/tank","p2"],|r|r.get(0)).unwrap();
        assert_eq!(taken, 0, "a failed attach must not hold the path");

        // A pool actually serving the path must still block a second claim.
        conn.execute("UPDATE storage_pools SET attach_state='visible' WHERE id='p1'", []).unwrap();
        let taken:i64=conn.query_row(
            "SELECT count(*) FROM storage_pools WHERE attach_path=? AND id!=? AND attach_state NOT IN ('detached','failed')",
            params!["teams/tank","p2"],|r|r.get(0)).unwrap();
        assert_eq!(taken, 1, "a visible attach must hold the path");
    }
    #[test]
    fn the_deployed_intent_constraint_accepts_every_declared_operation() {
        // Two releases shipped an operation the schema rejected (attach in 66,
        // grow in 67). Both passed every unit test because the tests exercised
        // pure helpers and never inserted a row. This walks the declared list and
        // inserts each one, so adding an operation without widening the schema
        // fails here instead of in production.
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO storage_pools(id,name,level,device,filesystem,mount_point,state,usable_bytes,raw_bytes,created) VALUES('p1','tank','raid5','/dev/md0','ext4','/srv/x','active',1,1,0)",[]).unwrap();
        for (index, operation) in storage_pools::POOL_OPERATIONS.iter().enumerate() {
            conn.execute(
                "INSERT INTO storage_pool_intents(id,pool_id,operation,payload,state,requested) VALUES(?,'p1',?,'{}','pending',0)",
                params![format!("i{index}"),operation]
            ).unwrap_or_else(|e|panic!("schema rejects declared operation {operation}: {e}"));
        }
        let count: i64 = conn.query_row("SELECT count(*) FROM storage_pool_intents", [], |r| r.get(0)).unwrap();
        assert_eq!(count as usize, storage_pools::POOL_OPERATIONS.len());
        // And the reverse: an operation nobody declared must still be refused, or
        // the constraint would have stopped being a constraint.
        assert!(conn.execute(
            "INSERT INTO storage_pool_intents(id,pool_id,operation,payload,state,requested) VALUES('bad','p1','rm-rf','{}','pending',0)",[]
        ).is_err(),"an undeclared operation must be rejected");
    }
    #[test]
    fn attach_and_detach_intents_are_accepted_by_the_schema() {
        // The attach path was blocked by the intent operation CHECK, not by any
        // deliberate guard, and no unit test noticed because the pure helpers
        // never touch the database. This asserts the schema accepts the two
        // operations the API actually writes.
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO storage_pools(id,name,level,device,filesystem,mount_point,state,usable_bytes,raw_bytes,created) VALUES('p1','tank','raid5','/dev/md0','ext4','/srv/shnas-pools/tank','active',1,1,0)",[]).unwrap();
        for operation in ["attach", "detach"] {
            let id = format!("i-{operation}");
            conn.execute(
                "INSERT INTO storage_pool_intents(id,pool_id,operation,payload,state,requested) VALUES(?,'p1',?,'{}','pending',0)",
                params![id,operation]
            ).unwrap_or_else(|e|panic!("schema rejected {operation}: {e}"));
        }
        let count: i64 = conn
            .query_row("SELECT count(*) FROM storage_pool_intents WHERE operation IN ('attach','detach')", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(count, 2);
    }
    #[test]
    fn security_advisor_reports_degraded_pools_and_a_silent_agent() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        let now = auth::now();

        // No pools: the advisor must stay quiet. An appliance with a single disk
        // is a legitimate configuration, not a fault.
        let quiet = security_advisor(&config).unwrap();
        assert!(
            !finding_codes(&quiet).iter().any(|code| code.starts_with("storage-pool-")),
            "{:?}",
            finding_codes(&quiet)
        );

        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO storage_pools(id,name,level,device,filesystem,mount_point,state,usable_bytes,raw_bytes,created) VALUES('p1','tank','raid5','/dev/md0','ext4','/srv/shnas-pools/tank','active',200,300,?)",params![now]).unwrap();
        drop(conn);

        // An active pool is also silent.
        let healthy = security_advisor(&config).unwrap();
        assert!(
            !finding_codes(&healthy).iter().any(|code| code.starts_with("storage-pool-")),
            "{:?}",
            finding_codes(&healthy)
        );

        // Degraded is critical: the array still serves reads, so without this
        // finding nothing tells the operator that redundancy is gone.
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE storage_pools SET state='degraded' WHERE id='p1'", []).unwrap();
        drop(conn);
        let degraded = security_advisor(&config).unwrap();
        let codes = finding_codes(&degraded);
        assert!(codes.contains(&"storage-pool-degraded".to_owned()), "{codes:?}");
        assert_eq!(finding_severity(&degraded, "storage-pool-degraded").as_deref(), Some("critical"));
        assert!(!codes.contains(&"storage-pool-failed".to_owned()), "{codes:?}");

        // A failed pool is reported under its own code so the two states are
        // distinguishable in the UI.
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE storage_pools SET state='failed' WHERE id='p1'", []).unwrap();
        drop(conn);
        let failed = security_advisor(&config).unwrap();
        let codes = finding_codes(&failed);
        assert!(codes.contains(&"storage-pool-failed".to_owned()), "{codes:?}");
        assert!(!codes.contains(&"storage-pool-degraded".to_owned()), "{codes:?}");

        // A fresh intent is not yet a problem: the agent runs on a timer.
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE storage_pools SET state='active' WHERE id='p1'", []).unwrap();
        conn.execute("INSERT INTO storage_pool_intents(id,pool_id,operation,payload,state,requested) VALUES('i1','p1','scrub','{}','pending',?)",params![now-30]).unwrap();
        drop(conn);
        let fresh = security_advisor(&config).unwrap();
        assert!(
            !finding_codes(&fresh).contains(&"storage-pool-agent-not-running".to_owned()),
            "{:?}",
            finding_codes(&fresh)
        );

        // An intent nobody picked up for ten minutes means the host agent is not
        // running, which silently breaks every pool operation.
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE storage_pool_intents SET requested=? WHERE id='i1'", params![now - 1200]).unwrap();
        drop(conn);
        let stuck = security_advisor(&config).unwrap();
        let codes = finding_codes(&stuck);
        assert!(codes.contains(&"storage-pool-agent-not-running".to_owned()), "{codes:?}");
        assert_eq!(finding_severity(&stuck, "storage-pool-agent-not-running").as_deref(), Some("warning"));

        // A completed intent stops counting: only pending work indicates a dead agent.
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE storage_pool_intents SET state='succeeded' WHERE id='i1'", []).unwrap();
        drop(conn);
        let done = security_advisor(&config).unwrap();
        assert!(
            !finding_codes(&done).contains(&"storage-pool-agent-not-running".to_owned()),
            "{:?}",
            finding_codes(&done)
        );
    }

    #[test]
    fn security_advisor_reports_failing_and_stale_backups() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        std::fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        let now = auth::now();

        // No schedules at all: silence, because an appliance with no backup
        // configured yet should not be told its backups are broken.
        let quiet = security_advisor(&config).unwrap();
        assert!(
            !finding_codes(&quiet).iter().any(|code| code.starts_with("backup-") || code == "no-successful-backup")
        );

        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,last_run,last_state,next_run,created) VALUES('sched-1','home','file:///tmp/does-not-matter',3600,3,1,?,'failed',?,?)",params![now-3600,now,now-7200]).unwrap();
        drop(conn);

        // An enabled schedule that has never succeeded is a critical gap.
        let never = security_advisor(&config).unwrap();
        let codes = finding_codes(&never);
        assert!(codes.contains(&"backup-schedules-failing".to_owned()), "{codes:?}");
        assert!(codes.contains(&"no-successful-backup".to_owned()), "{codes:?}");

        // A recent success clears both, so the check cannot fire on a healthy appliance.
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE backup_schedules SET last_state='succeeded' WHERE id='sched-1'", []).unwrap();
        conn.execute("INSERT INTO backup_runs(id,schedule_id,scope,target,state,started,finished) VALUES('run-1','sched-1','home','file:///tmp/does-not-matter','succeeded',?,?)",params![now-600,now-500]).unwrap();
        drop(conn);
        let healthy = security_advisor(&config).unwrap();
        let codes = finding_codes(&healthy);
        assert!(!codes.contains(&"backup-schedules-failing".to_owned()), "{codes:?}");
        assert!(!codes.contains(&"no-successful-backup".to_owned()), "{codes:?}");
        assert!(!codes.contains(&"backup-stale".to_owned()), "{codes:?}");

        // Age drives severity: a few days is a warning, over a week is critical.
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE backup_runs SET finished=? WHERE id='run-1'", params![now - 3 * 86400]).unwrap();
        drop(conn);
        let warn = security_advisor(&config).unwrap();
        assert_eq!(finding_severity(&warn, "backup-stale").as_deref(), Some("warning"));

        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE backup_runs SET finished=? WHERE id='run-1'", params![now - 9 * 86400]).unwrap();
        drop(conn);
        let crit = security_advisor(&config).unwrap();
        assert_eq!(finding_severity(&crit, "backup-stale").as_deref(), Some("critical"));

        // A disabled schedule must not be reported: the operator turned it off deliberately.
        // last_state stays 'failed' here on purpose, so only the enabled filter can
        // suppress the finding.
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE backup_schedules SET enabled=0,last_state='failed' WHERE id='sched-1'", []).unwrap();
        drop(conn);
        let off = security_advisor(&config).unwrap();
        let codes = finding_codes(&off);
        assert!(!codes.contains(&"backup-stale".to_owned()), "{codes:?}");
        assert!(!codes.contains(&"backup-schedules-failing".to_owned()), "{codes:?}");
    }

    #[test]
    fn security_advisor_asks_for_a_recovery_kit_that_covers_every_backup() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        std::fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        let now = auth::now();
        let kit = || {
            finding_codes(&security_advisor(&config).unwrap())
                .into_iter()
                .filter(|code| code.starts_with("recovery-kit-"))
                .collect::<Vec<_>>()
        };
        let plan = |id: &str, scope: &str, target: &str| {
            db::open(&config.db).unwrap().execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,last_state,next_run,created) VALUES(?,?,?,3600,3,1,'succeeded',?,?)",params![id,scope,target,now,now]).unwrap();
        };
        let note = root.join(".shnas-recovery-kit.json");
        // The value scripts/recovery_kit.py writes for this location and this secret.
        let covers = json!({"v":1,"created":now,"locations":["ae450e055d8f58c66d4b860b816b8f3f940d667471e2a136c96d37a08dcaa80e"]});

        plan("part", "home", "rclone://drive/part");
        assert!(kit().is_empty(), "a backup without the accounts cannot bring a NAS back");
        plan("whole", "system", "rclone://drive/my nas");
        assert_eq!(kit(), ["recovery-kit-missing"]);
        std::fs::write(&note, "not json").unwrap();
        assert_eq!(kit(), ["recovery-kit-missing"]);
        std::fs::write(&note, covers.to_string()).unwrap();
        assert!(kit().is_empty());
        plan("second", "system", "rclone://other/nas");
        assert_eq!(kit(), ["recovery-kit-outdated"]);
        db::open(&config.db).unwrap().execute("UPDATE backup_schedules SET enabled=0 WHERE id='second'", []).unwrap();
        assert!(kit().is_empty(), "a location that is switched off is not asked for");
        // Connected in the web page: a kit counts only if it has the sign-in, and the current one.
        let target = "rclone://c-0123456789/nas";
        let mark = |text: &str| hex::encode(security::hmac_sha256(&config.secret, text.as_bytes()));
        let write = |marks: Vec<String>| {
            let locations = [vec![covers["locations"][0].as_str().unwrap().to_owned()], marks].concat();
            std::fs::write(&note, json!({"v":1,"created":now,"locations":locations}).to_string()).unwrap()
        };
        let folder = root.join(".shnas-rclone/connections");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("c-0123456789.json"), r#"{"name":"c-0123456789","updated":77}"#).unwrap();
        plan("web", "system", target);
        write(vec![mark(&format!("shnas/recovery-kit/v1\0{target}"))]);
        assert_eq!(kit(), ["recovery-kit-outdated"], "older kits lack the sign-in");
        write(vec![mark(&format!("shnas/recovery-kit/v2\0{target}\x0077"))]);
        assert!(kit().is_empty());
        std::fs::write(folder.join("c-0123456789.json"), r#"{"name":"c-0123456789","updated":78}"#).unwrap();
        assert_eq!(kit(), ["recovery-kit-outdated"], "the sign-in was replaced");
        db::open(&config.db).unwrap().execute("UPDATE backup_schedules SET enabled=0 WHERE id='web'", []).unwrap();
        std::fs::write(&note, covers.to_string()).unwrap();
        let mut other = test_config(&root);
        other.secret = Arc::new(b"a new secret".to_vec());
        assert!(
            finding_codes(&security_advisor(&other).unwrap()).contains(&"recovery-kit-outdated".to_owned()),
            "the kit holds the old secret"
        );
    }

    #[test]
    fn an_encrypted_pool_asks_for_a_recovery_kit_with_its_key() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        std::fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        let asks = || finding_codes(&security_advisor(&config).unwrap()).contains(&"recovery-kit-pool".to_owned());
        db::open(&config.db)
            .unwrap()
            .execute(
                "INSERT INTO storage_pools(id,name,level,state,created) VALUES('plain','plain','raid1','active',1)",
                [],
            )
            .unwrap();
        assert!(!asks());
        db::open(&config.db).unwrap().execute("INSERT INTO storage_pools(id,name,level,state,created,encrypted) VALUES('p1','safe','raid1','active',1,1)", []).unwrap();
        assert!(asks(), "also when no backup is set up");
        // The value scripts/recovery_kit.py writes for this pool and this secret.
        let mark = hex::encode(security::hmac_sha256(&config.secret, b"shnas/recovery-kit/pool/v1\0p1"));
        std::fs::write(
            root.join(".shnas-recovery-kit.json"),
            json!({"v":1,"created":1,"locations":[mark]}).to_string(),
        )
        .unwrap();
        assert!(!asks());
    }

    fn finding_codes(value: &Value) -> Vec<String> {
        value["findings"]
            .as_array()
            .map(|list| list.iter().filter_map(|item| item["code"].as_str().map(ToOwned::to_owned)).collect())
            .unwrap_or_default()
    }

    fn finding_severity(value: &Value, code: &str) -> Option<String> {
        value["findings"].as_array()?.iter().find(|item| item["code"] == code)?["severity"]
            .as_str()
            .map(ToOwned::to_owned)
    }

    fn test_config(root: &std::path::Path) -> Config {
        Config {
            root: root.to_path_buf(),
            db: root.join(".shnas.db"),
            static_root: root.join("web"),
            host: "127.0.0.1".parse::<IpAddr>().unwrap(),
            port: 0,
            secret: Arc::new(b"referential-integrity-test-secret".to_vec()),
            session_ttl: 3600,
            device_ttl: 86400,
            max_upload: 1024 * 1024,
            default_quota_admin: 0,
            default_quota_user: 0,
            total_quota_bytes: 0,
            trusted_proxies: Arc::new(Vec::new()),
            bootstrap_token: Arc::new(String::new()),
            totp_keyring: Arc::new(String::new()),
            totp_active_version: 1,
            password_max_age: 0,
            trash_ttl_days: 30,
            version_keep: 10,
            version_ttl_days: 90,
            shared_ttl_max: 86400,
            shared_ttl_default: 1800,
            upload_publish_attempts: 8,
            upload_public_base: Arc::new(String::new()),
            share_unlock_ttl: 1800,
            share_rate_limit: 5,
            share_failed_max_keys: 100,
            oidc: None,
            ldap: None,
        }
    }

    // Orphans cannot be inserted while the constraint is enforced, which is why they only
    // ever appear from a delete that bypassed the product. Turning enforcement off for the
    // insert reproduces that end state without pretending the constraint is absent.
    fn seed_orphans(config: &Config, owner: &str) -> i64 {
        let conn = db::open(&config.db).unwrap();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,'ghost','user','x',0,'active',1)",params![owner]).unwrap();
        conn.execute(
            "INSERT INTO trash(id,owner_id,scope,path,storage,size,created) VALUES('t1',?,'home','a.txt','t1.bin',4,1)",
            params![owner],
        )
        .unwrap();
        conn.execute("INSERT INTO user_usage(user_id,bytes,calculated) VALUES(?,4,1)", params![owner]).unwrap();
        conn.execute("DELETE FROM users WHERE id=?", params![owner]).unwrap();
        let orphans = conn
            .query_row("SELECT count(*) FROM (SELECT 1 FROM pragma_foreign_key_check)", [], |r| r.get::<_, i64>(0))
            .unwrap();
        drop(conn);
        orphans
    }

    #[test]
    fn integrity_scan_sees_orphans_that_quick_check_calls_healthy() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        let (clean, _) = referential_orphans(&conn).unwrap();
        assert_eq!(clean, 0, "a fresh database has no orphans");
        drop(conn);

        assert!(seed_orphans(&config, "ghost-owner") > 0, "the fixture must actually create orphans");
        let conn = db::open(&config.db).unwrap();
        let (found, tables) = referential_orphans(&conn).unwrap();
        drop(conn);
        assert!(found >= 2, "trash and user_usage rows must both be reported, got {found}");
        // The grouping is the operator-facing part: a bare count does not say what broke.
        let names: Vec<String> = tables.iter().filter_map(|t| t["table"].as_str().map(str::to_owned)).collect();
        assert!(names.iter().any(|t| t == "trash"), "grouped detail must name trash: {names:?}");
        assert!(names.iter().any(|t| t == "user_usage"), "grouped detail must name user_usage: {names:?}");

        // The point of the whole change: page-level integrity is silent about this.
        let integrity = metadata_integrity(&config);
        assert_eq!(integrity["sqlite_quick_check"], json!("ok"), "pages really are intact");
        assert_eq!(integrity["referential_orphans"], json!(found));
        assert_eq!(integrity["status"], json!("degraded"), "orphans must not read as healthy");
    }

    #[test]
    fn dry_run_reports_without_changing_anything_and_repair_clears_exactly_the_orphans() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();

        // A row that is still owned must survive both calls, so the repair is shown to be
        // scoped to broken references rather than to the tables it touches.
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('keeper','keeper','user','x',0,'active',1)",[]).unwrap();
        conn.execute("INSERT INTO trash(id,owner_id,scope,path,storage,size,created) VALUES('keep','keeper','home','k.txt','keep.bin',4,1)",[]).unwrap();
        drop(conn);
        seed_orphans(&config, "ghost-owner");

        let before_rows: i64 = {
            let conn = db::open(&config.db).unwrap();
            conn.query_row("SELECT count(*) FROM trash", [], |r| r.get(0)).unwrap()
        };
        let dry = repair_referential_orphans_report(&config, true).unwrap();
        assert_eq!(dry["dry_run"], json!(true));
        assert!(dry["orphans_before"].as_i64().unwrap() > 0);
        assert_eq!(dry["orphans_after"], json!(0), "a dry run still measures the outcome");
        let after_dry: i64 = {
            let conn = db::open(&config.db).unwrap();
            conn.query_row("SELECT count(*) FROM trash", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(after_dry, before_rows, "dry run must roll back every statement");
        {
            let conn = db::open(&config.db).unwrap();
            let (still, _) = referential_orphans(&conn).unwrap();
            assert!(still > 0, "dry run must leave the damage in place");
        }

        let done = repair_referential_orphans_report(&config, false).unwrap();
        assert_eq!(done["dry_run"], json!(false));
        assert_eq!(done["orphans_after"], json!(0));
        assert_eq!(done["removed"], dry["removed"], "the dry run must predict the real repair exactly");

        let conn = db::open(&config.db).unwrap();
        let (remaining, _) = referential_orphans(&conn).unwrap();
        assert_eq!(remaining, 0, "repair must leave no orphans");
        let kept: i64 = conn.query_row("SELECT count(*) FROM trash WHERE id='keep'", [], |r| r.get(0)).unwrap();
        assert_eq!(kept, 1, "an owned row must not be collateral damage");
        let ghost: i64 =
            conn.query_row("SELECT count(*) FROM trash WHERE owner_id='ghost-owner'", [], |r| r.get(0)).unwrap();
        assert_eq!(ghost, 0, "the orphaned row must be gone");
        // Repairing a clean database must be a no-op rather than an error.
        drop(conn);
        let again = repair_referential_orphans_report(&config, false).unwrap();
        assert_eq!(again["orphans_before"], json!(0));
        assert_eq!(again["removed"], json!(0));
    }

    // The kernel's ioerr_cnt is cumulative, so a lifetime count says nothing about the
    // disk's condition now. Reporting it as critical held this appliance at "critical"
    // indefinitely on a healthy disk, which makes the health light useless. These pin the
    // distinction: a rising counter is an alarm, a static lifetime count is information.
    fn record_observation(config: &Config, device: &str, observed: i64, io_errors: i64) {
        let conn = db::open(&config.db).unwrap();
        conn.execute(
            "INSERT INTO smart_observations(device,observed,payload,source) VALUES(?,?,?,'smart-observer')",
            params![
                device,
                observed,
                serde_json::to_string(
                    &json!({"source_kind":"kernel-counters","io_errors":io_errors,"health":"PASSED"})
                )
                .unwrap()
            ],
        )
        .unwrap();
    }

    #[test]
    fn a_static_lifetime_io_error_count_is_not_critical_but_a_rising_one_is() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();

        // One sample only: nothing to compare against, so it cannot be called an alarm.
        record_observation(&config, "sdz", 1_000, 57);
        let first = smart_alerts(&config).unwrap();
        let codes = |alerts: &[Value]| -> Vec<String> {
            alerts
                .iter()
                .filter_map(|a| a["reasons"].as_array().cloned())
                .flatten()
                .filter_map(|r| r["code"].as_str().map(str::to_owned))
                .collect()
        };
        let mut seen = codes(&first);
        seen.retain(|c| c.starts_with("device-io-errors"));
        assert_eq!(
            seen,
            vec!["device-io-errors-lifetime".to_owned()],
            "a single lifetime reading must be informational"
        );
        let severity = first
            .iter()
            .filter_map(|a| a["reasons"].as_array().cloned())
            .flatten()
            .find(|r| r["code"] == "device-io-errors-lifetime")
            .map(|r| r["severity"].clone());
        assert_eq!(severity, Some(json!("unknown")), "unknown, not critical: a lifetime count is not a live fault");

        // A second sample at the same value is a flat trend: still not an alarm.
        record_observation(&config, "sdz", 2_000, 57);
        let flat = codes(&smart_alerts(&config).unwrap());
        assert!(
            !flat.iter().any(|c| c.starts_with("device-io-errors")),
            "an unchanged counter must raise nothing: {flat:?}"
        );

        // A rise is a real event and must be critical.
        record_observation(&config, "sdz", 3_000, 58);
        let rising = smart_alerts(&config).unwrap();
        let reason = rising
            .iter()
            .filter_map(|a| a["reasons"].as_array().cloned())
            .flatten()
            .find(|r| r["code"] == "device-io-errors-rising")
            .expect("a rising counter must alert");
        assert_eq!(reason["severity"], json!("critical"));
        assert_eq!(reason["previous"], json!(57));
        assert_eq!(reason["value"], json!(58));
    }

    // Password recovery must not become a way to take over an account, so these tests pin
    // the properties that make it safe rather than only the happy path.
    fn seed_reset_user(config: &Config, id: &str, username: &str) {
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,'user',?,0,'active',1)",
            params![id,username,security::password_hash("OldPassw0rd!")]).unwrap();
    }

    fn admin_session(id: &str) -> auth::SessionUser {
        auth::SessionUser {
            id: id.into(),
            username: "root-admin".into(),
            role: "admin".into(),
            state: "active".into(),
            quota_bytes: 0,
            must_change_password: false,
            session_epoch: 0,
            guest: false,
            created: 1,
            password_changed: 0,
            privacy_mode: false,
            display_name: String::new(),
            email: String::new(),
            timezone: String::new(),
            locale: String::new(),
            csrf: String::new(),
            sid: String::new(),
            restricted: false,
            device_id: String::new(),
        }
    }

    #[test]
    fn reset_request_for_unknown_user_is_indistinguishable_from_a_real_one() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        seed_reset_user(&config, "u-known", "known");
        let remote: IpAddr = "203.0.113.7".parse().unwrap();
        // Both calls succeed: an error for the unknown name would make this an
        // account-existence oracle.
        request_password_reset(&config, "known", "lost my phone", remote).unwrap();
        request_password_reset(&config, "no-such-user", "", remote).unwrap();
        let conn = db::open(&config.db).unwrap();
        let rows: i64 = conn.query_row("SELECT count(*) FROM password_reset_requests", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 1, "only the real account may produce a stored request");
    }

    #[test]
    fn approval_issues_a_one_time_token_that_is_never_stored_in_the_clear() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        seed_reset_user(&config, "u-1", "alice");
        seed_reset_user(&config, "admin-1", "root-admin");
        let remote: IpAddr = "203.0.113.8".parse().unwrap();
        request_password_reset(&config, "alice", "", remote).unwrap();
        let id: String = {
            let conn = db::open(&config.db).unwrap();
            conn.query_row("SELECT id FROM password_reset_requests", [], |r| r.get(0)).unwrap()
        };
        let decision = decide_password_reset(&config, &admin_session("admin-1"), &id, true).unwrap();
        let token = decision["token"].as_str().unwrap().to_owned();
        assert!(token.len() >= 32, "token must not be guessable");
        let stored: String = {
            let conn = db::open(&config.db).unwrap();
            conn.query_row("SELECT token_verifier FROM password_reset_requests WHERE id=?", params![id], |r| r.get(0))
                .unwrap()
        };
        assert_ne!(stored, token, "a database copy must not yield the token");
        assert!(!stored.contains(&token), "the verifier must not embed the token");
        assert!(security::verify_password(&token, &stored), "the issued token must verify against what was stored");
        // Approving on suspicion of compromise has to invalidate the old credentials at
        // once, otherwise an attacker's live session survives the reset.
        let epoch: i64 = {
            let conn = db::open(&config.db).unwrap();
            conn.query_row("SELECT session_epoch FROM users WHERE id='u-1'", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(epoch, 1, "approval must bump the session epoch");
    }

    #[test]
    fn redeeming_sets_the_password_once_and_cannot_be_replayed() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        seed_reset_user(&config, "u-2", "bob");
        seed_reset_user(&config, "admin-2", "root-admin");
        let remote: IpAddr = "203.0.113.9".parse().unwrap();
        request_password_reset(&config, "bob", "", remote).unwrap();
        let id: String = {
            let conn = db::open(&config.db).unwrap();
            conn.query_row("SELECT id FROM password_reset_requests", [], |r| r.get(0)).unwrap()
        };
        let token = decide_password_reset(&config, &admin_session("admin-2"), &id, true).unwrap()["token"]
            .as_str()
            .unwrap()
            .to_owned();
        redeem_password_reset(&config, "bob", &token, "BrandNewPass9!", remote).unwrap();
        let (verifier, state): (String, String) = {
            let conn = db::open(&config.db).unwrap();
            conn.query_row("SELECT u.password_verifier,r.state FROM users u JOIN password_reset_requests r ON r.user_id=u.id WHERE u.id='u-2'",[],
                |r|Ok((r.get(0)?,r.get(1)?))).unwrap()
        };
        assert!(security::verify_password("BrandNewPass9!", &verifier), "the user's new password must be in effect");
        assert!(!security::verify_password("OldPassw0rd!", &verifier), "the old password must stop working");
        assert_eq!(state, "consumed", "the request is kept for the audit trail, not deleted");
        // Replaying the same token is what an attacker attempts after observing it once.
        assert!(
            redeem_password_reset(&config, "bob", &token, "YetAnotherPass1!", remote).is_err(),
            "a consumed token must not work twice"
        );
    }

    #[test]
    fn an_expired_or_wrong_token_is_refused_and_leaves_the_password_alone() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        seed_reset_user(&config, "u-3", "carol");
        seed_reset_user(&config, "admin-3", "root-admin");
        let remote: IpAddr = "203.0.113.10".parse().unwrap();
        request_password_reset(&config, "carol", "", remote).unwrap();
        let id: String = {
            let conn = db::open(&config.db).unwrap();
            conn.query_row("SELECT id FROM password_reset_requests", [], |r| r.get(0)).unwrap()
        };
        let token = decide_password_reset(&config, &admin_session("admin-3"), &id, true).unwrap()["token"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(
            redeem_password_reset(&config, "carol", "not-the-token", "WrongTokenPass1!", remote).is_err(),
            "a wrong token must be refused"
        );
        // Expire it in place rather than sleeping: the check reads the stored deadline.
        {
            let conn = db::open(&config.db).unwrap();
            conn.execute("UPDATE password_reset_requests SET token_expires=1 WHERE id=?", params![id]).unwrap();
        }
        assert!(
            redeem_password_reset(&config, "carol", &token, "ExpiredPass1!", remote).is_err(),
            "an expired token must be refused"
        );
        let verifier: String = {
            let conn = db::open(&config.db).unwrap();
            conn.query_row("SELECT password_verifier FROM users WHERE id='u-3'", [], |r| r.get(0)).unwrap()
        };
        assert!(
            security::verify_password("OldPassw0rd!", &verifier),
            "a refused redemption must not touch the password"
        );
    }

    #[test]
    fn rejecting_closes_the_request_without_issuing_anything() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        seed_reset_user(&config, "u-4", "dave");
        seed_reset_user(&config, "admin-4", "root-admin");
        let remote: IpAddr = "203.0.113.11".parse().unwrap();
        request_password_reset(&config, "dave", "", remote).unwrap();
        let id: String = {
            let conn = db::open(&config.db).unwrap();
            conn.query_row("SELECT id FROM password_reset_requests", [], |r| r.get(0)).unwrap()
        };
        let decision = decide_password_reset(&config, &admin_session("admin-4"), &id, false).unwrap();
        assert_eq!(decision["state"], json!("rejected"));
        assert!(decision.get("token").is_none(), "a rejection must not issue a token");
        assert!(
            decide_password_reset(&config, &admin_session("admin-4"), &id, true).is_err(),
            "a decided request cannot be decided again"
        );
        // A rejection must not leave the account permanently unable to ask again.
        request_password_reset(&config, "dave", "second try", remote).unwrap();
        let pending: i64 = {
            let conn = db::open(&config.db).unwrap();
            conn.query_row("SELECT count(*) FROM password_reset_requests WHERE state='pending'", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(pending, 1, "a rejected user may request again");
    }

    #[test]
    fn only_one_live_request_exists_per_user() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        seed_reset_user(&config, "u-5", "erin");
        let remote: IpAddr = "203.0.113.12".parse().unwrap();
        request_password_reset(&config, "erin", "first", remote).unwrap();
        // Asking twice is a no-op, not a second live path into the account.
        request_password_reset(&config, "erin", "second", remote).unwrap();
        let conn = db::open(&config.db).unwrap();
        let live: i64 = conn
            .query_row("SELECT count(*) FROM password_reset_requests WHERE state IN ('pending','approved')", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(live, 1, "a second request must not open a second recovery path");
        let reason: String = conn.query_row("SELECT reason FROM password_reset_requests", [], |r| r.get(0)).unwrap();
        assert_eq!(reason, "first", "the original request is kept, not overwritten");
    }

    #[test]
    fn media_integrity_counters_stay_critical_on_their_first_sample() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        // Relaxing ioerr_cnt must not relax the counters that really do indicate damage:
        // a pending or uncorrectable sector is actionable on the very first reading.
        let conn = db::open(&config.db).unwrap();
        conn.execute(
            "INSERT INTO smart_observations(device,observed,payload,source) VALUES('sdy',1000,?,'smart-observer')",
            params![
                serde_json::to_string(
                    &json!({"source_kind":"smartctl","health":"PASSED","pending_sectors":1,"media_errors":2})
                )
                .unwrap()
            ],
        )
        .unwrap();
        drop(conn);
        let codes: Vec<String> = smart_alerts(&config)
            .unwrap()
            .iter()
            .filter_map(|a| a["reasons"].as_array().cloned())
            .flatten()
            .filter_map(|r| r["code"].as_str().map(str::to_owned))
            .collect();
        assert!(codes.contains(&"smart-pending".to_owned()), "pending sectors must still alarm immediately: {codes:?}");
        assert!(
            codes.contains(&"smart-media-errors".to_owned()),
            "media errors must still alarm immediately: {codes:?}"
        );
    }

    // Two independent series report the same counter: rows in `smart_observations` and the
    // host collector's `history.jsonl`. `smart_reports` shows whichever is newer, so a trend
    // must be computed inside one series. Mixing them produced a false critical on this
    // appliance -- a stale database row of 26 against a host reading of 57, while every one
    // of the 1008 host samples was a flat 57.
    fn write_host_series(root: &std::path::Path, samples: &[(i64, i64)]) {
        let dir = root.join(".storage-health");
        fs::create_dir_all(&dir).unwrap();
        let mut history = String::new();
        for (observed, io_errors) in samples {
            history.push_str(
                &serde_json::to_string(&json!({"v":1,"observed":observed,
                "devices":[{"name":"sdx","io_errors":io_errors,"source_kind":"kernel-counters"}],
                "filesystems":[]}))
                .unwrap(),
            );
            history.push('\n');
        }
        fs::write(dir.join("history.jsonl"), history).unwrap();
        let (observed, io_errors) = *samples.last().unwrap();
        fs::write(
            dir.join("host-observation.json"),
            serde_json::to_vec(&json!({"v":1,"observed":observed,
            "collector":"test","devices":[{"name":"sdx","io_errors":io_errors,"source_kind":"kernel-counters"}],
            "filesystems":[]}))
            .unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn a_flat_host_counter_is_not_an_alarm_even_when_an_older_database_row_is_lower() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();

        // The database series ends lower than the host series, which is exactly the shape
        // that produced the false alarm: 26 in the database, 57 from the host.
        record_observation(&config, "sdx", 1_000, 9);
        record_observation(&config, "sdx", 2_000, 26);
        write_host_series(&root, &[(3_000, 57), (4_000, 57), (5_000, 57)]);

        let alerts = smart_alerts(&config).unwrap();
        let codes: Vec<String> = alerts
            .iter()
            .filter_map(|a| a["reasons"].as_array().cloned())
            .flatten()
            .filter_map(|r| r["code"].as_str().map(str::to_owned))
            .collect();
        assert!(
            !codes.iter().any(|c| c == "device-io-errors-rising"),
            "a flat host counter must not be called rising just because an older database row is lower: {codes:?}"
        );

        // A genuine rise within the host series must still be caught.
        write_host_series(&root, &[(3_000, 57), (4_000, 57), (6_000, 58)]);
        let rising = smart_alerts(&config).unwrap();
        let reason = rising
            .iter()
            .filter_map(|a| a["reasons"].as_array().cloned())
            .flatten()
            .find(|r| r["code"] == "device-io-errors-rising")
            .expect("a rise inside the host series must alert");
        assert_eq!(reason["previous"], json!(57));
        assert_eq!(reason["value"], json!(58));
    }
}

fn security_advisor(config: &Config) -> Result<Value> {
    let now = auth::now();
    let conn = db::open_readonly(&config.db)?;
    let users = {
        let mut s = conn.prepare("SELECT id,username,role,state,guest,password_changed,last_seen FROM users")?;
        s.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)? != 0,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
            ))
        })?
        .filter_map(Result::ok)
        .collect::<Vec<_>>()
    };
    let totp = {
        let mut s = conn.prepare("SELECT user_id FROM security_credentials WHERE totp_secret IS NOT NULL")?;
        s.query_map([], |r| r.get::<_, String>(0))?.filter_map(Result::ok).collect::<BTreeSet<_>>()
    };
    let weak: i64 =
        conn.query_row("SELECT count(*) FROM users WHERE state='password_change_required'", [], |r| r.get(0))?;
    let dav: i64 = conn.query_row("SELECT count(*) FROM dav_passwords WHERE revoked=0", [], |r| r.get(0))?;
    let stale: i64 =
        conn.query_row("SELECT count(*) FROM shares WHERE revoked=0 AND expires=0 AND upload_only=0", [], |r| {
            r.get(0)
        })?;
    let open: i64 = conn.query_row(
        "SELECT count(*) FROM shares WHERE revoked=0 AND password_verifier IS NULL AND (expires=0 OR expires>?)",
        params![now],
        |r| r.get(0),
    )?;
    let failing_backups: i64 = conn.query_row(
        "SELECT count(*) FROM backup_schedules WHERE deleted=0 AND enabled=1 AND last_state='failed'",
        [],
        |r| r.get(0),
    )?;
    let last_backup_ok: i64 = conn
        .query_row("SELECT COALESCE(MAX(finished),0) FROM backup_runs WHERE state='succeeded'", [], |r| r.get(0))
        .unwrap_or(0);
    let enabled_backups: i64 =
        conn.query_row("SELECT count(*) FROM backup_schedules WHERE deleted=0 AND enabled=1", [], |r| r.get(0))?;
    // Only a location with a copy of the accounts can bring a NAS back.
    let whole = {
        let mut s = conn
            .prepare("SELECT DISTINCT target FROM backup_schedules WHERE deleted=0 AND enabled=1 AND scope='system'")?;
        s.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    drop(conn);
    let mut findings = Vec::new();
    let mut add = |code: &str, severity: &str, detail: Value| {
        findings.push(json!({"code":code,"severity":severity,"detail":detail}))
    };
    if weak > 0 {
        add("default-password", "critical", json!({"accounts":weak}))
    };
    let admins = users.iter().filter(|u| u.2 == "admin" && u.3 != "retired").collect::<Vec<_>>();
    let humans = users.iter().filter(|u| !u.4).count();
    let no_totp = admins.iter().filter(|u| !totp.contains(&u.0)).map(|u| u.1.clone()).collect::<Vec<_>>();
    if !no_totp.is_empty() {
        add(
            "admin-without-2fa",
            "warning",
            json!({"accounts":no_totp.iter().take(10).collect::<Vec<_>>(),"count":no_totp.len()}),
        )
    };
    let idle = admins.iter().filter(|u| u.6 > 0 && u.6 < now - 90 * 86400).map(|u| u.1.clone()).collect::<Vec<_>>();
    if !idle.is_empty() {
        add("idle-admin", "warning", json!({"accounts":idle,"days":90}))
    };
    let active_admins = admins.iter().filter(|u| u.3 == "active").count();
    if humans > 2 && active_admins > std::cmp::max(1, humans / 2) {
        add("too-many-admins", "warning", json!({"admins":active_admins,"users":humans}))
    };
    if guest_enabled(config)? {
        add("guest-enabled", "notice", json!({}))
    };
    let kept = retention::policy(config)?;
    if !kept.automatic || kept.trash_days == 0 {
        add("trash-never-purged", "notice", json!({}))
    };
    if stale > 0 {
        add("shares-without-expiry", "notice", json!({"count":stale}))
    };
    if open > 0 {
        add("shares-without-password", "notice", json!({"count":open}))
    };
    if feature_enabled(config, "webdav")? && dav == 0 {
        add("webdav-without-credentials", "notice", json!({}))
    };
    if failing_backups > 0 {
        add("backup-schedules-failing", "critical", json!({"schedules":failing_backups}))
    };
    if enabled_backups > 0 {
        let age = if last_backup_ok > 0 { now.saturating_sub(last_backup_ok) } else { -1 };
        if age < 0 {
            add("no-successful-backup", "critical", json!({"schedules":enabled_backups}))
        } else if age > 7 * 86400 {
            add("backup-stale", "critical", json!({"days":age/86400}))
        } else if age > 2 * 86400 {
            add("backup-stale", "warning", json!({"days":age/86400}))
        }
    };
    {
        if let Some((code, detail)) = crate::recovery_kit::finding(config, &whole) {
            add(code, "warning", detail)
        }
        // Storage pool health. A degraded array still serves reads, so nothing
        // else in the product would tell the operator that redundancy is gone.
        let mut degraded = Vec::new();
        let mut failed = Vec::new();
        if let Ok(conn) = db::open(&config.db) {
            if let Ok(mut stmt) =
                conn.prepare("SELECT name,state FROM storage_pools WHERE state IN ('degraded','failed')")
            {
                if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
                    for (name, state) in rows.filter_map(std::result::Result::ok) {
                        if state == "failed" { failed.push(name) } else { degraded.push(name) }
                    }
                }
            }
            if let Ok(mut stmt) =
                conn.prepare("SELECT count(*) FROM storage_pool_intents WHERE state='pending' AND requested<?")
            {
                let cutoff = now - 600;
                if let Ok(stuck) = stmt.query_row(params![cutoff], |r| r.get::<_, i64>(0)) {
                    if stuck > 0 {
                        add("storage-pool-agent-not-running", "warning", json!({"pending":stuck}))
                    }
                }
            }
        }
        if !failed.is_empty() {
            add("storage-pool-failed", "critical", json!({"pools":failed}))
        }
        if !degraded.is_empty() {
            add("storage-pool-degraded", "critical", json!({"pools":degraded}))
        }
    }
    findings.sort_by_key(|v| {
        (
            match v["severity"].as_str().unwrap_or("") {
                "critical" => 0,
                "warning" => 1,
                "notice" => 2,
                _ => 3,
            },
            v["code"].as_str().unwrap_or("").to_owned(),
        )
    });
    let critical = findings.iter().filter(|v| v["severity"] == "critical").count();
    let warning = findings.iter().filter(|v| v["severity"] == "warning").count();
    let notice = findings.iter().filter(|v| v["severity"] == "notice").count();
    let score = (100i64 - critical as i64 * 25 - warning as i64 * 10 - notice as i64 * 3).max(0);
    Ok(
        json!({"v":1,"checked":now,"score":score,"counts":{"critical":critical,"warning":warning,"notice":notice},"findings":findings}),
    )
}

fn json_csv(rows: &[Value]) -> Response {
    let mut out = "id,actor_id,action,path,detail,created,actor_name\r\n".to_owned();
    for row in rows {
        let fields = ["id", "actor_id", "action", "path", "detail", "created", "actor_name"].map(|key| {
            let mut v = if row[key].is_null() {
                String::new()
            } else if let Some(s) = row[key].as_str() {
                s.to_owned()
            } else {
                row[key].to_string()
            };
            v = v.chars().map(|c| if (c as u32) < 32 { ' ' } else { c }).collect();
            if matches!(v.trim_start().chars().next(), Some('=' | '+' | '-' | '@')) {
                v.insert(0, '\'')
            };
            format!("\"{}\"", v.replace('"', "\"\""))
        });
        out.push_str(&fields.join(","));
        out.push_str("\r\n");
    }
    let mut response = Response::new(Body::from(out));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert("content-type", HeaderValue::from_static("text/csv; charset=utf-8"));
    response
        .headers_mut()
        .insert("content-disposition", HeaderValue::from_static("attachment; filename=\"audit.csv\""));
    auth::apply_common_headers(response.headers_mut());
    response
}

pub fn get(config: &Config, headers: &HeaderMap, path: &str, query: &HashMap<String, String>) -> Response {
    if path == "/api/v2/security/policy" {
        let mut v = password_policy(config);
        if let Some(o) = v.as_object_mut() {
            o.insert("guest_access".into(), json!(guest_enabled(config).unwrap_or(false)));
        }
        return auth::v2_ok(v);
    }
    let files_required = matches!(
        path,
        "/api/v2/search/policy"
            | "/api/v2/search/status"
            | "/api/v2/search"
            | "/api/v2/recent"
            | "/api/v2/tags"
            | "/api/v2/dashboard"
            | "/api/v2/files/duplicates"
            | "/api/v2/groups"
            | "/api/v2/directory"
            | "/api/v2/folders"
    );
    let user = match auth::authenticate(config, headers, false, files_required, path) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let result = (|| -> Result<Response> {
        match path {
            "/api/v2/security/status" => Ok(auth::v2_ok(security_status(config, &user)?)),
            "/api/v2/passkeys" => {
                let conn = db::open_readonly(&config.db)?;
                let mut stmt=conn.prepare("SELECT id,label,created,last_used FROM passkeys WHERE user_id=? AND revoked=0 ORDER BY created DESC,id DESC")?;
                let rows=stmt.query_map(params![user.id],|r|Ok(json!({"id":r.get::<_,String>(0)?,"label":r.get::<_,String>(1)?,"created":r.get::<_,i64>(2)?,"last_used":r.get::<_,i64>(3)?})))?.filter_map(Result::ok).collect::<Vec<_>>();
                Ok(auth::v2_ok(json!({"v":1,"passkeys":rows})))
            }
            "/api/v2/security/reauth/methods" => Ok(auth::v2_ok(crate::security_stepup::methods(config, &user)?)),
            "/api/v2/security/totp/pending" => Ok(auth::v2_ok(crate::security_stepup::totp_pending(config, &user)?)),
            "/api/v2/notifications/config" => {
                let conn = db::open(&config.db)?;
                let row=conn.query_row("SELECT enabled,destination_env,channel,email_to,smtp_host,smtp_port,smtp_security,smtp_from,smtp_username_env,smtp_password_env FROM notification_config WHERE user_id=?",params![user.id],|r|Ok((r.get::<_,i64>(0)?!=0,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,i64>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?,r.get::<_,String>(8)?,r.get::<_,String>(9)?))).optional()?;
                Ok(auth::v2_ok(match row {
                    Some(row) => {
                        notification_dto(row.0, &row.1, &row.2, &row.3, &row.4, row.5, &row.6, &row.7, &row.8, &row.9)
                    }
                    None => notification_dto(false, "", "webhook", "", "", 587, "starttls", "", "", ""),
                }))
            }
            "/api/v2/notifications/push/key" => {
                let vapid = crate::webpush::identity(&config.secret)?;
                Ok(auth::v2_ok(json!({"v":1,"configured":true,"public_key":crate::webpush::b64(&vapid.public_key())})))
            }
            "/api/v2/notifications/push/subscriptions" => {
                let conn = db::open_readonly(&config.db)?;
                let mut stmt=conn.prepare("SELECT id,user_agent,created,last_used FROM push_subscriptions WHERE user_id=? ORDER BY created DESC,id DESC")?;
                let rows=stmt.query_map(params![user.id],|r|Ok(json!({"id":r.get::<_,String>(0)?,"label":r.get::<_,String>(1)?,"created":r.get::<_,i64>(2)?,"last_used":r.get::<_,i64>(3)?})))?.filter_map(Result::ok).collect::<Vec<_>>();
                Ok(auth::v2_ok(json!({"v":1,"subscriptions":rows})))
            }
            "/api/v2/sessions" => {
                auth::reconcile_access_state(config, &user)?;
                let conn = db::open(&config.db)?;
                let now = auth::now();
                let mut stmt=conn.prepare("SELECT s.id,s.created,s.expires,s.revoked,s.device_id,d.label,d.last_seen,(s.id=? AND s.revoked=0) FROM sessions s LEFT JOIN devices d ON d.id=s.device_id AND d.user_id=s.user_id WHERE s.user_id=? AND s.revoked=0 AND s.expires>? AND s.epoch=? ORDER BY s.created DESC")?;
                let rows=stmt.query_map(params![user.sid,user.id,now,user.session_epoch],|r|Ok(json!({"id":r.get::<_,String>(0)?,"created":r.get::<_,i64>(1)?,"expires":r.get::<_,i64>(2)?,"revoked":r.get::<_,i64>(3)?,"device_id":r.get::<_,Option<String>>(4)?,"device_label":r.get::<_,Option<String>>(5)?,"device_last_seen":r.get::<_,Option<i64>>(6)?,"current":r.get::<_,i64>(7)?!=0})))?.filter_map(Result::ok).collect::<Vec<_>>();
                Ok(auth::v2_ok(json!({"sessions":rows})))
            }
            "/api/v2/devices" => {
                auth::reconcile_access_state(config, &user)?;
                let conn = db::open(&config.db)?;
                let now = auth::now();
                let cutoff = now.saturating_sub(config.device_ttl.max(86_400));
                let mut stmt=conn.prepare("SELECT d.id,d.label,d.created,d.last_seen,d.revoked,(d.id=? AND d.revoked=0),COUNT(s.id) FROM devices d LEFT JOIN sessions s ON s.device_id=d.id AND s.user_id=d.user_id AND s.revoked=0 AND s.expires>? AND s.epoch=? WHERE d.user_id=? AND d.revoked=0 AND d.last_seen>? GROUP BY d.id ORDER BY d.last_seen DESC,d.created DESC")?;
                let rows=stmt.query_map(params![user.device_id,now,user.session_epoch,user.id,cutoff],|r|Ok(json!({"id":r.get::<_,String>(0)?,"label":r.get::<_,String>(1)?,"created":r.get::<_,i64>(2)?,"last_seen":r.get::<_,i64>(3)?,"revoked":r.get::<_,i64>(4)?,"current":r.get::<_,i64>(5)?!=0,"session_count":r.get::<_,i64>(6)?})))?.filter_map(Result::ok).collect::<Vec<_>>();
                Ok(auth::v2_ok(json!({"devices":rows})))
            }
            "/api/v2/me/privacy" => Ok(auth::v2_ok(json!({"v":1,"enabled":user.privacy_mode}))),
            "/api/v2/me/network-drive" => {
                let conn = db::open_readonly(&config.db)?;
                Ok(auth::v2_ok(smb::status(&conn, config, &user)?))
            }
            "/api/v2/me/sftp" => {
                let conn = db::open_readonly(&config.db)?;
                Ok(auth::v2_ok(sftp::status(&conn, config, &user)?))
            }
            "/api/v2/me/dav-password" => {
                let conn = db::open_readonly(&config.db)?;
                let row=conn.query_row("SELECT created FROM dav_passwords WHERE owner_id=? AND revoked=0 ORDER BY created DESC LIMIT 1",params![user.id],|r|r.get::<_,i64>(0)).optional()?;
                Ok(auth::v2_ok(
                    json!({"v":1,"enabled":feature_enabled(config,"webdav")?,"pim":feature_enabled(config,"pim")?,"issued":row.is_some(),"created":row.unwrap_or(0),"username":user.username,"url":"/dav/","account_password":auth::password_alone_allowed(&conn,&user.id)?,"folders":crate::webdav::folders(&conn,&user)?}),
                ))
            }
            "/api/v2/shared/policy" => Ok(auth::v2_ok(
                json!({"v":1,"automatic":retention::policy(config)?.automatic,"ttl_max":config.shared_ttl_max,"ttl_default":if user.guest {config.shared_ttl_default} else {0},"guest_access":guest_enabled(config)?}),
            )),
            "/api/v2/me/activity" => {
                let limit = query.get("limit").and_then(|v| v.parse::<usize>().ok()).unwrap_or(25).clamp(1, 100);
                let conn = db::open(&config.db)?;
                let mut stmt = conn.prepare(
                    "SELECT id,action,path,created FROM audit_log WHERE actor_id=? ORDER BY id DESC LIMIT ?",
                )?;
                let rows=stmt.query_map(params![user.id,limit as i64],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"action":r.get::<_,String>(1)?,"path":r.get::<_,String>(2)?,"created":r.get::<_,i64>(3)?})))?.filter_map(Result::ok).collect::<Vec<_>>();
                Ok(auth::v2_ok(json!({"v":1,"events":rows})))
            }
            "/api/v2/groups" => Ok(auth::v2_ok(json!({"v":1,"groups":visible_groups(config,&user,false)?}))),
            "/api/v2/directory" => {
                let conn = db::open_readonly(&config.db)?;
                let mut stmt=conn.prepare("SELECT id,username FROM users WHERE guest=0 AND state IN ('active','password_change_required') ORDER BY username")?;
                let rows = stmt
                    .query_map([], |r| Ok(json!({"id":r.get::<_,String>(0)?,"username":r.get::<_,String>(1)?})))?
                    .filter_map(Result::ok)
                    .collect::<Vec<_>>();
                Ok(auth::v2_ok(json!({"v":1,"users":rows})))
            }
            "/api/v2/folders" => Ok(auth::v2_ok(json!({"v":1,"folders":accessible_folders(config,&user,false)?}))),
            "/api/v2/search/policy" => {
                let scope = query.get("scope").map(String::as_str).unwrap_or("home");
                Ok(auth::v2_ok(fulltext::policy(config, &user, scope)?))
            }
            "/api/v2/search/status" => {
                let scope = query.get("scope").map(String::as_str).unwrap_or("home");
                Ok(auth::v2_ok(fulltext::status_report(
                    config,
                    &catalog::SearchFilter {
                        user: &user,
                        scope,
                        tag: query.get("tag").map(String::as_str).unwrap_or(""),
                        favorite: query
                            .get("favorite")
                            .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes")),
                    },
                )?))
            }
            "/api/v2/search" | "/api/v2/recent" | "/api/v2/tags" | "/api/v2/dashboard" => {
                let scope = query.get("scope").map(String::as_str).unwrap_or("home");
                let root = auth::scope_root(config, &user, scope)?;
                if path == "/api/v2/tags" {
                    return Ok(auth::v2_ok(json!({"tags":visible_tags(config,&user,scope)?})));
                }
                let limit =
                    query.get("limit").and_then(|value| value.parse::<usize>().ok()).unwrap_or(100).clamp(1, 100);
                if path == "/api/v2/recent" {
                    return Ok(auth::v2_ok(json!({"items":recent_files(config,&user,scope,&root,limit,false)?})));
                }
                if path == "/api/v2/dashboard" {
                    let recent = recent_files(config, &user, scope, &root, 10, true)?;
                    let storage = files::storage_summary(config, &user, scope)?;
                    catalog::search_authorized(
                        config,
                        &catalog::SearchFilter { user: &user, scope, tag: "", favorite: false },
                    )?;
                    return Ok(auth::v2_ok(
                        json!({"storage":{"total":storage["physical_total"],"used":storage["physical_used"],"free":storage["physical_free"]},"recent":recent,"scope":scope}),
                    ));
                }
                let q = query.get("q").map(String::as_str).unwrap_or("");
                let tag = query.get("tag").map(String::as_str).unwrap_or("");
                let favorite =
                    query.get("favorite").is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes"));
                let values = search_files(config, &user, scope, &root, q, limit, tag, favorite)?;
                let selected =
                    values.iter().filter_map(|value| value["path"].as_str().map(str::to_owned)).collect::<Vec<_>>();
                let meta = metadata(config, &user, scope, &selected)?;
                let mut out = Vec::new();
                for mut value in values {
                    let path = value["path"].as_str().unwrap_or("");
                    let entry = meta.get(path);
                    let tags = entry.map(|item| item.0.clone()).unwrap_or_default();
                    // Metadata may have changed since candidate selection. This
                    // second check prevents returning a just-removed private tag.
                    if (!tag.is_empty() && !tags.iter().any(|current| current == tag))
                        || (favorite && !entry.is_some_and(|item| item.1))
                    {
                        continue;
                    }
                    value["scope"] = json!(scope);
                    value["tags"] = json!(tags);
                    value["favorite"] = json!(entry.is_some_and(|item| item.1));
                    value["accessed"] =
                        json!(entry.map(|item| item.2).unwrap_or_else(|| value["modified"].as_i64().unwrap_or(0)));
                    out.push(value);
                }
                let namespace = catalog::namespace(&user, scope);
                let filter = catalog::SearchFilter { user: &user, scope, tag, favorite }; // The page asks for the state of the text index by itself, after the results.
                let fulltext = if query.get("report").is_some_and(|value| value == "0") {
                    Value::Null
                } else {
                    fulltext::status_report(config, &filter)?
                };
                catalog::search_authorized(config, &filter)?;
                let conn = db::open_readonly(&config.db)?;
                let progress=conn.query_row("SELECT change_seq,applied_seq,dirty,full_required,watch_state,watch_updated,watch_error FROM catalog_state WHERE namespace=?",params![namespace],|row|Ok(json!({"observed_seq":row.get::<_,i64>(0)?,"applied_seq":row.get::<_,i64>(1)?,"pending":row.get::<_,bool>(2)?,"rebuilding":row.get::<_,bool>(3)?,"watcher":row.get::<_,String>(4)?,"watcher_updated":row.get::<_,i64>(5)?,"watcher_error":row.get::<_,String>(6)?}))).optional()?.unwrap_or(json!({"pending":true,"rebuilding":true}));
                Ok(auth::v2_ok(json!({"items":out,"fulltext":fulltext,"catalog":progress})))
            }
            "/api/v2/files/duplicates" => {
                let scope = query.get("scope").map(String::as_str).unwrap_or("home");
                let root = auth::scope_root(config, &user, scope)?;
                let (groups, scanned) = duplicate_groups(config, &user, scope, &root)?;
                let reclaimable: u64 = groups.iter().filter_map(|g| g["reclaimable"].as_u64()).sum();
                Ok(auth::v2_ok(
                    json!({"v":1,"scope":scope,"scanned":scanned,"groups":groups,"reclaimable":reclaimable}),
                ))
            }
            "/api/v2/admin/monitor" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(resource_snapshot(config)?))
            }
            "/api/v2/admin/observability" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                match observability_snapshot(config) {
                    Ok(v) => Ok(auth::v2_ok(v)),
                    Err(_) => Ok(err("observability-unavailable", StatusCode::SERVICE_UNAVAILABLE)),
                }
            }
            "/api/v2/admin/disks" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(disk_snapshot(config)?))
            }
            "/api/v2/admin/storage/pools" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(storage_pool_snapshot(config)?))
            }
            "/api/v2/admin/storage/preview" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let level = query.get("level").map(String::as_str).unwrap_or("");
                let devices = query
                    .get("devices")
                    .map(|v| v.split(',').filter(|s| !s.is_empty()).map(ToOwned::to_owned).collect::<Vec<String>>())
                    .unwrap_or_default();
                Ok(auth::v2_ok(storage_pool_preview(config, level, &devices)?))
            }
            "/api/v2/admin/security-advisor" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(security_advisor(config)?))
            }
            "/api/v2/apps" => Ok(auth::v2_ok(crate::apps::catalog_for(config, &user)?)),
            "/api/v2/admin/security/mfa-policy" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let conn = db::open_readonly(&config.db)?;
                let required = conn
                    .query_row("SELECT value FROM settings WHERE name='admin_mfa_required'", [], |r| {
                        r.get::<_, String>(0)
                    })
                    .optional()?
                    .is_some_and(|v| v == "1");
                let missing:Vec<String>=conn.prepare("SELECT username FROM users u WHERE role='admin' AND state='active' AND guest=0 AND NOT EXISTS(SELECT 1 FROM security_credentials c WHERE c.user_id=u.id AND c.totp_secret IS NOT NULL) AND NOT EXISTS(SELECT 1 FROM passkeys p WHERE p.user_id=u.id AND p.revoked=0) ORDER BY username")?.query_map([],|r|r.get(0))?.collect::<rusqlite::Result<_>>()?;
                Ok(auth::v2_ok(json!({"v":1,"required":required,"admins_without_mfa":missing})))
            }
            "/api/v2/admin/ransomware" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(crate::ransomware::status(config)?))
            }
            "/api/v2/admin/antivirus" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(crate::antivirus::status(config)?))
            }
            "/api/v2/admin/features" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let conn = db::open_readonly(&config.db)?;
                let mut map = HashMap::new();
                let mut s = conn.prepare("SELECT name,enabled FROM feature_flags")?;
                for row in s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0)))? {
                    let (k, v) = row?;
                    map.insert(k, v);
                }
                Ok(auth::v2_ok(
                    json!({"v":1,"features":db::FEATURE_NAMES.iter().map(|n|json!({"name":n,"enabled":*map.get(*n).unwrap_or(&false),"needs_worker":WORKER_FEATURES.contains(n)})).collect::<Vec<_>>()}),
                ))
            }
            "/api/v2/admin/nfs" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let conn = db::open_readonly(&config.db)?;
                Ok(auth::v2_ok(nfs::status(&conn, config)?))
            }
            "/api/v2/admin/dlna" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let conn = db::open_readonly(&config.db)?;
                Ok(auth::v2_ok(dlna::status(&conn, config)?))
            }
            "/api/v2/admin/links" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let rules = link_rules::read(&*db::open_readonly(&config.db)?)?;
                Ok(auth::v2_ok(json!({"v":1,"rules":rules.json(),"links":link_rules::all(config, &user)?})))
            }
            "/api/v2/admin/shared-quota" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(files::storage_summary(config, &user, "shared")?))
            }
            "/api/v2/admin/retention" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let conn = db::open_readonly(&config.db)?;
                let (tn, tb) = conn.query_row("SELECT count(*),COALESCE(SUM(size),0) FROM trash", [], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
                })?;
                let (vn, vb) = conn.query_row("SELECT count(*),COALESCE(SUM(size),0) FROM versions", [], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
                })?;
                Ok(auth::v2_ok(
                    json!({"v":1,"policy":retention::policy(config)?.json(),"overdue":retention::preview(config)?,"trash":{"entries":tn,"bytes":tb},"versions":{"entries":vn,"bytes":vb}}),
                ))
            }
            "/api/v2/admin/groups" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(json!({"v":1,"groups":visible_groups(config,&user,true)?})))
            }
            "/api/v2/admin/folders" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(
                    json!({"v":1,"folders":accessible_folders(config,&user,true)?,"pools":storage_pool_placements(config).unwrap_or_default()}),
                ))
            }
            "/api/v2/admin/signups" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let conn = db::open_readonly(&config.db)?;
                let mut s = conn.prepare(
                    "SELECT id,username,requested FROM signup_requests WHERE state='pending' ORDER BY requested,id",
                )?;
                let rows=s.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"username":r.get::<_,String>(1)?,"requested":r.get::<_,i64>(2)?})))?.filter_map(Result::ok).collect::<Vec<_>>();
                Ok(auth::v2_ok(json!({"v":1,"signups":rows})))
            }
            // The listing never exposes token_verifier: the token is shown once, in the
            // approval response, and is not recoverable from here afterwards.
            "/api/v2/admin/password-resets" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let conn = db::open_readonly(&config.db)?;
                let mut s=conn.prepare("SELECT id,username,reason,state,requested,requested_ip,token_expires FROM password_reset_requests WHERE state IN ('pending','approved') ORDER BY requested,id")?;
                let rows=s.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"username":r.get::<_,String>(1)?,"reason":r.get::<_,String>(2)?,"state":r.get::<_,String>(3)?,"requested":r.get::<_,i64>(4)?,"requested_ip":r.get::<_,String>(5)?,"token_expires":r.get::<_,i64>(6)?})))?.filter_map(Result::ok).collect::<Vec<_>>();
                Ok(auth::v2_ok(json!({"v":1,"password_resets":rows})))
            }
            "/api/v2/admin/users" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let conn = db::open(&config.db)?;
                let mut s=conn.prepare("SELECT id,username,role,quota_bytes,state,must_change_password,session_epoch,(SELECT count(*) FROM sessions s WHERE s.user_id=users.id AND s.revoked=0 AND s.expires>?1 AND s.epoch=users.session_epoch),(EXISTS(SELECT 1 FROM security_credentials c WHERE c.user_id=users.id AND c.totp_secret IS NOT NULL) OR EXISTS(SELECT 1 FROM passkeys p WHERE p.user_id=users.id AND p.revoked=0)) FROM users WHERE guest=0 ORDER BY username")?;
                let rows=s.query_map(params![auth::now()],|r|Ok(json!({"id":r.get::<_,String>(0)?,"username":r.get::<_,String>(1)?,"role":r.get::<_,String>(2)?,"quota_bytes":r.get::<_,i64>(3)?,"state":r.get::<_,String>(4)?,"must_change_password":r.get::<_,i64>(5)?,"session_epoch":r.get::<_,i64>(6)?,"sessions":r.get::<_,i64>(7)?,"mfa":r.get::<_,bool>(8)?})))?.filter_map(Result::ok).collect::<Vec<_>>();
                Ok(auth::v2_ok(json!({"users":rows})))
            }
            "/api/v2/admin/system" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let conn = db::open(&config.db)?;
                let users: i64 = conn.query_row("SELECT count(*) FROM users", [], |r| r.get(0))?;
                let storage = files::storage_summary(config, &user, "home")?;
                Ok(auth::v2_ok(
                    json!({"storage":{"total":storage["physical_total"],"used":storage["physical_used"],"free":storage["physical_free"]},"users":users}),
                ))
            }
            "/api/v2/admin/usage" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let conn = db::open_readonly(&config.db)?;
                let rows = conn
                    .prepare("SELECT id,username,quota_bytes FROM users ORDER BY username,id")?
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                drop(conn);
                let rows=rows.into_iter().map(|(id,username,quota)|{let usage=files::display_namespace_usage(config,&format!("home:{id}"));json!({"username":username,"quota_bytes":quota,"bytes":usage["bytes"],"usage_observation":usage["observation"]})}).collect::<Vec<_>>();
                Ok(auth::v2_ok(json!({"usage":rows})))
            }
            "/api/v2/audit/verify" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let mut conn = db::open(&config.db)?;
                crate::audit_chain::seal_all(config, &mut conn)?;
                Ok(auth::v2_ok(crate::audit_chain::verify(config, &conn)?))
            }
            "/api/v2/audit" | "/api/v2/audit.csv" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let limit = query.get("limit").and_then(|v| v.parse::<usize>().ok()).unwrap_or(100).clamp(1, 500);
                let conn = db::open(&config.db)?;
                let needle = query.get("q").map(|v| v.trim()).filter(|v| !v.is_empty()).map(|v| {
                    format!(
                        "%{}%",
                        v.chars()
                            .take(128)
                            .collect::<String>()
                            .replace('\\', "\\\\")
                            .replace('%', "\\%")
                            .replace('_', "\\_")
                    )
                });
                let mut s=conn.prepare("SELECT id,actor_id,action,path,detail,created,(SELECT username FROM users WHERE users.id=audit_log.actor_id),actor_id IS NOT NULL OR EXISTS(SELECT 1 FROM audit_chain WHERE audit_id=audit_log.id AND actor_digest<>'') FROM audit_log WHERE ?1 IS NULL OR action LIKE ?1 ESCAPE '\\' OR path LIKE ?1 ESCAPE '\\' OR detail LIKE ?1 ESCAPE '\\' OR actor_id IN (SELECT id FROM users WHERE username LIKE ?1 ESCAPE '\\') ORDER BY id DESC LIMIT ?2")?;
                let rows=s.query_map(params![needle,limit as i64],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"actor_id":r.get::<_,Option<String>>(1)?,"action":r.get::<_,String>(2)?,"path":r.get::<_,String>(3)?,"detail":r.get::<_,String>(4)?,"created":r.get::<_,i64>(5)?,"actor_name":r.get::<_,Option<String>>(6)?,"by_account":r.get::<_,bool>(7)?})))?.filter_map(Result::ok).collect::<Vec<_>>();
                if path.ends_with(".csv") { Ok(json_csv(&rows)) } else { Ok(auth::v2_ok(json!({"events":rows}))) }
            }
            _ => Ok(err("not-found", StatusCode::NOT_FOUND)),
        }
    })();
    match result {
        Ok(r) => r,
        Err(e) => result_error(e),
    }
}

fn create_group(config: &Config, user: &auth::SessionUser, name: &str) -> Result<Value> {
    if !GROUP_NAME.is_match(name) {
        bail!("invalid-group-name")
    };
    let id = uuid::Uuid::new_v4().to_string();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    if tx
        .execute(
            "INSERT INTO groups(id,name,created,owner_id) VALUES(?,?,?,?)",
            params![id, name, auth::now(), user.id],
        )
        .is_err()
    {
        bail!("group-exists")
    };
    audit_tx(&tx, Some(&user.id), "group.created", name, json!({"group_id":id}))?;
    tx.commit()?;
    Ok(json!({"id":id,"name":name}))
}
fn set_group_quota(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    if body.get("v").and_then(Value::as_i64) != Some(1) {
        bail!("invalid-group-quota")
    };
    let gid = body["group_id"].as_str().unwrap_or("");
    let quota = body["quota_bytes"].as_i64().context("invalid-group-quota")?;
    if quota < 0 || quota > (1i64 << 50) {
        bail!("invalid-group-quota")
    };
    let conn = db::open(&config.db)?;
    if conn.execute("UPDATE groups SET quota_bytes=? WHERE id=?", params![quota, gid])? == 0 {
        bail!("group-not-found")
    };
    audit_tx(&conn, Some(&user.id), "group.quota", gid, json!({"group_id":gid,"quota_bytes":quota}))?;
    Ok(json!({"v":1,"group_id":gid,"quota_bytes":quota}))
}
fn set_group_member(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    let gid = body["group_id"].as_str().unwrap_or("");
    let uid = body["user_id"].as_str().unwrap_or("");
    let member = body["member"].as_bool().context("invalid-group-dto")?;
    let conn = db::open(&config.db)?;
    let owner: Option<String> =
        conn.query_row("SELECT owner_id FROM groups WHERE id=?", params![gid], |r| r.get(0)).optional()?;
    if user.role != "admin" && owner.as_deref() != Some(&user.id) {
        bail!("forbidden")
    };
    if owner.is_none()
        || conn.query_row("SELECT count(*) FROM users WHERE id=?", params![uid], |r| r.get::<_, i64>(0))? == 0
    {
        bail!("group-or-user-not-found")
    };
    if member {
        conn.execute(
            "INSERT OR IGNORE INTO group_members(group_id,user_id,added) VALUES(?,?,?)",
            params![gid, uid, auth::now()],
        )?
    } else {
        conn.execute("DELETE FROM group_members WHERE group_id=? AND user_id=?", params![gid, uid])?
    };
    audit_tx(
        &conn,
        Some(&user.id),
        if member { "group.member.added" } else { "group.member.removed" },
        gid,
        json!({"group_id":gid,"user_id":uid}),
    )?;
    Ok(json!({"v":1,"group_id":gid,"user_id":uid,"member":member}))
}
/// Create a team folder, optionally placing it on a storage pool.
///
/// storage is a path relative to teams/, so a pool attached at teams/tank
/// makes this tank/<id>. Placement is refused unless the pool is actually
/// visible to this process: writing into a directory the containers cannot
/// see would create a folder whose files nobody can read.
fn create_folder(config: &Config, user: &auth::SessionUser, name: &str, pool: Option<&str>) -> Result<Value> {
    if !GROUP_NAME.is_match(name) {
        bail!("invalid-group-name")
    };
    let id = uuid::Uuid::new_v4().to_string();
    let mut storage = id.clone();
    let mut pool_id: Option<String> = None;
    if let Some(pool) = pool.filter(|p| !p.is_empty()) {
        let conn = db::open(&config.db)?;
        let row = conn
            .query_row(
                "SELECT attach_path,attach_state FROM storage_pools WHERE id=? AND state!='removed'",
                params![pool],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        let Some((attach_path, attach_state)) = row else { bail!("storage-pool-not-found") };
        if attach_state != "visible" {
            bail!(storage_pools::ERR_ATTACH_NOT_VISIBLE)
        }
        let Some(rel) = attach_path.strip_prefix(storage_pools::ATTACH_PREFIX) else {
            bail!("storage-pool-not-attached")
        };
        if rel.is_empty() {
            bail!("storage-pool-not-attached")
        }
        // Confirm the mount is reachable now, not just that the row says so.
        if !config.root.join(&attach_path).is_dir() {
            bail!(storage_pools::ERR_ATTACH_NOT_VISIBLE)
        }
        storage = format!("{}/{}", rel, id);
        pool_id = Some(pool.to_owned());
    }
    let target = config.root.join("teams").join(&storage);
    let Some(parent) = target.parent() else { bail!("invalid-group-name") };
    fs::create_dir_all(parent)?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    if tx
        .execute(
            "INSERT INTO team_folders(id,name,storage,created,created_by,pool_id) VALUES(?,?,?,?,?,?)",
            params![id, name, storage, auth::now(), user.id, pool_id],
        )
        .is_err()
    {
        bail!("folder-exists")
    };
    let mut b = fs::DirBuilder::new();
    b.mode(0o2770);
    b.create(&target)?;
    audit_tx(&tx, Some(&user.id), "folder.created", name, json!({"folder_id":id,"storage":storage,"pool_id":pool_id}))?;
    tx.commit()?;
    Ok(json!({"id":id,"name":name,"storage":storage,"pool_id":pool_id}))
}
fn set_folder_grant(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    let folder = body["folder_id"].as_str().unwrap_or("");
    let kind = body["subject_kind"].as_str().unwrap_or("");
    let subject = body["subject_id"].as_str().unwrap_or("");
    let access = body["access"].as_str().unwrap_or("");
    if !matches!(kind, "user" | "group") || !matches!(access, "read" | "write" | "manage" | "none") {
        bail!("invalid-grant")
    };
    require_folder_manage(config, user, folder)?;
    let conn = db::open(&config.db)?;
    if conn.query_row("SELECT count(*) FROM team_folders WHERE id=?", params![folder], |r| r.get::<_, i64>(0))? == 0 {
        bail!("folder-or-subject-not-found")
    };
    let exists = if kind == "user" {
        conn.query_row("SELECT count(*) FROM users WHERE id=?", params![subject], |r| r.get::<_, i64>(0))?
    } else {
        conn.query_row("SELECT count(*) FROM groups WHERE id=?", params![subject], |r| r.get::<_, i64>(0))?
    };
    if exists == 0 {
        bail!("folder-or-subject-not-found")
    };
    if access == "none" {
        conn.execute(
            "DELETE FROM folder_grants WHERE folder_id=? AND subject_kind=? AND subject_id=?",
            params![folder, kind, subject],
        )?
    } else {
        conn.execute("INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES(?,?,?,?,?) ON CONFLICT(folder_id,subject_kind,subject_id) DO UPDATE SET access=excluded.access,granted=excluded.granted",params![folder,kind,subject,access,auth::now()])?
    };
    audit_tx(
        &conn,
        Some(&user.id),
        "folder.grant",
        folder,
        json!({"folder_id":folder,"subject_kind":kind,"subject_id":subject,"access":access}),
    )?;
    Ok(json!({"v":1,"folder_id":folder,"access":access}))
}
fn set_folder_quota(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    let folder = body["folder_id"].as_str().unwrap_or("");
    let quota = body["quota_bytes"].as_i64().context("invalid-folder-quota")?;
    if quota < 0 || quota > (1i64 << 50) {
        bail!("invalid-folder-quota")
    };
    if user.role != "admin" {
        require_folder_manage(config, user, folder)?
    };
    let conn = db::open(&config.db)?;
    if conn.execute("UPDATE team_folders SET quota_bytes=? WHERE id=?", params![quota, folder])? == 0 {
        bail!("folder-not-found")
    };
    crate::mutations::forget_quota_ledger(&conn, &format!("team:{folder}"))?;
    audit_tx(&conn, Some(&user.id), "folder.quota", folder, json!({"quota_bytes":quota}))?;
    let usage = team_usage(config, folder);
    Ok(
        json!({"v":1,"folder_id":folder,"quota_bytes":quota,"usage_bytes":usage["bytes"],"usage_observation":usage["observation"]}),
    )
}

fn signup_limited(config: &Config, remote: IpAddr) -> Result<bool> {
    let limit =
        std::env::var("NAS_SIGNUP_RATE_LIMIT").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(10).clamp(1, 1000);
    let window = std::env::var("NAS_SIGNUP_RATE_WINDOW")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(3600)
        .clamp(1, 86400);
    Ok(!auth::security_budget(config, "signup-peer", &remote.to_string(), limit, window)?)
}
fn request_signup(config: &Config, username: &str, password: &str) -> Result<String> {
    if !USERNAME.is_match(username) {
        bail!("invalid-username")
    }
    check_password(config, password, username)?;
    // Existing names and pending requests pay the same KDF cost and receive a
    // fresh opaque receipt. Never replace an existing request's verifier.
    let verifier = security::password_hash(password);
    let id = security::random_token(24);
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let max =
        std::env::var("NAS_SIGNUP_MAX_PENDING").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(50).clamp(1, 10000);
    if tx.query_row("SELECT count(*) FROM signup_requests WHERE state='pending'", [], |r| r.get::<_, i64>(0))? >= max {
        bail!("signup-queue-full")
    }
    let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE username=?1 COLLATE NOCASE) OR EXISTS(SELECT 1 FROM signup_requests WHERE username=?1 COLLATE NOCASE)",params![username],|r|r.get(0))?;
    if !exists {
        tx.execute(
            "INSERT INTO signup_requests(id,username,password_verifier,state,requested) VALUES(?,?,?,'pending',?)",
            params![id, username, verifier, auth::now()],
        )?;
        audit_tx(&tx, None, "signup.requested", username, json!({"signup_id":id}))?;
    }
    tx.commit()?;
    Ok(id)
}

// Password recovery, gated on an administrator decision.
//
// Three states matter and each is enforced in SQL rather than in the handler, so a
// concurrent second request cannot open a second live path to the same account:
// the partial unique index allows only one pending-or-approved row per user.
//
// What is deliberately NOT done here:
//   * the request never reveals whether the username exists (same response either
//     way), so this cannot be used to enumerate accounts;
//   * the token is stored only as a verifier, so a database copy does not grant
//     recovery, and it is returned exactly once to the approving administrator;
//   * approving does not change the password. The user still sets it, so the
//     administrator never learns or chooses a user's password.
const RESET_TOKEN_TTL_SECONDS: i64 = 86_400;

fn reset_request_limited(remote: IpAddr, consume: bool) -> bool {
    let now = auth::now();
    let limit = std::env::var("NAS_RESET_RATE_LIMIT").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(5);
    let window = std::env::var("NAS_RESET_RATE_WINDOW").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(3600);
    let mut map = RESET_ATTEMPTS.lock().unwrap();
    let entry = map.entry(remote).or_default();
    entry.retain(|stamp| now - *stamp < window);
    if entry.len() >= limit {
        return true;
    }
    if consume {
        entry.push(now)
    }
    if map.len() > 4096 {
        map.retain(|_, stamps| !stamps.is_empty())
    }
    false
}

pub(crate) fn request_password_reset(config: &Config, username: &str, reason: &str, remote: IpAddr) -> Result<()> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    // An unknown username is not an error the caller gets to see: reporting it would
    // turn this endpoint into an account-existence oracle.
    let found: Option<(String, String, String)> = tx
        .query_row("SELECT id,username,state FROM users WHERE username=? AND guest=0", params![username], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?;
    let Some((user_id, canonical, state)) = found else {
        tx.commit()?;
        return Ok(());
    };
    if state == "retired" {
        tx.commit()?;
        return Ok(());
    }
    let max = std::env::var("NAS_RESET_MAX_PENDING").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(200);
    if tx.query_row("SELECT count(*) FROM password_reset_requests WHERE state='pending'", [], |r| r.get::<_, i64>(0))?
        >= max
    {
        bail!("too-many-pending-resets")
    }
    // A code nobody entered in time must not stand in the way of a new request.
    tx.execute(
        "UPDATE password_reset_requests SET state='expired',token_verifier='' WHERE user_id=? AND state='approved' AND token_expires<=?",
        params![user_id, auth::now()],
    )?;
    // Re-requesting while one is already live is a no-op rather than a failure: the
    // user cannot tell the difference anyway, and failing would leak state.
    let live: i64 = tx.query_row(
        "SELECT count(*) FROM password_reset_requests WHERE user_id=? AND state IN ('pending','approved')",
        params![user_id],
        |r| r.get(0),
    )?;
    if live > 0 {
        tx.commit()?;
        return Ok(());
    }
    let trimmed = reason.chars().take(512).collect::<String>();
    let id = security::random_token(24);
    tx.execute(
        "INSERT INTO password_reset_requests(id,user_id,username,reason,state,requested,requested_ip) VALUES(?,?,?,?,'pending',?,?)",
        params![id,user_id,canonical,trimmed,auth::now(),remote.to_string()])?;
    audit_tx(&tx, None, "security.password.reset.requested", &canonical, json!({"request_id":id}))?;
    tx.commit()?;
    Ok(())
}

fn decide_password_reset(config: &Config, admin: &auth::SessionUser, id: &str, approve: bool) -> Result<Value> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let row = tx
        .query_row("SELECT user_id,username,state FROM password_reset_requests WHERE id=?", params![id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
        })
        .optional()?
        .context("reset-request-not-found")?;
    if row.2 != "pending" {
        bail!("reset-request-not-pending")
    }
    let now = auth::now();
    if !approve {
        tx.execute(
            "UPDATE password_reset_requests SET state='rejected',decided=?,decided_by=? WHERE id=?",
            params![now, admin.id, id],
        )?;
        audit_tx(&tx, Some(&admin.id), "security.password.reset.rejected", &row.1, json!({"request_id":id}))?;
        tx.commit()?;
        return Ok(json!({"v":1,"id":id,"state":"rejected"}));
    }
    let token = security::random_token(32);
    let expires = now + RESET_TOKEN_TTL_SECONDS;
    tx.execute("UPDATE password_reset_requests SET state='approved',token_verifier=?,token_expires=?,decided=?,decided_by=? WHERE id=?",
        params![security::password_hash(&token),expires,now,admin.id,id])?;
    // Approval alone must lock the account out of its old credentials: otherwise a
    // reset approved because of a suspected compromise would leave the attacker's
    // session and the old password working.
    tx.execute("UPDATE users SET session_epoch=session_epoch+1 WHERE id=?", params![row.0])?;
    tx.execute("UPDATE sessions SET revoked=1 WHERE user_id=?", params![row.0])?;
    audit_tx(
        &tx,
        Some(&admin.id),
        "security.password.reset.approved",
        &row.1,
        json!({"request_id":id,"expires":expires}),
    )?;
    tx.commit()?;
    // The token crosses the wire once, here. It is not stored in the clear and cannot
    // be re-read from any later listing.
    Ok(json!({"v":1,"id":id,"state":"approved","username":row.1,"token":token,"expires":expires}))
}

pub(crate) fn redeem_password_reset(
    config: &Config,
    username: &str,
    token: &str,
    new_password: &str,
    remote: IpAddr,
) -> Result<Value> {
    // First, so that a password that is too weak uses up neither an attempt nor any work.
    check_password(config, new_password, username)?;
    if reset_request_limited(remote, true) {
        bail!("too-many-requests")
    }
    let mut conn = db::open(&config.db)?;
    let now = auth::now();
    let tx = conn.transaction()?;
    let row = tx
        .query_row(
            "SELECT r.id,r.user_id,r.token_verifier,r.token_expires FROM password_reset_requests r
           JOIN users u ON u.id=r.user_id
          WHERE u.username=? AND r.state='approved'",
            params![username],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?)),
        )
        .optional()?;
    // One indistinguishable failure for "no approval", "wrong token" and "expired":
    // distinguishing them would tell an attacker which usernames have a live reset.
    let Some((request_id, user_id, verifier, expires)) = row else { bail!("invalid-reset-token") };
    if expires <= now {
        tx.execute("UPDATE password_reset_requests SET state='expired' WHERE id=?", params![request_id])?;
        tx.commit()?;
        bail!("invalid-reset-token")
    }
    let as_printed = || crate::account_reset::as_printed(token).filter(|code| code != token);
    if !security::verify_password(token, &verifier)
        && !as_printed().is_some_and(|code| security::verify_password(&code, &verifier))
    {
        bail!("invalid-reset-token")
    }
    tx.execute(
        "UPDATE users SET password_verifier=?,state='active',must_change_password=0,password_changed=? WHERE id=?",
        params![security::password_hash(new_password), now, user_id],
    )?;
    crate::security_stepup::changed_factor(&tx, &user_id, None)?;
    // Consumed, not deleted: the audit trail should still show that a reset happened.
    tx.execute(
        "UPDATE password_reset_requests SET state='consumed',consumed=?,token_verifier='' WHERE id=?",
        params![now, request_id],
    )?;
    audit_tx(&tx, Some(&user_id), "security.password.reset.consumed", username, json!({"request_id":request_id}))?;
    tx.commit()?;
    Ok(json!({"v":1,"reset":true}))
}

fn post_requires_file_access(path: &str) -> bool {
    !path.starts_with("/api/v2/admin/") && path != "/api/v2/me/password"
}

pub fn post(config: &Config, headers: &HeaderMap, path: &str, body: &Value, remote: IpAddr) -> Response {
    if lifecycle::require_writable(config).is_err() {
        return err("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    if path == "/api/v2/signup" {
        if body.get("v").and_then(Value::as_i64) != Some(1)
            || body.get("username").and_then(Value::as_str).is_none()
            || body.get("password").and_then(Value::as_str).is_none()
        {
            return err("invalid-signup-dto", StatusCode::BAD_REQUEST);
        };
        match signup_limited(config, remote) {
            Ok(false) => {}
            Ok(true) => {
                let mut response = err("too-many-requests", StatusCode::TOO_MANY_REQUESTS);
                response.headers_mut().insert("retry-after", HeaderValue::from_static("3600"));
                return response;
            }
            Err(_) => return err("signup-unavailable", StatusCode::SERVICE_UNAVAILABLE),
        };
        return match request_signup(config, body["username"].as_str().unwrap(), body["password"].as_str().unwrap()) {
            Ok(id) => auth::v2_json(StatusCode::CREATED, json!({"v":1,"id":id,"state":"pending"})),
            Err(e) => result_error(e),
        };
    }
    if path == "/api/v2/password-reset/requests" {
        // Locked-out users cannot authenticate, which is the whole point, so this and
        // the redemption below sit ahead of the session gate.
        if body.get("v").and_then(Value::as_i64) != Some(1) {
            return err("invalid-reset-dto", StatusCode::BAD_REQUEST);
        }
        let Some(username) = body.get("username").and_then(Value::as_str) else {
            return err("invalid-reset-dto", StatusCode::BAD_REQUEST);
        };
        if reset_request_limited(remote, false) {
            return err("too-many-requests", StatusCode::TOO_MANY_REQUESTS);
        }
        if reset_request_limited(remote, true) {
            return err("too-many-requests", StatusCode::TOO_MANY_REQUESTS);
        }
        let reason = body.get("reason").and_then(Value::as_str).unwrap_or("");
        return match request_password_reset(config, username, reason, remote) {
            // Always the same answer, so the response cannot be used to test whether
            // an account exists.
            Ok(()) => auth::v2_json(StatusCode::ACCEPTED, json!({"v":1,"submitted":true})),
            Err(e) => result_error(e),
        };
    }
    if path == "/api/v2/password-reset/redeem" {
        if body.get("v").and_then(Value::as_i64) != Some(1) {
            return err("invalid-reset-dto", StatusCode::BAD_REQUEST);
        }
        let username = body.get("username").and_then(Value::as_str).unwrap_or("");
        let token = body.get("token").and_then(Value::as_str).unwrap_or("");
        let new_password = body.get("new_password").and_then(Value::as_str).unwrap_or("");
        if username.is_empty() || token.is_empty() || new_password.is_empty() {
            return err("invalid-reset-dto", StatusCode::BAD_REQUEST);
        }
        return match redeem_password_reset(config, username, token, new_password, remote) {
            Ok(value) => auth::v2_ok(value),
            Err(e) => {
                // A rejected policy has to explain itself or the user cannot comply;
                // everything else stays deliberately vague.
                let message = e.to_string();
                if message.starts_with("password-") {
                    auth::v2_error_details(&message, StatusCode::BAD_REQUEST, password_policy(config))
                } else {
                    result_error(e)
                }
            }
        };
    }
    let user = match auth::authenticate(config, headers, true, post_requires_file_access(path), path) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if path == "/api/v2/search/policy" {
        let result = (|| -> Result<Value> {
            let object = body.as_object().context("invalid-search-policy")?;
            if body["v"].as_i64() != Some(1)
                || object
                    .keys()
                    .any(|key| !matches!(key.as_str(), "v" | "scope" | "ocr_enabled" | "languages" | "policy_version"))
            {
                bail!("invalid-search-policy")
            }
            let scope = body["scope"].as_str().unwrap_or("home");
            let options = crate::document_extract::OcrOptions {
                enabled: body["ocr_enabled"].as_bool().context("invalid-search-policy")?,
                languages: body["languages"].as_str().context("invalid-search-policy")?.to_owned(),
            };
            let expected =
                body["policy_version"].as_i64().filter(|version| *version > 0).context("invalid-search-policy")?;
            fulltext::update_policy(config, &user, scope, options, expected)
        })();
        return match result {
            Ok(value) => auth::v2_ok(value),
            Err(error) if error.to_string() == "search-policy-changed" => {
                err("search-policy-changed", StatusCode::CONFLICT)
            }
            Err(error) => result_error(error),
        };
    }

    if let Some(rest) = path.strip_prefix("/api/v2/admin/password-resets/") {
        if user.role != "admin" {
            return err("forbidden", StatusCode::FORBIDDEN);
        }
        let (id, action) = match rest.split_once('/') {
            Some(v) => v,
            None => return err("not-found", StatusCode::NOT_FOUND),
        };
        let approve = match action {
            "approve" => true,
            "reject" => false,
            _ => return err("not-found", StatusCode::NOT_FOUND),
        };
        return match decide_password_reset(config, &user, id, approve) {
            Ok(value) => auth::v2_ok(value),
            Err(e) => result_error(e),
        };
    }
    if let Some(rest) = path.strip_prefix("/api/v2/admin/users/") {
        if user.role != "admin" {
            return err("forbidden", StatusCode::FORBIDDEN);
        }
        let parts = rest.split('/').collect::<Vec<_>>();
        if parts.len() == 2 && parts[1] == "quota" {
            let uid = parts[0];
            let Some(quota) = body.get("quota_bytes").and_then(Value::as_i64) else {
                return err("invalid-quota", StatusCode::BAD_REQUEST);
            };
            if quota <= 0 || quota % 1024 != 0 {
                return err("invalid-quota", StatusCode::BAD_REQUEST);
            };
            let result = (|| -> Result<Response> {
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction()?;
                let current: Option<i64> =
                    tx.query_row("SELECT quota_bytes FROM users WHERE id=?", params![uid], |r| r.get(0)).optional()?;
                let Some(current) = current else { return Ok(err("user-not-found", StatusCode::NOT_FOUND)) };
                if quota < current {
                    return Ok(err("quota-decrease-requires-offline", StatusCode::CONFLICT));
                };
                tx.execute("UPDATE users SET quota_bytes=? WHERE id=?", params![quota, uid])?;
                audit_tx(&tx, Some(&user.id), "admin.user.quota", uid, json!({"quota_bytes":quota}))?;
                tx.commit()?;
                Ok(auth::v2_json(StatusCode::ACCEPTED, json!({"quota_bytes":quota,"kernel_reconciliation":"pending"})))
            })();
            return match result {
                Ok(r) => r,
                Err(e) => result_error(e),
            };
        }
        if parts.len() == 3 && parts[1] == "sessions" && parts[2] == "revoke" {
            let uid = parts[0];
            let result = (|| -> Result<Response> {
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction()?;
                let username: Option<String> = tx
                    .query_row("SELECT username FROM users WHERE id=? AND guest=0", params![uid], |r| r.get(0))
                    .optional()?;
                let Some(username) = username else { return Ok(err("user-not-found", StatusCode::NOT_FOUND)) };
                tx.execute("UPDATE users SET session_epoch=session_epoch+1 WHERE id=?", params![uid])?;
                let revoked =
                    tx.execute("UPDATE sessions SET revoked=1 WHERE user_id=? AND revoked=0", params![uid])?;
                audit_tx(
                    &tx,
                    Some(&user.id),
                    "admin.user.sessions.revoked",
                    uid,
                    json!({"username":username,"sessions":revoked}),
                )?;
                tx.commit()?;
                Ok(auth::v2_ok(json!({"v":1,"revoked":revoked})))
            })();
            return match result {
                Ok(r) => r,
                Err(e) => result_error(e),
            };
        }
        if parts.len() == 3 && parts[1] == "totp" && parts[2] == "reset" {
            let uid = parts[0];
            let result = (|| -> Result<Response> {
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                crate::security_stepup::consume(
                    &tx,
                    config,
                    &user,
                    "admin-totp-reset",
                    uid,
                    crate::security_stepup::supplied_token(headers, body),
                )?;
                let username: Option<String> =
                    tx.query_row("SELECT username FROM users WHERE id=?", params![uid], |r| r.get(0)).optional()?;
                let Some(username) = username else { return Ok(err("user-not-found", StatusCode::NOT_FOUND)) };
                let passkeys = crate::security_stepup::forget_factors(&tx, uid)?;
                crate::security_stepup::changed_factor(
                    &tx,
                    uid,
                    if uid == user.id { Some(user.sid.as_str()) } else { None },
                )?;
                audit_tx(
                    &tx,
                    Some(&user.id),
                    "security.totp.admin_reset",
                    "",
                    json!({"username":username,"passkeys":passkeys}),
                )?;
                tx.commit()?;
                Ok(auth::v2_ok(json!({"reset":true})))
            })();
            return match result {
                Ok(r) => r,
                Err(e) => result_error(e),
            };
        }
        if parts.len() == 2 && parts[1] == "state" {
            let uid = parts[0];
            let state = body.get("state").and_then(Value::as_str).unwrap_or("");
            if !matches!(state, "active" | "disabled") {
                return err("invalid-state", StatusCode::BAD_REQUEST);
            };
            if uid == user.id && state == "disabled" {
                return err("self-disable-unsupported", StatusCode::CONFLICT);
            };
            let result = (|| -> Result<Response> {
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction()?;
                let target = tx
                    .query_row("SELECT role,state FROM users WHERE id=?", params![uid], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })
                    .optional()?;
                let Some(target) = target else { return Ok(err("user-not-found", StatusCode::NOT_FOUND)) };
                if state == "disabled"
                    && target.0 == "admin"
                    && target.1 == "active"
                    && tx.query_row("SELECT count(*) FROM users WHERE role='admin' AND state='active'", [], |r| {
                        r.get::<_, i64>(0)
                    })? <= 1
                {
                    return Ok(err("last-active-admin", StatusCode::CONFLICT));
                };
                tx.execute("UPDATE users SET state=?,session_epoch=session_epoch+1 WHERE id=?", params![state, uid])?;
                tx.execute("UPDATE sessions SET revoked=1 WHERE user_id=?", params![uid])?;
                audit_tx(&tx, Some(&user.id), "admin.user.state", uid, json!({"state":state}))?;
                tx.commit()?;
                Ok(auth::v2_ok(json!({"state":state})))
            })();
            return match result {
                Ok(r) => r,
                Err(e) => result_error(e),
            };
        }
    }
    if let Some(rest) = path.strip_prefix("/api/v2/uploads/resumable/") {
        let parts = rest.split('/').collect::<Vec<_>>();
        if parts.len() == 2 && matches!(parts[1], "approve" | "reject" | "revoke" | "expire") {
            let id = parts[0];
            let action = parts[1];
            let result = (|| -> Result<Response> {
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction()?;
                let row=tx.query_row("SELECT owner_id,scope,reservation_id,state,approved,generation,finalizing FROM upload_sessions WHERE id=? AND owner_id=?",params![id,user.id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,String>(3)?,r.get::<_,i64>(4)?,r.get::<_,i64>(5)?,r.get::<_,i64>(6)?))).optional()?;
                let Some(row) = row else { return Ok(err("upload-session-not-found", StatusCode::NOT_FOUND)) };
                if !matches!(row.3.as_str(), "created" | "uploading") {
                    return Ok(err("upload-session-terminal", StatusCode::CONFLICT));
                };
                let state = if action == "expire" {
                    "expired"
                } else if matches!(action, "reject" | "revoke") {
                    "revoked"
                } else {
                    row.3.as_str()
                };
                let approved = if action == "approve" {
                    1
                } else if action == "reject" {
                    0
                } else {
                    row.4
                };
                let now = auth::now();
                let changed=tx.execute("UPDATE upload_sessions SET state=?,approved=?,finalizing=0,lease_token=NULL,lease_expires=0,lease_fence=lease_fence+1,generation=generation+1,updated=? WHERE id=? AND owner_id=? AND generation=? AND state IN ('created','uploading') AND finalizing=0",params![state,approved,now,id,user.id,row.5])?;
                if changed == 0 {
                    return Ok(err("upload-state-conflict", StatusCode::CONFLICT));
                };
                if matches!(action, "reject" | "revoke" | "expire") {
                    if let Some(ref rid) = row.2 {
                        tx.execute("DELETE FROM quota_reservations WHERE id=?", params![rid])?;
                    }
                }
                tx.commit()?;
                if matches!(action, "reject" | "revoke" | "expire") {
                    if let Ok(root) = auth::scope_root(config, &user, &row.1) {
                        let uploads = root.join(".uploads");
                        let _ = fs::remove_file(uploads.join(format!("{id}.part")));
                        let _ = fs::remove_dir_all(uploads.join(format!("{id}.parts")));
                        let _ = fs::remove_dir_all(uploads.join(format!(".{id}.parts")));
                    }
                }
                Ok(auth::v2_ok(json!({"v":1,"id":id,"state":state,"approved":approved!=0})))
            })();
            return match result {
                Ok(r) => r,
                Err(e) => result_error(e),
            };
        }
    }
    let result = (|| -> Result<Response> {
        match path {
            "/api/v2/notifications/push/subscribe" => {
                if body.get("v").and_then(Value::as_i64) != Some(1) {
                    bail!("invalid-push-subscription-dto")
                };
                let endpoint = body.get("endpoint").and_then(Value::as_str).unwrap_or("").trim();
                let keys = body.get("keys").and_then(Value::as_object).context("invalid-push-subscription-dto")?;
                let p256dh = keys.get("p256dh").and_then(Value::as_str).unwrap_or("").trim();
                let auth_secret = keys.get("auth").and_then(Value::as_str).unwrap_or("").trim();
                if endpoint.len() > 2048 {
                    return Ok(err("invalid-push-endpoint", StatusCode::BAD_REQUEST));
                };
                let subscription = match crate::webpush::Subscription::parse(endpoint, p256dh, auth_secret) {
                    Ok(v) => v,
                    Err(e) => return Ok(err(&e.to_string(), StatusCode::BAD_REQUEST)),
                };
                let label = body
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(60)
                    .collect::<String>();
                let now = auth::now();
                let id = uuid::Uuid::new_v4().to_string();
                let conn = db::open(&config.db)?;
                let count: i64 = conn.query_row(
                    "SELECT count(*) FROM push_subscriptions WHERE user_id=? AND endpoint<>?",
                    params![user.id, subscription.endpoint],
                    |r| r.get(0),
                )?;
                if count >= 20 {
                    return Ok(err("push-subscription-limit", StatusCode::CONFLICT));
                };
                // A browser that someone else used now tells this person only.
                let before: Option<String> = conn
                    .query_row(
                        "SELECT user_id FROM push_subscriptions WHERE endpoint=? AND user_id<>?",
                        params![subscription.endpoint, user.id],
                        |r| r.get(0),
                    )
                    .optional()?;
                conn.execute("INSERT INTO push_subscriptions(id,user_id,endpoint,p256dh,auth,user_agent,created,last_used,failures) VALUES(?,?,?,?,?,?,?,0,0) ON CONFLICT(endpoint) DO UPDATE SET user_id=excluded.user_id,p256dh=excluded.p256dh,auth=excluded.auth,user_agent=excluded.user_agent,created=excluded.created,failures=0",params![id,user.id,subscription.endpoint,crate::webpush::b64(&subscription.p256dh),crate::webpush::b64(&subscription.auth),label,now])?;
                if let Some(before) = before {
                    crate::webpush::off_without_devices(&conn, &before)?;
                }
                audit_tx(&conn, Some(&user.id), "notifications.push.subscribed", "", json!({"label":label}))?;
                Ok(auth::v2_ok(json!({"v":1,"subscribed":true})))
            }
            "/api/v2/notifications/push/unsubscribe" => {
                if body.get("v").and_then(Value::as_i64) != Some(1) {
                    bail!("invalid-push-subscription-dto")
                };
                let endpoint = body.get("endpoint").and_then(Value::as_str).unwrap_or("").trim();
                let id = body.get("id").and_then(Value::as_str).unwrap_or("").trim();
                if endpoint.is_empty() && id.is_empty() {
                    return Ok(err("invalid-push-subscription-dto", StatusCode::BAD_REQUEST));
                };
                let conn = db::open(&config.db)?;
                let removed = if !id.is_empty() {
                    conn.execute("DELETE FROM push_subscriptions WHERE user_id=? AND id=?", params![user.id, id])?
                } else {
                    conn.execute(
                        "DELETE FROM push_subscriptions WHERE user_id=? AND endpoint=?",
                        params![user.id, endpoint],
                    )?
                };
                if removed > 0 {
                    crate::webpush::off_without_devices(&conn, &user.id)?;
                    audit_tx(&conn, Some(&user.id), "notifications.push.unsubscribed", "", json!({}))?
                };
                Ok(auth::v2_ok(json!({"v":1,"removed":removed>0})))
            }
            "/api/v2/notifications/push/test" => {
                if body.get("v").and_then(Value::as_i64) != Some(1) {
                    bail!("invalid-push-subscription-dto")
                };
                let conn = db::open(&config.db)?;
                let subscriptions: i64 =
                    conn.query_row("SELECT count(*) FROM push_subscriptions WHERE user_id=?", params![user.id], |r| {
                        r.get(0)
                    })?;
                if subscriptions == 0 {
                    return Ok(err("push-subscription-missing", StatusCode::CONFLICT));
                };
                let enabled: i64 = conn
                    .query_row("SELECT enabled FROM notification_config WHERE user_id=?", params![user.id], |r| {
                        r.get(0)
                    })
                    .optional()?
                    .unwrap_or(0);
                if enabled == 0 {
                    return Ok(err("notifications-disabled", StatusCode::CONFLICT));
                };
                let now = auth::now();
                let payload = json!({"version":1,"payload":{"text":"shNAS test notification"}});
                conn.execute("INSERT INTO notification_events(id,owner_id,kind,payload,delivery_key,state,created,updated) VALUES(?,?,?,?,?,'queued',?,?)",params![security::random_token(18),user.id,"notification.test",serde_json::to_string(&payload)?,format!("test:{}:{}",user.id,security::random_token(9)),now,now])?;
                audit_tx(
                    &conn,
                    Some(&user.id),
                    "notifications.test.queued",
                    "",
                    json!({"subscriptions":subscriptions}),
                )?;
                Ok(auth::v2_ok(json!({"v":1,"queued":true,"subscriptions":subscriptions})))
            }
            "/api/v2/me/device/bind" => {
                if body.get("v").and_then(Value::as_i64) != Some(1) {
                    bail!("invalid-device-bind-dto")
                };
                let bound = auth::bind_current_device(config, &user, headers)?;
                if bound {
                    let conn = db::open(&config.db)?;
                    audit_tx(&conn, Some(&user.id), "devices.bound", "", json!({}))?
                };
                Ok(auth::v2_ok(json!({"v":1,"bound":bound})))
            }
            "/api/v2/me/profile" => {
                let fields = validate_profile(body)?;
                let conn = db::open(&config.db)?;
                conn.execute(
                    "UPDATE users SET display_name=?,email=?,timezone=?,locale=? WHERE id=?",
                    params![
                        fields["display_name"].as_str().unwrap(),
                        fields["email"].as_str().unwrap(),
                        fields["timezone"].as_str().unwrap(),
                        fields["locale"].as_str().unwrap(),
                        user.id
                    ],
                )?;
                audit_tx(&conn, Some(&user.id), "account.profile.updated", "", json!({}))?;
                Ok(auth::v2_ok(json!({"v":1,"profile":fields})))
            }
            "/api/v2/security/reauth" | "/api/v2/passkeys/reauth" => {
                if !auth::security_budget(config, "step-up-attempt-ip", &remote.to_string(), 120, 300)? {
                    bail!("step-up-throttled")
                }
                let mut request = body.clone();
                if path == "/api/v2/passkeys/reauth" {
                    request["purpose"] = json!("passkey-register");
                    request["target"] = json!(user.id);
                }
                Ok(auth::v2_ok(crate::security_stepup::password_proof(config, &user, &request)?))
            }
            "/api/v2/me/privacy" => {
                let enabled = body.get("enabled").and_then(Value::as_bool).context("invalid-privacy-dto")?;
                let conn = db::open(&config.db)?;
                conn.execute("UPDATE users SET privacy_mode=? WHERE id=?", params![enabled as i64, user.id])?;
                audit_tx(&conn, Some(&user.id), "security.privacy.changed", "", json!({"enabled":enabled}))?;
                Ok(auth::v2_ok(json!({"v":1,"enabled":enabled})))
            }
            "/api/v2/me/password" => {
                if !auth::security_budget(config, "password-change", &user.id, 10, 300)? {
                    return Ok(err("too-many-requests", StatusCode::TOO_MANY_REQUESTS));
                }
                let current = body.get("current_password").and_then(Value::as_str).unwrap_or("");
                let new = body.get("new_password").and_then(Value::as_str).unwrap_or("");
                let mut conn = db::open(&config.db)?;
                let verifier: String =
                    conn.query_row("SELECT password_verifier FROM users WHERE id=?", params![user.id], |r| r.get(0))?;
                if !security::verify_password(current, &verifier) {
                    return Ok(err("invalid-credentials", StatusCode::UNAUTHORIZED));
                };
                if let Err(e) = check_password(config, new, &user.username) {
                    return Ok(auth::v2_error_details(
                        &e.to_string(),
                        StatusCode::BAD_REQUEST,
                        password_policy(config),
                    ));
                };
                let tx = conn.transaction()?;
                tx.execute("UPDATE users SET password_verifier=?,state='active',must_change_password=0,password_changed=? WHERE id=?",params![security::password_hash(new),auth::now(),user.id])?;
                // Whoever knew the old password may have made connection passwords with it.
                crate::security_stepup::changed_factor(&tx, &user.id, None)?;
                audit_tx(&tx, Some(&user.id), "security.password.changed", "", json!({}))?;
                tx.commit()?;
                Ok(auth::v2_ok(json!({"changed":true})))
            }
            "/api/v2/me/sessions/revoke" => {
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction()?;
                tx.execute("UPDATE users SET session_epoch=session_epoch+1 WHERE id=?", params![user.id])?;
                tx.execute("UPDATE sessions SET revoked=1 WHERE user_id=?", params![user.id])?;
                audit_tx(&tx, Some(&user.id), "account.sessions.revoked", "", json!({}))?;
                tx.commit()?;
                Ok(auth::v2_ok(json!({"v":1,"revoked":true})))
            }
            "/api/v2/me/network-drive" => {
                let revoke = body.get("revoke").and_then(Value::as_bool).unwrap_or(false);
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                let mut answer = json!({"v":1,"username":user.username});
                if revoke {
                    smb::revoke(&tx, &user.id)?;
                    answer["revoked"] = json!(true);
                } else {
                    if user.guest || !smb::enabled(&tx)? {
                        return Ok(err("feature-disabled", StatusCode::FORBIDDEN));
                    }
                    crate::security_stepup::consume(
                        &tx,
                        config,
                        &user,
                        "network-drive-password",
                        "",
                        crate::security_stepup::supplied_token(headers, body),
                    )?;
                    answer["password"] = json!(smb::issue(&tx, config, &user.id)?);
                }
                let action = if revoke { "network-drive.password.revoked" } else { "network-drive.password.issued" };
                audit_tx(&tx, Some(&user.id), action, "", json!({}))?;
                tx.commit()?;
                Ok(auth::v2_ok(answer))
            }
            "/api/v2/me/sftp" => {
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                let change = sftp::Change::asked(body)?;
                if change.lets_in() {
                    if user.guest || user.username == sftp::TAKEN || !feature_enabled(config, sftp::FEATURE)? {
                        return Ok(err("feature-disabled", StatusCode::FORBIDDEN));
                    }
                    let proof = crate::security_stepup::supplied_token(headers, body);
                    crate::security_stepup::consume(&tx, config, &user, "sftp-login", "", proof)?;
                }
                let (action, detail) = change.audit();
                let mut answer = change.apply(&tx, &user.id)?;
                audit_tx(&tx, Some(&user.id), action, "", detail)?;
                tx.commit()?;
                answer["v"] = json!(1);
                answer["username"] = json!(user.username);
                Ok(auth::v2_ok(answer))
            }
            "/api/v2/me/dav-password" => {
                let revoke = body.get("revoke").and_then(Value::as_bool).unwrap_or(false);
                // One that is no longer needed can always go. Calendars and contacts use the same password.
                if !revoke && !feature_enabled(config, "webdav")? && !feature_enabled(config, "pim")? {
                    return Ok(err("feature-disabled", StatusCode::FORBIDDEN));
                };
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                if !revoke {
                    crate::security_stepup::consume(
                        &tx,
                        config,
                        &user,
                        "dav-password",
                        "",
                        crate::security_stepup::supplied_token(headers, body),
                    )?;
                }
                tx.execute("UPDATE dav_passwords SET revoked=1 WHERE owner_id=? AND revoked=0", params![user.id])?;
                if revoke {
                    audit_tx(&tx, Some(&user.id), "dav.password.revoked", "", json!({}))?;
                    tx.commit()?;
                    return Ok(auth::v2_ok(json!({"v":1,"revoked":true})));
                }
                let secret = security::random_token(24);
                tx.execute(
                    "INSERT INTO dav_passwords(id,owner_id,verifier,created,revoked) VALUES(?,?,?,?,0)",
                    params![security::random_token(16), user.id, security::password_hash(&secret), auth::now()],
                )?;
                audit_tx(&tx, Some(&user.id), "dav.password.issued", "", json!({}))?;
                tx.commit()?;
                Ok(auth::v2_ok(json!({"v":1,"username":user.username,"password":secret})))
            }
            "/api/v2/notifications/config" => {
                let enabled = body.get("enabled").and_then(Value::as_bool).context("invalid-notification-dto")?;
                let provider = body.get("provider").and_then(Value::as_object).context("invalid-notification-dto")?;
                let kind = provider.get("kind").and_then(Value::as_str).unwrap_or("");
                // Mail and webhooks use passwords and addresses of the server, and the mail server is free to choose.
                if enabled && kind != "web_push" && user.role != "admin" {
                    return Ok(err("notification-admin-only", StatusCode::FORBIDDEN));
                }
                let mut dest = String::new();
                let mut email_to = String::new();
                let mut smtp_host = String::new();
                let mut smtp_port = 587i64;
                let mut smtp_security = String::from("starttls");
                let mut smtp_from = String::new();
                let mut smtp_username_env = String::new();
                let mut smtp_password_env = String::new();
                match kind {
                    "webhook" => {
                        dest = provider.get("destination_env").and_then(Value::as_str).unwrap_or("").to_owned();
                        if enabled && !DEST_ENV.is_match(&dest) {
                            bail!("invalid-notification-destination-env")
                        };
                        if !enabled {
                            dest.clear()
                        }
                    }
                    "email" => {
                        email_to = provider.get("email_to").and_then(Value::as_str).unwrap_or("").trim().to_owned();
                        smtp_host = provider.get("smtp_host").and_then(Value::as_str).unwrap_or("").trim().to_owned();
                        smtp_port = provider.get("smtp_port").and_then(Value::as_i64).unwrap_or(587);
                        smtp_security =
                            provider.get("smtp_security").and_then(Value::as_str).unwrap_or("starttls").to_owned();
                        smtp_from = provider.get("smtp_from").and_then(Value::as_str).unwrap_or("").trim().to_owned();
                        smtp_username_env =
                            provider.get("smtp_username_env").and_then(Value::as_str).unwrap_or("").trim().to_owned();
                        smtp_password_env =
                            provider.get("smtp_password_env").and_then(Value::as_str).unwrap_or("").trim().to_owned();
                        if enabled {
                            if !(0..=65535).contains(&smtp_port) {
                                bail!("invalid-smtp-port")
                            };
                            let security = crate::smtp::Security::parse(&smtp_security)?;
                            let settings = crate::smtp::Settings {
                                host: smtp_host.clone(),
                                port: smtp_port as u16,
                                security,
                                from: smtp_from.clone(),
                                username_env: smtp_username_env.clone(),
                                password_env: smtp_password_env.clone(),
                            };
                            settings.validate()?;
                            if !crate::smtp::is_deliverable_address(&email_to) {
                                bail!("invalid-notification-email-to")
                            };
                        } else {
                            email_to.clear();
                            smtp_host.clear();
                            smtp_from.clear();
                            smtp_username_env.clear();
                            smtp_password_env.clear();
                            smtp_security = String::from("starttls");
                            smtp_port = 587
                        }
                    }
                    "web_push" => {}
                    _ => bail!("invalid-notification-dto"),
                };
                let channel = match kind {
                    "email" => "email",
                    "web_push" => "web_push",
                    _ => "webhook",
                };
                let conn = db::open(&config.db)?;
                conn.execute("INSERT INTO notification_config(user_id,enabled,destination,channel,public_key,updated,destination_env,email_to,smtp_host,smtp_port,smtp_security,smtp_from,smtp_username_env,smtp_password_env) VALUES(?,?,'',?,'',?,?,?,?,?,?,?,?,?) ON CONFLICT(user_id) DO UPDATE SET enabled=excluded.enabled,destination='',channel=excluded.channel,public_key='',updated=excluded.updated,destination_env=excluded.destination_env,email_to=excluded.email_to,smtp_host=excluded.smtp_host,smtp_port=excluded.smtp_port,smtp_security=excluded.smtp_security,smtp_from=excluded.smtp_from,smtp_username_env=excluded.smtp_username_env,smtp_password_env=excluded.smtp_password_env",params![user.id,enabled as i64,channel,auth::now(),dest,email_to,smtp_host,smtp_port,smtp_security,smtp_from,smtp_username_env,smtp_password_env])?;
                audit_tx(
                    &conn,
                    Some(&user.id),
                    "notification.config",
                    "",
                    json!({"enabled":enabled,"provider":channel,"destination_env":dest,"email_to":email_to,"smtp_host":smtp_host,"smtp_port":smtp_port,"smtp_security":smtp_security}),
                )?;
                Ok(auth::v2_ok(notification_dto(
                    enabled,
                    &dest,
                    channel,
                    &email_to,
                    &smtp_host,
                    smtp_port,
                    &smtp_security,
                    &smtp_from,
                    &smtp_username_env,
                    &smtp_password_env,
                )))
            }
            "/api/v2/security/totp/enroll" => Ok(auth::v2_ok(crate::security_stepup::totp_enroll(
                config,
                &user,
                crate::security_stepup::supplied_token(headers, body),
            )?)),
            "/api/v2/security/totp/confirm" => {
                Ok(auth::v2_ok(crate::security_stepup::totp_confirm(config, &user, body)?))
            }
            "/api/v2/security/totp/cancel" => {
                Ok(auth::v2_ok(crate::security_stepup::totp_cancel(config, &user, body)?))
            }
            "/api/v2/security/totp/disable" => Ok(auth::v2_ok(crate::security_stepup::totp_disable(
                config,
                &user,
                crate::security_stepup::supplied_token(headers, body),
            )?)),
            "/api/v2/security/recovery/regenerate" => Ok(auth::v2_ok(crate::security_stepup::recovery_regenerate(
                config,
                &user,
                crate::security_stepup::supplied_token(headers, body),
            )?)),
            "/api/v2/groups" => Ok(auth::v2_json(
                StatusCode::CREATED,
                versioned(create_group(config, &user, body.get("name").and_then(Value::as_str).unwrap_or(""))?),
            )),
            "/api/v2/groups/members" => Ok(auth::v2_ok(set_group_member(config, &user, body)?)),
            "/api/v2/folders" => Ok(auth::v2_json(
                StatusCode::CREATED,
                versioned(create_folder(
                    config,
                    &user,
                    body.get("name").and_then(Value::as_str).unwrap_or(""),
                    body.get("pool").and_then(Value::as_str),
                )?),
            )),
            "/api/v2/folders/grant" => Ok(auth::v2_ok(set_folder_grant(config, &user, body)?)),
            "/api/v2/folders/quota" => Ok(auth::v2_ok(set_folder_quota(config, &user, body)?)),
            "/api/v2/admin/groups" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_json(
                    StatusCode::CREATED,
                    versioned(create_group(config, &user, body.get("name").and_then(Value::as_str).unwrap_or(""))?),
                ))
            }
            "/api/v2/admin/groups/quota" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(set_group_quota(config, &user, body)?))
            }
            "/api/v2/admin/groups/members" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(set_group_member(config, &user, body)?))
            }
            "/api/v2/admin/folders" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_json(
                    StatusCode::CREATED,
                    versioned(create_folder(
                        config,
                        &user,
                        body.get("name").and_then(Value::as_str).unwrap_or(""),
                        body.get("pool").and_then(Value::as_str),
                    )?),
                ))
            }
            "/api/v2/admin/folders/grant" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(set_folder_grant(config, &user, body)?))
            }
            "/api/v2/admin/folders/quota" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(set_folder_quota(config, &user, body)?))
            }
            "/api/v2/admin/disks/observe" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                if body.get("v").and_then(Value::as_i64) != Some(1) {
                    bail!("invalid-smart-dto")
                };
                let device = body.get("device").and_then(Value::as_str);
                let supplied = body.get("payload");
                let mut recorded = Vec::new();
                if let Some(payload) = supplied {
                    let Some(device) = device else { bail!("invalid-smart-dto") };
                    if !payload.is_object() {
                        bail!("invalid-smart-dto")
                    };
                    record_smart(config, device, payload.clone())?;
                    recorded.push(device.to_owned())
                } else if let Some(device) = device {
                    let sys = Path::new("/sys/block").join(device);
                    if sys.is_dir() {
                        let errors = sys_text(&sys.join("device/ioerr_cnt")).parse::<i64>().unwrap_or(0);
                        record_smart(
                            config,
                            device,
                            json!({"source_kind":"kernel-counters","io_errors":errors,"health":if errors==0{"PASSED"}else{"WARNING"}}),
                        )?;
                        recorded.push(device.to_owned())
                    }
                }
                let conn = db::open(&config.db)?;
                audit_tx(&conn, Some(&user.id), "admin.smart.observed", "", json!({"devices":recorded}))?;
                Ok(auth::v2_ok(json!({"v":1,"devices":recorded})))
            }
            "/api/v2/admin/apps/plan" => {
                let id = body.get("id").and_then(Value::as_str).unwrap_or_default();
                let endpoint = body.get("endpoint").and_then(Value::as_str).unwrap_or_default();
                Ok(auth::v2_ok(crate::apps::plan_install(
                    config,
                    &user,
                    id,
                    endpoint,
                    body.get("granted"),
                    body.get("settings"),
                )?))
            }
            "/api/v2/admin/apps/install" => {
                let id = body.get("id").and_then(Value::as_str).unwrap_or_default();
                let endpoint = body.get("endpoint").and_then(Value::as_str).unwrap_or_default();
                Ok(auth::v2_ok(crate::apps::install_reviewed(
                    config,
                    &user,
                    id,
                    endpoint,
                    body.get("granted"),
                    body.get("settings"),
                    body.get("expected_plan").and_then(Value::as_str),
                )?))
            }
            "/api/v2/admin/apps/state" => {
                let id = body.get("id").and_then(Value::as_str).unwrap_or_default();
                let enabled = body.get("enabled").and_then(Value::as_bool).context("invalid-app-state")?;
                Ok(auth::v2_ok(crate::apps::set_state(config, &user, id, enabled)?))
            }
            "/api/v2/admin/apps/uninstall" => {
                let id = body.get("id").and_then(Value::as_str).unwrap_or_default();
                Ok(auth::v2_ok(crate::apps::uninstall(config, &user, id)?))
            }
            "/api/v2/admin/ransomware/dismiss" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let id =
                    body.get("id").and_then(Value::as_str).filter(|v| v.len() <= 64).context("invalid-incident")?;
                if !crate::ransomware::dismiss(config, &user.id, id)? {
                    return Ok(err("incident-not-found", StatusCode::NOT_FOUND));
                };
                Ok(auth::v2_ok(json!({"v":1,"dismissed":true})))
            }
            "/api/v2/admin/security/mfa-policy" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let required = body.get("required").and_then(Value::as_bool).context("invalid-mfa-policy")?;
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction()?;
                if required {
                    tx.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','1') ON CONFLICT(name) DO UPDATE SET value='1'",[])?;
                    if auth::admin_mfa_missing(&tx, &user.id)? {
                        return Ok(err("admin-mfa-enroll-first", StatusCode::CONFLICT));
                    }
                } else {
                    tx.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'",[])?;
                }
                audit_tx(&tx, Some(&user.id), "security.admin_mfa_policy", "", json!({"required":required}))?;
                tx.commit()?;
                Ok(auth::v2_ok(json!({"v":1,"required":required})))
            }
            "/api/v2/admin/ransomware/settings" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(crate::ransomware::configure(config, &user.id, &body)?))
            }
            "/api/v2/admin/antivirus/rescan" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let namespace = body.get("namespace").and_then(Value::as_str).context("invalid-namespace")?;
                let queued = crate::antivirus::schedule_namespace(config, namespace)?;
                Ok(auth::v2_ok(json!({"v":1,"queued":queued})))
            }
            "/api/v2/admin/features" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let name = body.get("name").and_then(Value::as_str).unwrap_or("");
                let enabled = body.get("enabled").and_then(Value::as_bool).context("invalid-feature-flag")?;
                if !db::FEATURE_NAMES.contains(&name) {
                    bail!("invalid-feature-flag")
                };
                let conn = db::open(&config.db)?;
                if enabled && name == dlna::FEATURE && dlna::remembers(&conn)? {
                    let proof = crate::security_stepup::supplied_token(headers, body);
                    crate::security_stepup::consume(&conn, config, &user, "dlna-folder", "", proof)?;
                }
                conn.execute("INSERT INTO feature_flags(name,enabled) VALUES(?,?) ON CONFLICT(name) DO UPDATE SET enabled=excluded.enabled",params![name,enabled as i64])?;
                audit_tx(
                    &conn,
                    Some(&user.id),
                    if enabled { "admin.feature.enabled" } else { "admin.feature.disabled" },
                    name,
                    json!({}),
                )?;
                Ok(auth::v2_ok(json!({"v":1,"name":name,"enabled":enabled})))
            }
            "/api/v2/admin/nfs" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let removed = body["remove"].as_bool().unwrap_or(false);
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                if !removed {
                    // It lets computers in without a sign-in, so it needs a fresh one here.
                    let proof = crate::security_stepup::supplied_token(headers, body);
                    crate::security_stepup::consume(&tx, config, &user, "nfs-share", "", proof)?;
                }
                nfs::save(&tx, &user.id, body)?;
                let action = if removed { "admin.nfs.removed" } else { "admin.nfs.shared" };
                let detail = json!({"clients":body["clients"],"write":body["write"],"any_port":body["any_port"]});
                audit_tx(&tx, Some(&user.id), action, body["scope"].as_str().unwrap_or(""), detail)?;
                tx.commit()?;
                Ok(auth::v2_ok(nfs::status(&conn, config)?))
            }
            "/api/v2/admin/dlna" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                if body["show"].as_bool() != Some(false) {
                    // Everybody at home sees it without a sign-in, so it needs a fresh one here.
                    let proof = crate::security_stepup::supplied_token(headers, body);
                    crate::security_stepup::consume(&tx, config, &user, "dlna-folder", "", proof)?;
                }
                dlna::save(&tx, body)?;
                let action = if body["show"] == json!(true) { "admin.dlna.shown" } else { "admin.dlna.hidden" };
                audit_tx(&tx, Some(&user.id), action, body["scope"].as_str().unwrap_or(""), json!({}))?;
                tx.commit()?;
                Ok(auth::v2_ok(dlna::status(&conn, config)?))
            }
            "/api/v2/admin/links" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction()?;
                if let Some(link) = body["end"].as_str() {
                    let owner = link_rules::end(&tx, link)?;
                    audit_tx(&tx, Some(&user.id), "admin.link.ended", "", json!({"owner":owner}))?;
                } else {
                    let rules = link_rules::save(&tx, body)?.json();
                    audit_tx(&tx, Some(&user.id), "admin.links.updated", "", rules)?;
                }
                tx.commit()?;
                Ok(auth::v2_ok(json!({"v":1})))
            }
            "/api/v2/admin/shared-quota" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                if body.get("v").and_then(Value::as_i64) != Some(1) {
                    bail!("invalid-shared-quota")
                };
                let quota = body.get("quota_bytes").and_then(Value::as_i64).context("invalid-shared-quota")?;
                if quota < 0 || quota > (1i64 << 50) || (quota > 0 && quota % 1024 != 0) {
                    bail!("invalid-shared-quota")
                };
                let conn = db::open(&config.db)?;
                set_setting(&conn, "quota:shared_bytes", &quota.to_string())?;
                crate::mutations::forget_quota_ledger(&conn, "shared")?;
                audit_tx(&conn, Some(&user.id), "admin.shared.quota", "shared", json!({"quota_bytes":quota}))?;
                Ok(auth::v2_ok(files::storage_summary(config, &user, "shared")?))
            }
            "/api/v2/admin/retention" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let conn = db::open(&config.db)?;
                for (name, max) in [("trash_days", 3650i64), ("version_keep", 1000), ("version_days", 3650)] {
                    if let Some(value) = body.get(name) {
                        let Some(n) = value.as_i64() else { bail!("invalid-retention-dto") };
                        if n < 0 || n > max {
                            bail!("invalid-retention-dto")
                        };
                        set_setting(&conn, &format!("retention:{name}"), &n.to_string())?
                    }
                }
                if let Some(value) = body.get("automatic") {
                    let Some(on) = value.as_bool() else { bail!("invalid-retention-dto") };
                    set_setting(&conn, "retention:auto", if on { "1" } else { "0" })?
                }
                let policy = retention::policy(config)?.json();
                audit_tx(&conn, Some(&user.id), "admin.retention.updated", "", policy.clone())?;
                Ok(auth::v2_ok(json!({"v":1,"policy":policy})))
            }
            "/api/v2/admin/retention/run" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let done = retention::sweep(config)?;
                Ok(auth::v2_ok(
                    json!({"v":1,"trash_removed":done.trash,"versions_removed":done.versions,"shared_removed":done.shared,"failed":done.failed}),
                ))
            }
            "/api/v2/admin/integrity/repair" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let report = repair_referential_orphans(config)?;
                Ok(auth::v2_ok(report))
            }
            "/api/v2/admin/storage/pools" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(storage_pool_create(config, &user, body)?))
            }
            "/api/v2/admin/storage/pools/add-spare" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(storage_pool_operate(config, &user, "add-spare", body)?))
            }
            "/api/v2/admin/storage/pools/fail-device" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(storage_pool_operate(config, &user, "fail-device", body)?))
            }
            "/api/v2/admin/storage/pools/remove-device" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(storage_pool_operate(config, &user, "remove-device", body)?))
            }
            "/api/v2/admin/storage/pools/scrub" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(storage_pool_operate(config, &user, "scrub", body)?))
            }
            "/api/v2/admin/storage/pools/delete" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(storage_pool_delete(config, &user, body)?))
            }
            "/api/v2/admin/storage/pools/grow" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(storage_pool_grow(config, &user, body)?))
            }
            "/api/v2/admin/storage/pools/grow-preview" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(storage_pool_grow_preview(config, body)?))
            }
            "/api/v2/admin/storage/pools/attach" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(storage_pool_attach(config, &user, body)?))
            }
            "/api/v2/admin/storage/pools/detach" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                Ok(auth::v2_ok(storage_pool_detach(config, &user, body)?))
            }
            "/api/v2/admin/guest" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let enabled = body.get("enabled").and_then(Value::as_bool).context("invalid-guest-dto")?;
                let conn = db::open(&config.db)?;
                set_setting(&conn, "guest_access", if enabled { "1" } else { "0" })?;
                if !enabled {
                    conn.execute("UPDATE users SET session_epoch=session_epoch+1 WHERE username='guest'", [])?;
                    conn.execute(
                        "UPDATE sessions SET revoked=1 WHERE user_id IN (SELECT id FROM users WHERE username='guest')",
                        [],
                    )?;
                    audit_tx(&conn, Some(&user.id), "admin.guest.disabled", "", json!({}))?
                };
                Ok(auth::v2_ok(json!({"v":1,"enabled":enabled})))
            }
            "/api/v2/admin/users" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let username = body.get("username").and_then(Value::as_str).unwrap_or("");
                let password = body.get("password").and_then(Value::as_str).unwrap_or("");
                let role = body.get("role").and_then(Value::as_str).unwrap_or("user");
                if !USERNAME.is_match(username) {
                    return Ok(err("invalid-username", StatusCode::BAD_REQUEST));
                };
                if !matches!(role, "admin" | "user") {
                    bail!("invalid-user")
                };
                if let Err(e) = check_password(config, password, username) {
                    return Ok(auth::v2_error_details(
                        &e.to_string(),
                        StatusCode::BAD_REQUEST,
                        password_policy(config),
                    ));
                };
                let quota = body.get("quota_bytes").and_then(Value::as_i64).unwrap_or(if role == "admin" {
                    config.default_quota_admin as i64
                } else {
                    config.default_quota_user as i64
                });
                if quota <= 0 || quota % 1024 != 0 {
                    bail!("invalid-quota")
                };
                let id = uuid::Uuid::new_v4().to_string();
                let stage = config.root.join(".provisioning").join(&id);
                let home = config.root.join("homes").join(&id);
                fs::create_dir_all(stage.parent().unwrap())?;
                let mut b = fs::DirBuilder::new();
                b.mode(0o700);
                b.create(&stage)?;
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction()?;
                if tx.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created,password_changed,last_seen) VALUES(?,?,?,?,?,'active',0,0,?,?,?)",params![id,username,role,security::password_hash(password),quota,auth::now(),auth::now(),auth::now()]).is_err(){let _=fs::remove_dir_all(&stage);return Ok(err("username-exists",StatusCode::CONFLICT))};
                fs::rename(&stage, &home)?;
                audit_tx(
                    &tx,
                    Some(&user.id),
                    "admin.user.created",
                    &id,
                    json!({"username":username,"role":role,"quota_bytes":quota}),
                )?;
                tx.commit()?;
                Ok(auth::v2_json(StatusCode::CREATED, json!({"user":{"id":id,"username":username}})))
            }
            "/api/v2/admin/signups/decide" => {
                if user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let id = body.get("id").and_then(Value::as_str).unwrap_or("");
                let decision = body.get("decision").and_then(Value::as_str).unwrap_or("");
                if !matches!(decision, "approve" | "reject") {
                    bail!("invalid-signup-dto")
                };
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction()?;
                let row = tx
                    .query_row(
                        "SELECT username,password_verifier FROM signup_requests WHERE id=? AND state='pending'",
                        params![id],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                    )
                    .optional()?
                    .context("signup-not-found")?;
                if decision == "reject" {
                    tx.execute("UPDATE signup_requests SET state='rejected',decided=?,decided_by=? WHERE id=? AND state='pending'",params![auth::now(),user.id,id])?;
                    audit_tx(&tx, Some(&user.id), "signup.rejected", &row.0, json!({"signup_id":id}))?;
                    tx.commit()?;
                    return Ok(auth::v2_ok(json!({"v":1,"id":id,"state":"rejected"})));
                }
                if tx
                    .query_row("SELECT count(*) FROM users WHERE username=?", params![row.0], |r| r.get::<_, i64>(0))?
                    > 0
                {
                    return Ok(err("username-exists", StatusCode::CONFLICT));
                };
                let uid = uuid::Uuid::new_v4().to_string();
                let stage = config.root.join(".provisioning").join(&uid);
                let home = config.root.join("homes").join(&uid);
                fs::create_dir_all(stage.parent().unwrap())?;
                let mut b = fs::DirBuilder::new();
                b.mode(0o700);
                b.create(&stage)?;
                tx.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created,password_changed,last_seen) VALUES(?,?,'user',?,?,'active',0,0,?,?,?)",params![uid,row.0,row.1,config.default_quota_user as i64,auth::now(),auth::now(),auth::now()])?;
                tx.execute("UPDATE signup_requests SET state='approved',decided=?,decided_by=?,user_id=? WHERE id=? AND state='pending'",params![auth::now(),user.id,uid,id])?;
                fs::rename(stage, home)?;
                audit_tx(&tx, Some(&user.id), "signup.approved", &row.0, json!({"signup_id":id,"user_id":uid}))?;
                tx.commit()?;
                Ok(auth::v2_ok(json!({"v":1,"id":id,"state":"approved","user":{"id":uid,"username":row.0}})))
            }
            _ => Ok(err("not-found", StatusCode::NOT_FOUND)),
        }
    })();
    match result {
        Ok(r) => r,
        Err(e) => result_error(e),
    }
}

pub fn delete(config: &Config, headers: &HeaderMap, path: &str, query: &HashMap<String, String>) -> Response {
    if lifecycle::require_writable(config).is_err() {
        return err("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    let user = match auth::authenticate(config, headers, true, !path.starts_with("/api/v2/admin/"), path) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let result = (|| -> Result<Response> {
        if let Some(id) = path.strip_prefix("/api/v2/passkeys/") {
            if id.is_empty() || id.contains('/') {
                return Ok(err("not-found", StatusCode::NOT_FOUND));
            }
            let mut conn = db::open(&config.db)?;
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let token = headers.get("x-shnas-step-up").and_then(|value| value.to_str().ok()).unwrap_or("");
            crate::security_stepup::consume(&tx, config, &user, "passkey-revoke", id, token)?;
            let changed = tx.execute(
                "UPDATE passkeys SET revoked=1 WHERE id=? AND user_id=? AND revoked=0",
                params![id, user.id],
            )?;
            if changed == 0 {
                bail!("not-found")
            }
            crate::security_stepup::changed_factor(&tx, &user.id, Some(&user.sid))?;
            audit_tx(&tx, Some(&user.id), "security.passkey.revoked", id, json!({"passkey_id":id}))?;
            tx.commit()?;
            return Ok(auth::v2_ok(json!({"v":1,"revoked":true})));
        }
        if let Some(id) = path.strip_prefix("/api/v2/sessions/") {
            let conn = db::open(&config.db)?;
            let changed =
                conn.execute("UPDATE sessions SET revoked=1 WHERE id=? AND user_id=?", params![id, user.id])?;
            if changed == 0 {
                bail!("not-found")
            };
            audit_tx(&conn, Some(&user.id), "sessions.revoke", id, json!({}))?;
            return Ok(auth::v2_ok(json!({"revoked":true})));
        }
        if let Some(id) = path.strip_prefix("/api/v2/devices/") {
            let conn = db::open(&config.db)?;
            let a = conn.execute("UPDATE devices SET revoked=1 WHERE id=? AND user_id=?", params![id, user.id])?;
            let b =
                conn.execute("UPDATE sessions SET revoked=1 WHERE device_id=? AND user_id=?", params![id, user.id])?;
            if a + b == 0 {
                bail!("not-found")
            };
            audit_tx(&conn, Some(&user.id), "devices.revoke", id, json!({}))?;
            return Ok(auth::v2_ok(json!({"revoked":true})));
        }
        for prefix in ["/api/v2/groups/", "/api/v2/admin/groups/"] {
            if let Some(id) = path.strip_prefix(prefix) {
                if prefix.contains("admin") && user.role != "admin" {
                    return Ok(err("forbidden", StatusCode::FORBIDDEN));
                };
                let mut conn = db::open(&config.db)?;
                let owner: Option<String> =
                    conn.query_row("SELECT owner_id FROM groups WHERE id=?", params![id], |r| r.get(0)).optional()?;
                if owner.is_none() {
                    bail!("group-not-found")
                };
                if user.role != "admin" && owner.as_deref() != Some(&user.id) {
                    bail!("forbidden")
                };
                let tx = conn.transaction()?;
                tx.execute("DELETE FROM group_members WHERE group_id=?", params![id])?;
                tx.execute("DELETE FROM folder_grants WHERE subject_kind='group' AND subject_id=?", params![id])?;
                tx.execute("DELETE FROM groups WHERE id=?", params![id])?;
                audit_tx(&tx, Some(&user.id), "group.deleted", id, json!({"group_id":id}))?;
                tx.commit()?;
                return Ok(auth::v2_ok(json!({"v":1,"deleted":true})));
            }
        }
        if let Some(id) = path.strip_prefix("/api/v2/folders/") {
            require_folder_manage(config, &user, id)?;
            let force = query.get("force").is_some_and(|v| matches!(v.as_str(), "1" | "true" | "yes"));
            let mut conn = db::open(&config.db)?;
            let row = conn
                .query_row("SELECT name,storage FROM team_folders WHERE id=?", params![id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .optional()?
                .context("folder-not-found")?;
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let backup_scope = format!("team:{id}");
            crate::namespace_move::require_deletion_allowed(&tx, &backup_scope)?;
            let target = crate::namespace_move::namespace_root_in(&tx, config, &backup_scope, true)?;
            if target.is_dir()
                && !force
                && fs::read_dir(&target)?
                    .filter_map(Result::ok)
                    .any(|e| !e.file_name().to_string_lossy().starts_with('.'))
            {
                bail!("folder-not-empty")
            };
            let running: i64 = tx.query_row(
                "SELECT count(*) FROM backup_runs WHERE scope=? AND state='running'",
                params![backup_scope],
                |r| r.get(0),
            )?;
            if running != 0 {
                bail!("backup-run-in-progress")
            };
            let disabled = tx.execute(
                "UPDATE backup_schedules SET enabled=0,last_state='source-scope-deleted' WHERE scope=? AND deleted=0",
                params![backup_scope],
            )?;
            for table in ["file_catalog", "catalog_directories", "catalog_state", "content_identities", "core_events"] {
                tx.execute(&format!("DELETE FROM {table} WHERE namespace=?"), params![backup_scope])?;
            }
            for table in ["media_assets", "albums"] {
                tx.execute(&format!("DELETE FROM {table} WHERE scope=?"), params![backup_scope])?;
            }
            tx.execute("DELETE FROM folder_grants WHERE folder_id=?", params![id])?;
            crate::uploads::forget_folder(&tx, &backup_scope)?;
            tx.execute("DELETE FROM trash_journal WHERE scope=?", params![backup_scope])?;
            tx.execute("DELETE FROM team_folders WHERE id=?", params![id])?;
            crate::mutations::forget_quota_ledger(&tx, &format!("team:{id}"))?;
            audit_tx(
                &tx,
                Some(&user.id),
                "folder.deleted",
                &row.0,
                json!({"folder_id":id,"forced":force,"backup_schedules_disabled":disabled}),
            )?;
            tx.commit()?;
            let _ = fs::remove_dir_all(target);
            return Ok(auth::v2_ok(json!({"v":1,"id":id,"deleted":true,"backup_schedules_disabled":disabled})));
        }
        if let Some(uid) = path.strip_prefix("/api/v2/admin/users/").and_then(|v| v.strip_suffix("/purge")) {
            if user.role != "admin" {
                return Ok(err("forbidden", StatusCode::FORBIDDEN));
            };
            if uid == user.id {
                bail!("self-purge-unsupported")
            };
            let mut conn = db::open(&config.db)?;
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let namespace = format!("home:{uid}");
            crate::namespace_move::require_deletion_allowed(&tx, &namespace)?;
            let home = crate::namespace_move::namespace_root_in(&tx, config, &namespace, true)?;
            let target = tx
                .query_row("SELECT username,role,state FROM users WHERE id=?", params![uid], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
                })
                .optional()?
                .context("user-not-found")?;
            if target.1 == "admin"
                && tx.query_row(
                    "SELECT count(*) FROM users WHERE role='admin' AND state='active' AND id!=?",
                    params![uid],
                    |r| r.get::<_, i64>(0),
                )? < 1
            {
                bail!("last-active-admin")
            };
            let running_backups: i64 = tx.query_row(
                "SELECT count(*) FROM backup_runs WHERE scope='home' AND source_owner_id=? AND state='running'",
                params![uid],
                |r| r.get(0),
            )?;
            if running_backups != 0 {
                bail!("backup-run-in-progress")
            };
            let _=tx.execute("UPDATE backup_schedules SET enabled=0,last_state='source-owner-purged' WHERE scope='home' AND source_owner_id=? AND deleted=0",params![uid])?;
            let snapshots = {
                let mut q = tx.prepare("SELECT storage FROM snapshots WHERE owner_id=?")?;
                q.query_map(params![uid], |r| r.get::<_, String>(0))?.filter_map(Result::ok).collect::<Vec<_>>()
            };
            let statements = [
                "DELETE FROM sessions WHERE user_id=?",
                "DELETE FROM devices WHERE user_id=?",
                "DELETE FROM recovery_codes WHERE user_id=?",
                "DELETE FROM security_credentials WHERE user_id=?",
                "DELETE FROM passkeys WHERE user_id=?",
                "DELETE FROM encrypted_vault_items WHERE user_id=?",
                "DELETE FROM encrypted_vault_folders WHERE user_id=?",
                "DELETE FROM encrypted_vaults WHERE user_id=?",
                "DELETE FROM dav_passwords WHERE owner_id=?",
                "DELETE FROM smb_passwords WHERE owner_id=?",
                "DELETE FROM sftp_logins WHERE owner_id=?",
                "DELETE FROM sftp_keys WHERE owner_id=?",
                "DELETE FROM dav_locks WHERE owner_id=?",
                "DELETE FROM quota_reservations WHERE user_id=?",
                "DELETE FROM file_metadata WHERE owner_id=?",
                "DELETE FROM media_assets WHERE owner_id=?",
                "DELETE FROM media_index_outbox WHERE owner_id=?",
                // Their photos in shared folders are still there; the library looks for them again.
                "DELETE FROM catalog_consumers WHERE consumer='media' AND namespace<>'home:'||?",
                "DELETE FROM notification_config WHERE user_id=?",
                "DELETE FROM notification_events WHERE owner_id=?",
                "DELETE FROM group_members WHERE user_id=?",
                "DELETE FROM folder_grants WHERE subject_kind='user' AND subject_id=?",
                "DELETE FROM snapshot_schedules WHERE owner_id=?",
                "DELETE FROM snapshots WHERE owner_id=?",
                "DELETE FROM settings WHERE name='shared_ttl:'||?",
                "DELETE FROM trash_file_metadata WHERE owner_id=?",
                "DELETE FROM trash_media_assets WHERE owner_id=?",
                "DELETE FROM trash_shared_owners WHERE owner_id=?",
                "DELETE FROM shared_expiries WHERE owner_id=?",
                "DELETE FROM shared_path_owners WHERE owner_id=?",
                "DELETE FROM guest_file_credentials WHERE owner_id=?",
                "DELETE FROM trash_journal WHERE actor_id=?",
                "DELETE FROM trash WHERE owner_id=?",
                "DELETE FROM mutation_journal WHERE actor_id=?",
                "DELETE FROM upload_publications WHERE owner_id=?",
                "DELETE FROM upload_sessions WHERE owner_id=?",
                "DELETE FROM versions WHERE owner_id=?",
                "DELETE FROM shares WHERE owner_id=?",
                "DELETE FROM signup_requests WHERE user_id=?",
                "DELETE FROM user_usage WHERE user_id=?",
                "UPDATE worker_jobs SET submitter_id=NULL WHERE submitter_id=?",
                "UPDATE backup_schedules SET created_by=NULL WHERE created_by=?",
                "UPDATE restore_requests SET requested_by=NULL WHERE requested_by=?",
                "UPDATE backup_restore_drills SET requested_by=NULL WHERE requested_by=?",
                "UPDATE team_folders SET created_by=NULL WHERE created_by=?",
                "UPDATE audit_log SET actor_id=NULL WHERE actor_id=?",
            ];
            for sql in statements {
                let _ = tx.execute(sql, params![uid]);
            }
            tx.execute("DELETE FROM users WHERE id=?", params![uid])?;
            audit_tx(&tx, Some(&user.id), "admin.user.purged", &target.0, json!({"user_id":uid,"role":target.1}))?;
            tx.commit()?;
            for name in snapshots {
                let _ = crate::snapshots::remove_storage(config, &name);
            }
            let _ = fs::remove_dir_all(home);
            let _ = fs::remove_dir_all(config.root.join(".vaults").join(uid));
            return Ok(auth::v2_ok(json!({"v":1,"id":uid,"purged":true})));
        }
        if let Some(uid) = path.strip_prefix("/api/v2/admin/users/") {
            if user.role != "admin" {
                return Ok(err("forbidden", StatusCode::FORBIDDEN));
            };
            if uid.contains('/') {
                return Ok(err("not-found", StatusCode::NOT_FOUND));
            };
            if uid == user.id {
                bail!("self-retire-unsupported")
            };
            let mut conn = db::open(&config.db)?;
            let tx = conn.transaction()?;
            let target = tx
                .query_row("SELECT role,state FROM users WHERE id=?", params![uid], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .optional()?
                .context("user-not-found")?;
            if target.0 == "admin"
                && target.1 == "active"
                && tx.query_row("SELECT count(*) FROM users WHERE role='admin' AND state='active'", [], |r| {
                    r.get::<_, i64>(0)
                })? <= 1
            {
                bail!("last-active-admin")
            };
            tx.execute("UPDATE users SET state='retired',session_epoch=session_epoch+1 WHERE id=?", params![uid])?;
            tx.execute("UPDATE backup_schedules SET enabled=0,last_state='source-owner-retired' WHERE scope='home' AND source_owner_id=? AND deleted=0",params![uid])?;
            tx.execute("UPDATE sessions SET revoked=1 WHERE user_id=?", params![uid])?;
            tx.commit()?;
            return Ok(auth::v2_ok(json!({"retired":true})));
        }
        Ok(err("not-found", StatusCode::NOT_FOUND))
    })();
    match result {
        Ok(r) => r,
        Err(e) => result_error(e),
    }
}

pub fn patch_metadata(config: &Config, headers: &HeaderMap, raw_path: &str, body: &Value) -> Response {
    if lifecycle::require_writable(config).is_err() {
        return err("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    let user = match auth::authenticate(config, headers, true, true, "/api/v2/files/metadata") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let result = (|| -> Result<Response> {
        let scope = body.get("scope").and_then(Value::as_str).unwrap_or("home");
        let root = auth::scope_root(config, &user, scope)?;
        let path = raw_path.trim_start_matches('/').to_owned();
        let target = paths::user_path(&root, &path)?;
        if target.is_symlink() || !target.is_file() {
            bail!("file-not-found")
        };
        let sent = body.get("tags").and_then(Value::as_array).cloned();
        let tags = sent.clone().unwrap_or_default();
        if tags.len() > 20 || tags.iter().any(|v| v.as_str().is_none_or(|s| s.len() > 64)) {
            bail!("invalid-tags")
        };
        let tag_strings = tags.iter().filter_map(Value::as_str).collect::<Vec<_>>();
        let new_tags = sent.map(|_| serde_json::to_string(&tag_strings)).transpose()?;
        let new_favorite = body.get("favorite").and_then(Value::as_bool);
        let relative = files::rel(&target, &root)?;
        let conn = db::open(&config.db)?;
        let (tags, favorite) = conn.query_row(
            "INSERT INTO file_metadata(owner_id,scope,path,tags,favorite,accessed)
               VALUES(?1,?2,?3,COALESCE(?4,'[]'),COALESCE(?5,0),?6)
             ON CONFLICT(owner_id,scope,path) DO UPDATE
               SET tags=COALESCE(?4,tags),favorite=COALESCE(?5,favorite),accessed=?6
             RETURNING tags,favorite",
            params![user.id, scope, relative, new_tags, new_favorite, auth::now()],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
        )?;
        let tags: Value = serde_json::from_str(&tags).unwrap_or_else(|_| json!([]));
        audit_tx(&conn, Some(&user.id), "file.metadata", &relative, json!({}))?;
        Ok(auth::v2_ok(json!({"path":relative,"tags":tags,"favorite":favorite})))
    })();
    match result {
        Ok(r) => r,
        Err(e) => result_error(e),
    }
}

#[cfg(test)]
mod signup_privacy_tests {
    use super::*;
    #[test]
    fn signup_receipts_hide_existing_and_pending_names_without_overwriting() {
        let tmp = tempfile::tempdir().unwrap();
        let config = Config::test(tmp.path());
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES('privacy-user','existing','user','original-verifier',0,'active',0,0,1)",[]).unwrap();
        let password = "Long-Blue-River!875";
        let a = request_signup(&config, "EXISTING", password).unwrap();
        let b = request_signup(&config, "newperson", password).unwrap();
        let c = request_signup(&config, "NEWPERSON", "Different-Strong!903").unwrap();
        assert_eq!(a.len(), 32);
        assert_eq!(b.len(), 32);
        assert_eq!(c.len(), 32);
        assert_ne!(a, b);
        assert_ne!(b, c);
        let count: i64 = conn.query_row("SELECT count(*) FROM signup_requests", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 1);
        let verifier: String = conn
            .query_row("SELECT password_verifier FROM signup_requests WHERE username='newperson'", [], |r| r.get(0))
            .unwrap();
        assert!(security::verify_password(password, &verifier));
        assert!(!security::verify_password("Different-Strong!903", &verifier));
        let original: String =
            conn.query_row("SELECT password_verifier FROM users WHERE id='privacy-user'", [], |r| r.get(0)).unwrap();
        assert_eq!(original, "original-verifier");
    }
}

#[cfg(test)]
mod filtered_search_tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Config, auth::SessionUser, PathBuf) {
        let temporary = tempfile::tempdir().unwrap();
        let config = Config::test(temporary.path());
        db::initialize(&config).unwrap();
        db::open(&config.db).unwrap().execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES('u1','search-user','user','x',10485760,'active',0,0,1)",[]).unwrap();
        let user = crate::public_files::principal(&config, "u1", Some(0)).unwrap();
        let root = config.root.join("homes/u1");
        fs::create_dir_all(&root).unwrap();
        (temporary, config, user, root)
    }
    #[test]
    fn search_acl_matches_common_scope_rights_for_aliases_guests_and_admin_teams() {
        let (_temporary, config, user, _root) = fixture();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES('u2','other-owner','user','x',1,'active',0,0,1)",[]).unwrap();
        conn.execute(
            "INSERT INTO team_folders(id,name,storage,created,created_by) VALUES('t1','acl-team','t1',1,'u2')",
            [],
        )
        .unwrap();
        let compare = |principal: &auth::SessionUser| {
            for scope in ["home", "home:u1", "home:u2", "home:missing", "shared", "team:t1", "team:missing", "unknown"]
            {
                let filter = catalog::SearchFilter { user: principal, scope, tag: "", favorite: false };
                let mut sql = "SELECT count(*) FROM (SELECT ? AS namespace,'' AS path) f WHERE 1".to_owned();
                let mut values = vec![catalog::namespace(principal, scope).into()];
                catalog::append_search_filter(&mut sql, &mut values, Some(&filter)).unwrap();
                let allowed: bool = conn
                    .query_row(&sql, rusqlite::params_from_iter(values), |row| Ok(row.get::<_, i64>(0)? == 1))
                    .unwrap();
                assert_eq!(
                    allowed,
                    auth::scope_root_checked(&conn, &config, principal, scope, false).is_ok(),
                    "scope={scope}, snapshot guest={}",
                    principal.guest
                );
            }
        };
        compare(&user);
        conn.execute("UPDATE users SET role='admin' WHERE id='u1'", []).unwrap();
        compare(&user);
        conn.execute("INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES('t1','user','u1','read',1)",[]).unwrap();
        compare(&user);
        conn.execute("UPDATE users SET guest=1 WHERE id='u1'", []).unwrap();
        compare(&user);
        let mut guest = user.clone();
        guest.guest = true;
        compare(&guest);
        conn.execute(
            "INSERT INTO settings(name,value) VALUES('guest_access','1') ON CONFLICT(name) DO UPDATE SET value='1'",
            [],
        )
        .unwrap();
        compare(&guest);
        conn.execute("UPDATE users SET session_epoch=1 WHERE id='u1'", []).unwrap();
        compare(&guest);
    }
    #[test]
    fn favorite_and_tag_filter_precede_each_source_limit() {
        let (_temporary, config, user, root) = fixture();
        for index in 0..101 {
            fs::write(root.join(format!("needle-{index:03}.txt")), b"needle body").unwrap();
        }
        catalog::reconcile_namespace(&config, "home:u1", &root).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO file_metadata(owner_id,scope,path,tags,favorite,accessed) VALUES('u1','home','needle-100.txt','[\"업무\"]',1,7)",[]).unwrap();
        assert_eq!(
            search_files(&config, &user, "home", &root, "needle", 100, "업무", true)
                .unwrap()
                .iter()
                .map(|value| value["path"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["needle-100.txt"]
        );
        conn.execute("UPDATE fulltext_documents SET status='ready',body='needle body'", []).unwrap();
        assert_eq!(search_files(&config, &user, "home", &root, "needle", 100, "업무", true).unwrap().len(), 1);
        let filter = catalog::SearchFilter { user: &user, scope: "home", tag: "업무", favorite: true };
        assert_eq!(fulltext::status_filtered(&config, "home:u1", Some(&filter)).unwrap()["ready"], 1);
    }
    #[test]
    fn later_candidates_fill_results_after_stale_paths_and_merge_by_file_id() {
        let (_temporary, config, user, root) = fixture();
        for index in 0..70 {
            fs::write(root.join(format!("needle-{index:03}.txt")), b"needle payload").unwrap();
        }
        catalog::reconcile_namespace(&config, "home:u1", &root).unwrap();
        db::open(&config.db)
            .unwrap()
            .execute("UPDATE fulltext_documents SET status='ready',body='needle payload'", [])
            .unwrap();
        for index in 0..40 {
            fs::remove_file(root.join(format!("needle-{index:03}.txt"))).unwrap();
        }
        let hits = search_files(&config, &user, "home", &root, "needle", 20, "", false).unwrap();
        assert_eq!(hits.len(), 20);
        assert_eq!(hits.iter().map(|value| value["file_id"].as_str().unwrap()).collect::<BTreeSet<_>>().len(), 20);
        assert!(hits.iter().all(|value| value["path"].as_str().unwrap() >= "needle-040.txt"));
    }
    #[test]
    fn team_grant_revocation_hides_results_counts_snippets_and_tags() {
        let (_temporary, config, user, _root) = fixture();
        let root = config.root.join("teams/t1");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("needle.txt"), b"sensitive needle").unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES('u2','team-owner','user','x',10485760,'active',0,0,1)",[]).unwrap();
        conn.execute(
            "INSERT INTO team_folders(id,name,storage,created,created_by) VALUES('t1','team-one','t1',1,'u2')",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO groups(id,name,created,owner_id) VALUES('g1','search-group',1,'u1')", []).unwrap();
        conn.execute("INSERT INTO group_members(group_id,user_id,added) VALUES('g1','u1',1)", []).unwrap();
        conn.execute("INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES('t1','group','g1','read',1)",[]).unwrap();
        catalog::reconcile_namespace(&config, "team:t1", &root).unwrap();
        conn.execute(
            "UPDATE fulltext_documents SET status='ready',body='sensitive needle' WHERE namespace='team:t1'",
            [],
        )
        .unwrap();
        let filter = catalog::SearchFilter { user: &user, scope: "team:t1", tag: "", favorite: false };
        assert_eq!(search_files(&config, &user, "team:t1", &root, "needle", 10, "", false).unwrap().len(), 1);
        conn.execute("DELETE FROM group_members WHERE group_id='g1' AND user_id='u1'", []).unwrap();
        assert!(
            search_files(&config, &user, "team:t1", &root, "needle", 10, "", false)
                .unwrap_err()
                .to_string()
                .contains("forbidden")
        );
        assert_eq!(fulltext::status_filtered(&config, "team:t1", Some(&filter)).unwrap(), json!({}));
        assert!(visible_tags(&config, &user, "team:t1").is_err());
        assert!(fulltext::search_in(&conn, "team:t1", "needle", Some(&filter), 100, 0).unwrap().is_empty());
    }
    #[test]
    fn recent_metadata_pages_continue_after_removed_files_and_honor_epoch() {
        let (_temporary, config, user, root) = fixture();
        let conn = db::open(&config.db).unwrap();
        for index in 0..50 {
            let path = format!("item-{index:03}.txt");
            fs::write(root.join(&path), b"data").unwrap();
            conn.execute(
                "INSERT INTO file_metadata(owner_id,scope,path,tags,favorite,accessed) VALUES('u1','home',?,'[]',0,?)",
                params![path, 100 - index],
            )
            .unwrap();
            if index < 35 {
                fs::remove_file(root.join(path)).unwrap();
            }
        }
        let recent = recent_files(&config, &user, "home", &root, 10, false).unwrap();
        assert_eq!(recent.len(), 10);
        assert_eq!(recent[0]["path"], "item-035.txt");
        conn.execute("UPDATE users SET session_epoch=session_epoch+1 WHERE id='u1'", []).unwrap();
        assert!(recent_files(&config, &user, "home", &root, 10, false).is_err());
    }
}
