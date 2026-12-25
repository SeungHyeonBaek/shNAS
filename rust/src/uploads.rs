use crate::{
    auth::{self, SessionUser},
    catalog,
    config::Config,
    content_identity, db, files, media, mutations, paths, perf, security, sync_catalog,
};
use anyhow::{Context, Result, bail};
use axum::{body::Body, http::HeaderMap};
use futures_util::StreamExt;
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

const UPLOAD_PART_MIN: u64 = 4 * 1024 * 1024;
const UPLOAD_PART_MAX: u64 = 32 * 1024 * 1024;
/// Bytes coalesced in memory before one `write` syscall reaches the payload file.
///
/// Axum hands the request body to us in whatever frames the peer and hyper
/// produced. Real clients routinely emit 8-64 KiB frames, so writing every
/// frame straight through issues one syscall per frame: a 256 MiB upload cost
/// up to ~32k `write` calls. Buffering 4 MiB per write cuts that by two to
/// three orders of magnitude. On NVMe a 1 GiB PUT measured about 890 MB/s at
/// 4 MiB against about 760 MB/s at 512 KiB; peak memory stays 4 MiB per upload.
///
/// Durability is unchanged: the buffer is always flushed before the
/// `sync_data` that establishes data durability, so a caller that observes
/// success still observes durable bytes.
const UPLOAD_WRITE_BUFFER_BYTES: usize = 4 * 1024 * 1024;
const TERMINAL_UPLOAD_RETENTION_SECONDS: i64 = 7 * 24 * 60 * 60;
static CONTENT_RANGE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^bytes (\d+)-(\d+)/(\d+)$").unwrap());
static MEDIA_SUFFIXES: &[&str] =
    &["jpg", "jpeg", "png", "webp", "heic", "heif", "dng", "mp4", "mov", "m4v", "3gp", "3gpp", "webm", "mkv"];

#[derive(Clone, Debug)]
pub struct UploadSession {
    pub id: String,
    pub owner_id: String,
    pub scope: String,
    pub path: String,
    pub name: String,
    pub total_bytes: u64,
    pub received_bytes: u64,
    pub state: String,
    pub expires: i64,
    pub reservation_id: Option<String>,
    pub approved: bool,
    pub lease_token: Option<String>,
    pub quota_owner_id: Option<String>,
    pub generation: i64,
    pub finalizing: bool,
    pub final_path: Option<String>,
    pub lease_fence: i64,
    pub artifact_sha256: Option<String>,
    pub artifact_bytes: Option<u64>,
    pub retain_seconds: u64,
    pub guest_file_verifier: Option<String>,
    pub part_size: u64,
    pub media_sha256: Option<String>,
    pub media_captured_at: Option<i64>,
    pub media_mime: String,
}

fn session_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<UploadSession> {
    Ok(UploadSession {
        id: row.get("id")?,
        owner_id: row.get("owner_id")?,
        scope: row.get("scope")?,
        path: row.get("path")?,
        name: row.get("name")?,
        total_bytes: row.get::<_, i64>("total_bytes")?.max(0) as u64,
        received_bytes: row.get::<_, i64>("received_bytes")?.max(0) as u64,
        state: row.get("state")?,
        expires: row.get("expires")?,
        reservation_id: row.get("reservation_id")?,
        approved: row.get::<_, i64>("approved")? != 0,
        lease_token: row.get("lease_token")?,
        quota_owner_id: row.get("quota_owner_id")?,
        generation: row.get("generation")?,
        finalizing: row.get::<_, i64>("finalizing")? != 0,
        final_path: row.get("final_path")?,
        lease_fence: row.get("lease_fence")?,
        artifact_sha256: row.get("artifact_sha256")?,
        artifact_bytes: row.get::<_, Option<i64>>("artifact_bytes")?.map(|v| v.max(0) as u64),
        retain_seconds: row.get::<_, i64>("retain_seconds")?.max(0) as u64,
        guest_file_verifier: row.get("guest_file_verifier")?,
        part_size: row.get::<_, i64>("part_size")?.max(0) as u64,
        media_sha256: row.get("media_sha256")?,
        media_captured_at: row.get("media_captured_at")?,
        media_mime: row.get("media_mime")?,
    })
}

pub fn feature_enabled(config: &Config, name: &str) -> Result<bool> {
    let conn = db::open(&config.db)?;
    Ok(conn
        .query_row("SELECT enabled FROM feature_flags WHERE name=?", params![name], |r| r.get::<_, i64>(0))
        .optional()?
        .is_some_and(|v| v != 0))
}

pub fn require_resumable(config: &Config) -> Result<()> {
    if !feature_enabled(config, "resumable_upload")? {
        bail!("feature-disabled")
    }
    Ok(())
}

const CONFLICT_ENTRY_LIMIT: usize = 50_000;

fn conflict_entries(body: &Value, resolve: bool) -> Result<(String, Vec<(String, String)>)> {
    let object = body.as_object().context("invalid-upload-conflicts-dto")?;
    let expected = if resolve { 4 } else { 3 };
    if object.len() != expected
        || object.get("v").and_then(Value::as_i64) != Some(1)
        || object.get("scope").and_then(Value::as_str).is_none()
    {
        bail!("invalid-upload-conflicts-dto")
    }
    if resolve && object.get("policy").and_then(Value::as_str) != Some("overwrite") {
        bail!("invalid-upload-conflicts-dto")
    }
    let entries = object.get("entries").and_then(Value::as_array).context("invalid-upload-conflicts-dto")?;
    if entries.len() > CONFLICT_ENTRY_LIMIT {
        bail!("upload-conflicts-too-many")
    }
    let scope = object["scope"].as_str().unwrap().to_owned();
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let value = entry.as_object().context("invalid-upload-conflicts-dto")?;
        if value.len() != 2
            || value.get("path").and_then(Value::as_str).is_none()
            || value.get("name").and_then(Value::as_str).is_none()
        {
            bail!("invalid-upload-conflicts-dto")
        }
        let raw_path = value["path"].as_str().unwrap();
        let name = value["name"].as_str().unwrap();
        paths::valid_name(name)?;
        out.push((raw_path.to_owned(), name.to_owned()));
    }
    Ok((scope, out))
}

fn conflict_kind(meta: &fs::Metadata) -> &'static str {
    if meta.file_type().is_symlink() {
        "symlink"
    } else if meta.is_dir() {
        "directory"
    } else {
        "file"
    }
}

// Return the first existing non-directory component, or the existing final
// target. A folder upload can otherwise fail with ENOTDIR before the client
// gets a chance to choose what to do with the conflicting ancestor.
fn existing_conflict_target(root: &Path, raw_path: &str, name: &str) -> Result<Option<(PathBuf, &'static str)>> {
    let mut current = root.to_path_buf();
    for component in Path::new(raw_path).components() {
        match component {
            Component::Normal(value) => {
                let part = value.to_str().context("invalid-upload-conflicts-dto")?;
                paths::valid_name(part)?;
                current.push(part);
                match fs::symlink_metadata(&current) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() || !meta.is_dir() {
                            return Ok(Some((current, conflict_kind(&meta))));
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                    Err(error) => return Err(error.into()),
                }
            }
            Component::CurDir => {}
            _ => bail!("invalid-upload-conflicts-dto"),
        }
    }
    current.push(paths::valid_name(name)?);
    match fs::symlink_metadata(&current) {
        Ok(meta) => Ok(Some((current, conflict_kind(&meta)))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn upload_target_path(root: &Path, raw_path: &str, name: &str) -> Result<PathBuf> {
    if paths::former_vault_address(raw_path) {
        bail!("reserved-path")
    }
    let parent = paths::user_path(root, raw_path)?;
    let target = parent.join(paths::valid_name(name)?);
    if paths::reserved_scope_path(target.strip_prefix(root)?) {
        bail!("reserved-path")
    }
    Ok(target)
}

/// The folder and the name as they are to be stored; see `names::settled`.
fn settled(root: &Path, raw_path: &str, name: &str) -> (String, String) {
    let folder = crate::names::settled(root, raw_path);
    let whole = crate::names::settled(root, &format!("{folder}/{name}"));
    (folder, whole.rsplit('/').next().unwrap_or(name).to_owned())
}

pub fn conflicts(config: &Config, user: &SessionUser, body: &Value) -> Result<Value> {
    require_resumable(config)?;
    let (scope, entries) = conflict_entries(body, false)?;
    let root = auth::scope_root(config, user, &scope)?;
    mutations::require_scope_write(config, user, &scope)?;
    let mut found = Vec::new();
    for (raw_path, name) in entries {
        upload_target_path(&root, &raw_path, &name)?;
        let (path, title) = settled(&root, &raw_path, &name);
        if let Some((_, kind)) = existing_conflict_target(&root, &path, &title)? {
            found.push(json!({"path":raw_path,"name":name,"kind":kind}));
        }
    }
    Ok(json!({"v":1,"conflicts":found}))
}

pub fn resolve_conflicts(config: &Config, user: &SessionUser, body: &Value) -> Result<Value> {
    require_resumable(config)?;
    let (scope, entries) = conflict_entries(body, true)?;
    if user.guest {
        bail!("guest-file-password-required")
    }
    let root = auth::scope_root(config, user, &scope)?;
    mutations::require_scope_write(config, user, &scope)?;
    let mut targets = Vec::new();
    for (raw_path, name) in entries {
        upload_target_path(&root, &raw_path, &name)?;
        let (raw_path, name) = settled(&root, &raw_path, &name);
        if let Some((target, _)) = existing_conflict_target(&root, &raw_path, &name)? {
            let meta = fs::symlink_metadata(&target)?;
            if meta.file_type().is_symlink() {
                bail!("symlink-mutation-forbidden")
            }
            let relative = files::rel(&target, &root)?;
            mutations::require_shared_owner(config, user, &scope, &relative, meta.is_dir())?;
            if !targets.iter().any(|existing: &PathBuf| existing == &target) {
                targets.push(target);
            }
        }
    }
    let mut resolved = 0u64;
    let mut missing = 0u64;
    for target in targets {
        if fs::symlink_metadata(&target).is_err() {
            missing += 1;
            continue;
        }
        mutations::delete(config, user, &scope, &root, &target)?;
        resolved += 1;
    }
    Ok(json!({"v":1,"resolved":resolved,"missing":missing}))
}

// Guest accounts may be shared by unrelated browsers. Bind opaque upload IDs
// to the authenticated session, not merely the shared guest user ID. The HMAC
// does not disclose the session cookie. No database schema change is required;
// legacy unbound guest uploads fail closed and expire through normal cleanup.
fn guest_upload_prefix(config: &Config, user: &SessionUser) -> String {
    let mut message = b"shnas/guest-upload-owner/v1\0".to_vec();
    message.extend_from_slice(user.sid.as_bytes());
    format!("g1_{}_", hex::encode(security::hmac_sha256(config.secret.as_ref().as_slice(), &message)))
}
fn guest_owns_upload(config: &Config, user: &SessionUser, id: &str) -> bool {
    !user.guest || (!user.sid.is_empty() && id.starts_with(&guest_upload_prefix(config, user)))
}
fn new_upload_id(config: &Config, user: &SessionUser) -> Result<String> {
    if user.guest && user.sid.is_empty() {
        bail!("authentication-required")
    }
    let random = security::random_token(24);
    Ok(if user.guest { format!("{}{random}", guest_upload_prefix(config, user)) } else { random })
}
fn scoped_upload_key(config: &Config, user: &SessionUser, key: &str) -> String {
    if !user.guest || key.is_empty() {
        return key.to_owned();
    }
    let mut message = b"shnas/guest-upload-idempotency/v1\0".to_vec();
    message.extend_from_slice(user.sid.as_bytes());
    message.push(0);
    message.extend_from_slice(key.as_bytes());
    format!("g1:{}", hex::encode(security::hmac_sha256(config.secret.as_ref().as_slice(), &message)))
}
fn query_session(config: &Config, conn: &Connection, user: &SessionUser, id: &str) -> Result<Option<UploadSession>> {
    if !guest_owns_upload(config, user, id) {
        return Ok(None);
    }
    Ok(conn
        .query_row("SELECT * FROM upload_sessions WHERE id=? AND owner_id=?", params![id, user.id], session_from_row)
        .optional()?)
}

// Called inside the same IMMEDIATE transaction as the session INSERT. These
// budgets survive restarts and cannot be multiplied by concurrent create calls.
// Guest aggregate capacity is independent of new guest cookies or accounts.
const UPLOAD_ACTIVE_GLOBAL: i64 = 256;
const UPLOAD_ACTIVE_USER: i64 = 32;
const UPLOAD_ACTIVE_GUEST_GLOBAL: i64 = 64;
const UPLOAD_ACTIVE_GUEST_SESSION: i64 = 8;
fn check_upload_capacity(config: &Config, conn: &Connection, user: &SessionUser, now: i64) -> Result<()> {
    let (all,own,guests,session):(i64,i64,i64,i64)=conn.query_row(
        "SELECT COUNT(*),COALESCE(SUM(s.owner_id=?1),0),COALESCE(SUM(u.guest!=0),0),COALESCE(SUM(s.owner_id=?1 AND substr(s.id,1,length(?2))=?2),0) FROM upload_sessions s JOIN users u ON u.id=s.owner_id WHERE s.state IN ('created','uploading') AND (s.expires>?3 OR s.finalizing!=0 OR s.lease_expires>?3)",
        params![user.id,guest_upload_prefix(config,user),now],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    if all >= UPLOAD_ACTIVE_GLOBAL
        || (user.guest && (guests >= UPLOAD_ACTIVE_GUEST_GLOBAL || session >= UPLOAD_ACTIVE_GUEST_SESSION))
        || (!user.guest && own >= UPLOAD_ACTIVE_USER)
    {
        bail!("upload-capacity-exceeded")
    }
    Ok(())
}

pub fn status(config: &Config, user: &SessionUser, id: &str, parts: bool) -> Result<Value> {
    require_resumable(config)?;
    let conn = db::open(&config.db)?;
    let row = query_session(config, &conn, user, id)?.context("upload-session-not-found")?;
    if parts {
        let root = auth::scope_root(config, user, &row.scope)?;
        let received = if row.part_size > 0 { parallel_received(config, &row, &root)? } else { Vec::new() };
        let received_bytes = if row.part_size > 0 {
            received.iter().map(|&index| parallel_expected(&row, index).map(|(_, n)| n).unwrap_or(0)).sum()
        } else {
            row.received_bytes
        };
        Ok(
            json!({"v":1,"id":row.id,"received_bytes":received_bytes,"total_bytes":row.total_bytes,"state":row.state,"expires":row.expires,"part_size":row.part_size,"received_parts":received}),
        )
    } else {
        Ok(
            json!({"v":1,"id":row.id,"received_bytes":row.received_bytes,"total_bytes":row.total_bytes,"state":row.state,"expires":row.expires}),
        )
    }
}

// A create response can be lost after the server has committed the session.
// Clients retain their idempotency key, so let the owner recover the remote
// id before removing a failed local queue row and its quota reservation.
pub fn lookup(config: &Config, user: &SessionUser, key: &str) -> Result<Value> {
    require_resumable(config)?;
    if key.is_empty() || key.len() > 128 || key.contains('\0') {
        bail!("invalid-resumable-dto")
    }
    let key = scoped_upload_key(config, user, key);
    let conn = db::open(&config.db)?;
    let row = conn
        .query_row(
            "SELECT id,state,expires,total_bytes FROM upload_sessions WHERE owner_id=? AND idempotency_key=?",
            params![user.id, key],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)),
        )
        .optional()?;
    let row = row.filter(|(id, _, _, _)| guest_owns_upload(config, user, id));
    match row {
        Some((id, state, expires, total)) => Ok(
            json!({"v":1,"found":true,"id":id,"state":state,"expires":expires,"total_bytes":total.max(0) as u64,"upload_url":format!("/api/v2/uploads/resumable/{id}")}),
        ),
        None => Ok(json!({"v":1,"found":false})),
    }
}

fn validate_create_dto(object: &Map<String, Value>) -> Result<()> {
    let required = ["v", "scope", "path", "name", "total_bytes"];
    if required.iter().any(|key| !object.contains_key(*key)) {
        bail!("invalid-resumable-dto")
    }
    let allowed = [
        "v",
        "scope",
        "path",
        "name",
        "total_bytes",
        "idempotency_key",
        "retain_seconds",
        "guest_file_password",
        "part_size",
        "media_sha256",
        "media_captured_at",
        "media_mime",
    ];
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        bail!("invalid-resumable-dto")
    }
    if object.get("v").and_then(Value::as_i64) != Some(1) {
        bail!("invalid-resumable-dto")
    }
    Ok(())
}

fn guest_upload_verifier(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    object: &Map<String, Value>,
) -> Result<Option<String>> {
    if !user.guest {
        if object.contains_key("guest_file_password") {
            bail!("invalid-resumable-dto")
        }
        return Ok(None);
    }
    if scope != "shared" {
        bail!("guest-scope-forbidden")
    }
    let password = object.get("guest_file_password").and_then(Value::as_str).context("guest-file-password-required")?;
    security::guest_file_password_verifier(&config.secret, password).map(Some).context("invalid-guest-file-password")
}

fn media_create_metadata(
    object: &Map<String, Value>,
    scope: &str,
    name: &str,
    total: u64,
) -> Result<(Option<String>, Option<i64>, String)> {
    let raw_sha = object.get("media_sha256").and_then(Value::as_str).map(str::trim).filter(|value| !value.is_empty());
    let captured = object.get("media_captured_at").and_then(Value::as_i64);
    let mime = object.get("media_mime").and_then(Value::as_str).unwrap_or("").trim().to_owned();
    if raw_sha.is_none() && captured.is_none() && mime.is_empty() {
        return Ok((None, None, String::new()));
    }
    validate_media_create_values(raw_sha, captured, &mime, scope, name, total)
}

fn validate_media_create_values(
    raw_sha: Option<&str>,
    captured: Option<i64>,
    mime: &str,
    scope: &str,
    name: &str,
    total: u64,
) -> Result<(Option<String>, Option<i64>, String)> {
    if scope != "home" || total == 0 {
        bail!("invalid-resumable-dto")
    }
    let suffix = Path::new(name).extension().and_then(|value| value.to_str()).unwrap_or("").to_ascii_lowercase();
    if !MEDIA_SUFFIXES.contains(&suffix.as_str()) {
        bail!("unsupported-media")
    }
    let sha = raw_sha.context("invalid-media-sha256")?.to_ascii_lowercase();
    if sha.len() != 64 || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        bail!("invalid-media-sha256")
    }
    if captured.is_some_and(|value| value <= 0 || value > auth::now() + 86_400) {
        bail!("invalid-media-captured-at")
    }
    if mime.len() > 128 || mime.chars().any(|value| value.is_control()) {
        bail!("invalid-media-mime")
    }
    Ok((Some(sha), captured, mime.to_owned()))
}

fn ensure_destination(root: &Path, raw_path: &str) -> Result<PathBuf> {
    let relative = Path::new(raw_path);
    if relative.is_absolute() {
        bail!("invalid-upload-destination")
    }
    for component in relative.components() {
        match component {
            Component::Normal(name) => {
                let text = name.to_str().context("invalid-upload-destination")?;
                paths::valid_name(text)?;
            }
            Component::CurDir => {}
            _ => bail!("invalid-upload-destination"),
        }
    }
    let destination = paths::user_path(root, raw_path)?;
    paths::create_user_directories(root, raw_path, 0o770)?;
    let meta = fs::symlink_metadata(&destination)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        bail!("invalid-upload-destination")
    }
    Ok(destination)
}

// A previous create can commit its session and reservation before the client
// receives the response. Reclaim that exact, inactive destination before
// reserving quota for the replacement. Otherwise the old reservation is still
// counted and the replacement can fail with quota-exceeded forever.
fn reclaim_stale_destination(
    config: &Config,
    root: &Path,
    user: &SessionUser,
    scope: &str,
    raw_path: &str,
    name: &str,
    now: i64,
) -> Result<()> {
    let mut conn = db::open(&config.db)?;
    let stale = {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let row=tx.query_row(
            "SELECT id,received_bytes,expires,lease_expires,reservation_id,finalizing FROM upload_sessions WHERE owner_id=? AND scope=? AND path=? AND name=? AND state IN ('created','uploading') LIMIT 1",
            params![user.id,scope,raw_path,name],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,Option<String>>(4)?,r.get::<_,i64>(5)?)),
        ).optional()?;
        let Some((id, received, expires, lease_expires, reservation_id, finalizing)) = row else {
            tx.commit()?;
            return Ok(());
        };
        if auth::scope_root_checked(&tx, config, user, scope, true)? != root {
            bail!("namespace-location-identity-changed")
        }
        if !guest_owns_upload(config, user, &id) && expires > now {
            bail!("upload-destination-busy")
        }
        if finalizing != 0
            || crate::sync_replace::pending_in(&tx, &id)?
            || !(expires <= now || (received == 0 && lease_expires <= now))
        {
            tx.commit()?;
            return Ok(());
        }
        let changed=tx.execute(
            "UPDATE upload_sessions SET state='revoked',reservation_id=NULL,lease_token=NULL,lease_expires=0,lease_fence=lease_fence+1,generation=generation+1,updated=? WHERE id=? AND state IN ('created','uploading') AND finalizing=0",
            params![now,id],
        )?;
        if changed == 0 {
            tx.rollback()?;
            return Ok(());
        }
        if let Some(rid) = reservation_id.as_deref() {
            tx.execute("DELETE FROM quota_reservations WHERE id=?", params![rid])?;
        }
        tx.commit()?;
        Some(id)
    };
    if let Some(id) = stale {
        if let Ok(uploads) = uploads_root(root) {
            let _ = fs::remove_file(uploads.join(format!("{id}.part")));
        }
        remove_parallel_state(root, &id);
    }
    Ok(())
}

fn clamp_shared_ttl(config: &Config, value: Option<i64>) -> Result<u64> {
    let Some(value) = value else { return Ok(0) };
    if value < 60 || value > config.shared_ttl_max {
        bail!("invalid-shared-ttl")
    }
    Ok(value as u64)
}

fn duplicate_media_session(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    raw_path: &str,
    name: &str,
    total: u64,
    key: &str,
    sha256: &str,
    captured_at: Option<i64>,
    mime: &str,
) -> Result<Option<Value>> {
    if !feature_enabled(config, "media")? {
        return Ok(None);
    }
    let Some(existing_path) = media::duplicate(config, user, scope, sha256, total)? else { return Ok(None) };
    let ident = new_upload_id(config, user)?;
    let now = auth::now();
    let expires = now + config.session_ttl.min(86_400);
    let key_value = if key.is_empty() { None } else { Some(key.to_owned()) };
    let conn = db::open(&config.db)?;
    conn.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,idempotency_key,final_path,artifact_sha256,artifact_bytes,media_sha256,media_captured_at,media_mime) VALUES(?,?,?,?,?,?,?,'complete',?,?,?,?,?,?,?,?,?,?)",params![ident,user.id,scope,raw_path,name,total as i64,total as i64,expires,now,now,key_value,existing_path,sha256,total as i64,sha256,captured_at,mime])?;
    Ok(Some(
        json!({"v":1,"id":ident,"expires":expires,"upload_url":format!("/api/v2/uploads/resumable/{ident}"),"state":"complete","path":existing_path,"duplicate":true}),
    ))
}

pub fn create(config: &Config, user: &SessionUser, body: &Value) -> Result<Value> {
    require_resumable(config)?;
    let object = body.as_object().context("invalid-resumable-dto")?;
    validate_create_dto(object)?;
    let scope = object.get("scope").and_then(Value::as_str).context("invalid-resumable-dto")?;
    let raw_path = object.get("path").and_then(Value::as_str).context("invalid-resumable-dto")?;
    let name = object.get("name").and_then(Value::as_str).context("invalid-resumable-dto")?;
    paths::valid_name(name)?;
    let total = object.get("total_bytes").and_then(Value::as_u64).context("invalid-resumable-dto")?;
    if total > config.max_upload {
        bail!("invalid-resumable-dto")
    }
    let guest_file_verifier = guest_upload_verifier(config, user, scope, object)?;
    let (media_sha256, media_captured_at, media_mime) = media_create_metadata(object, scope, name, total)?;
    let mut part_size = object.get("part_size").and_then(Value::as_u64).unwrap_or(0);
    if part_size != 0 && !(UPLOAD_PART_MIN..=UPLOAD_PART_MAX).contains(&part_size) {
        bail!("invalid-upload-part-size")
    }
    if total == 0 {
        part_size = 0
    }
    let key = object.get("idempotency_key").and_then(Value::as_str).unwrap_or("");
    if key.len() > 128 || key.contains('\0') {
        bail!("invalid-resumable-dto")
    }
    if user.guest && user.sid.is_empty() {
        bail!("authentication-required")
    }
    let scoped_key = scoped_upload_key(config, user, key);
    let key = scoped_key.as_str();
    let root = auth::scope_write_root(config, user, scope)?;
    mutations::require_scope_write(config, user, scope)?;
    // Validate the path now, but do not create directories before quota/capacity admission.
    upload_target_path(&root, raw_path, name)?;
    let (raw_path, name) = settled(&root, raw_path, name);
    let (raw_path, name) = (raw_path.as_str(), name.as_str());
    let retain = if scope == "shared" {
        clamp_shared_ttl(config, object.get("retain_seconds").and_then(Value::as_i64))?
    } else {
        0
    };
    let conn = db::open(&config.db)?;
    if !key.is_empty() {
        if let Some(old) = conn
            .query_row(
                "SELECT * FROM upload_sessions WHERE owner_id=? AND idempotency_key=?",
                params![user.id, key],
                session_from_row,
            )
            .optional()?
        {
            if !guest_owns_upload(config, user, &old.id) {
                bail!("idempotency-conflict")
            }
            if old.scope != scope
                || old.path != raw_path
                || old.name != name
                || old.total_bytes != total
                || old.guest_file_verifier != guest_file_verifier
                || old.media_sha256 != media_sha256
                || old.media_captured_at != media_captured_at
                || old.media_mime != media_mime
            {
                bail!("idempotency-conflict")
            }
            return Ok(
                json!({"v":1,"id":old.id,"expires":old.expires,"upload_url":format!("/api/v2/uploads/resumable/{}",old.id)}),
            );
        }
    }
    drop(conn);
    if let Some(sha256) = media_sha256.as_deref() {
        if let Some(response) = duplicate_media_session(
            config,
            user,
            scope,
            raw_path,
            name,
            total,
            key,
            sha256,
            media_captured_at,
            &media_mime,
        )? {
            return Ok(response);
        }
    }
    reclaim_stale_destination(config, &root, user, scope, raw_path, name, auth::now())?;
    let quota_owner = mutations::quota_owner_id(user, scope).unwrap_or_else(|| user.id.clone());
    let reservation = mutations::check_quota(config, Some(&quota_owner), &root, scope, total)?;
    let ident = new_upload_id(config, user)?;
    let now = auth::now();
    let expires = now + config.session_ttl.min(86_400);
    let inserted = (|| -> Result<()> {
        // Serialize session creation up front instead of letting concurrent
        // deferred transactions collide during their read-to-write upgrade.
        let mut conn = db::open(&config.db)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(stale)=tx.query_row("SELECT id,received_bytes,expires,lease_expires,finalizing,reservation_id FROM upload_sessions WHERE owner_id=? AND scope=? AND path=? AND name=? AND state IN ('created','uploading')",params![user.id,scope,raw_path,name],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,r.get::<_,Option<String>>(5)?))).optional()?{
            if !guest_owns_upload(config,user,&stale.0)&&stale.2>now{bail!("upload-destination-busy")}
            let reclaimable=stale.2<=now||(stale.1==0&&stale.3<=now);
            if stale.4!=0||crate::sync_replace::pending_in(&tx,&stale.0)?||!reclaimable{bail!("upload-destination-busy")}
            tx.execute("UPDATE upload_sessions SET state='revoked',reservation_id=NULL,lease_token=NULL,lease_expires=0,lease_fence=lease_fence+1,generation=generation+1,updated=? WHERE id=? AND finalizing=0",params![now,stale.0])?;
            if let Some(rid)=stale.5.as_deref(){tx.execute("DELETE FROM quota_reservations WHERE id=?",params![rid])?;}
        }
        check_upload_capacity(config, &tx, user, now)?;
        if auth::scope_root_checked(&tx, config, user, scope, true)? != root {
            bail!("namespace-location-identity-changed")
        }
        ensure_destination(&root, raw_path)?;
        let key_value: Option<String> = if key.is_empty() { None } else { Some(key.to_owned()) };
        tx.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,reservation_id,idempotency_key,quota_owner_id,retain_seconds,guest_file_verifier,part_size,media_sha256,media_captured_at,media_mime) VALUES(?,?,?,?,?,?,0,'created',?,?,?,?,?,?,?,?,?,?,?,?)",params![ident,user.id,scope,raw_path,name,total as i64,expires,now,now,reservation,key_value,quota_owner,retain as i64,guest_file_verifier,part_size as i64,media_sha256,media_captured_at,media_mime])?;
        if let Some(rid) = reservation.as_deref() {
            tx.execute("UPDATE quota_reservations SET expires=? WHERE id=?", params![expires, rid])?;
        }
        tx.commit()?;
        Ok(())
    })();
    if let Err(error) = inserted {
        mutations::release_quota(config, reservation.as_deref());
        return Err(error);
    }
    Ok(json!({"v":1,"id":ident,"expires":expires,"upload_url":format!("/api/v2/uploads/resumable/{ident}")}))
}

fn uploads_root(root: &Path) -> Result<PathBuf> {
    mutations::internal_dir(root, ".uploads")
}
fn parallel_root(root: &Path, id: &str, create: bool) -> Result<PathBuf> {
    let base = uploads_root(root)?;
    let name = format!("{id}.parts");
    let parts = base.join(&name);
    if create {
        return mutations::internal_dir(&base, &name).map_err(|error| {
            if error.to_string() == "internal-storage-invalid" { anyhow::anyhow!("invalid-upload-part") } else { error }
        });
    }
    match fs::symlink_metadata(&parts) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => bail!("invalid-upload-part"),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(parts)
}

fn parallel_marker(root: &Path, id: &str, index: u64, create: bool) -> Result<PathBuf> {
    let parts = parallel_root(root, id, create)?;
    let marker = parts.join(format!("{index}.ok"));
    if let Ok(meta) = fs::symlink_metadata(&marker) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            bail!("invalid-upload-part")
        }
    }
    Ok(marker)
}
fn parallel_expected(row: &UploadSession, index: u64) -> Result<(u64, u64)> {
    if row.part_size == 0 {
        bail!("parallel-upload-disabled")
    };
    let count = row.total_bytes.div_ceil(row.part_size);
    if index >= count {
        bail!("invalid-upload-part")
    };
    let start = index * row.part_size;
    Ok((start, row.part_size.min(row.total_bytes - start)))
}
fn legacy_parallel_received(row: &UploadSession, root: &Path) -> Result<Vec<u64>> {
    if row.part_size == 0 {
        return Ok(Vec::new());
    };
    let count = row.total_bytes.div_ceil(row.part_size);
    let parts = parallel_root(root, &row.id, false)?;
    if fs::symlink_metadata(&parts).is_err() {
        return Ok(Vec::new());
    };
    let mut received = Vec::new();
    for index in 0..count {
        let marker = parallel_marker(root, &row.id, index, false)?;
        if fs::symlink_metadata(&marker).is_err() {
            continue;
        };
        let raw = fs::read_to_string(&marker)?;
        let stored: u64 = raw.trim().parse().context("invalid-upload-part")?;
        if stored != parallel_expected(row, index)?.1 {
            bail!("invalid-upload-part")
        };
        received.push(index)
    }
    Ok(received)
}

fn parallel_received(config: &Config, row: &UploadSession, root: &Path) -> Result<Vec<u64>> {
    if row.part_size == 0 {
        return Ok(Vec::new());
    }
    let conn = db::open_readonly(&config.db)?;
    let mut statement =
        conn.prepare("SELECT part_index,size FROM upload_parts WHERE upload_id=? ORDER BY part_index")?;
    let rows = statement
        .query_map(params![row.id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    drop(conn);
    if rows.is_empty() {
        return legacy_parallel_received(row, root);
    }
    let mut received = Vec::with_capacity(rows.len());
    for (index, size) in rows {
        let index = u64::try_from(index)?;
        let expected = parallel_expected(row, index)?.1;
        if u64::try_from(size).ok() != Some(expected) {
            bail!("invalid-upload-part")
        };
        received.push(index)
    }
    Ok(received)
}
fn parallel_part_durable(config: &Config, row: &UploadSession, index: u64) -> Result<bool> {
    let conn = db::open_readonly(&config.db)?;
    let stored = conn
        .query_row(
            "SELECT size FROM upload_parts WHERE upload_id=? AND part_index=?",
            params![row.id, i64::try_from(index)?],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    Ok(stored.is_some_and(|size| {
        u64::try_from(size).ok() == Some(parallel_expected(row, index).ok().map(|v| v.1).unwrap_or(u64::MAX))
    }))
}
fn record_parallel_part_tx(
    tx: &rusqlite::Transaction<'_>,
    row: &UploadSession,
    index: u64,
    size: u64,
    now: i64,
) -> Result<u64> {
    tx.execute("INSERT INTO upload_parts(upload_id,part_index,size,durable_at) VALUES(?,?,?,?) ON CONFLICT(upload_id,part_index) DO UPDATE SET size=excluded.size,durable_at=excluded.durable_at",params![row.id,i64::try_from(index)?,i64::try_from(size)?,now])?;
    let bytes: i64 =
        tx.query_row("SELECT COALESCE(SUM(size),0) FROM upload_parts WHERE upload_id=?", params![row.id], |r| {
            r.get(0)
        })?;
    Ok(u64::try_from(bytes.max(0))?)
}

fn open_nofollow(path: &Path, read: bool, write: bool, create: bool, create_new: bool, mode: u32) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options
        .read(read)
        .write(write)
        .create(create)
        .create_new(create_new)
        .mode(mode)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    options.open(path)
}
fn flock(file: &File, flags: i32) -> io::Result<()> {
    let rc = unsafe { libc::flock(file.as_raw_fd(), flags) };
    if rc == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}
struct FileLock(File);
impl Drop for FileLock {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}
fn lock_file(path: &Path, nonblocking: bool) -> Result<FileLock> {
    let file = open_nofollow(path, true, true, true, false, 0o600)?;
    flock(&file, libc::LOCK_EX | if nonblocking { libc::LOCK_NB } else { 0 })?;
    Ok(FileLock(file))
}

fn ensure_parallel_file(root: &Path, row: &UploadSession) -> Result<PathBuf> {
    let uploads = uploads_root(root)?;
    let target = uploads.join(format!("{}.part", row.id));
    let lock = uploads.join(format!("{}.alloc.lock", row.id));
    let _guard = lock_file(&lock, false)?;
    match fs::symlink_metadata(&target) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let file = open_nofollow(&target, true, true, false, true, 0o660)?;
            file.set_len(row.total_bytes)?;
            file.sync_data()?;
        }
        Err(e) => return Err(e.into()),
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() || meta.len() != row.total_bytes {
                bail!("invalid-upload-part")
            }
        }
    }
    Ok(target)
}

pub fn remove_parallel_state(root: &Path, id: &str) {
    if let Ok(parts) = parallel_root(root, id, false) {
        let _ = fs::remove_dir_all(parts);
    }
    if let Ok(base) = uploads_root(root) {
        let _ = fs::remove_file(base.join(format!("{id}.alloc.lock")));
    }
}

fn content_length(headers: &HeaderMap) -> Result<u64> {
    headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .context("invalid-content-length")?
        .parse()
        .context("invalid-content-length")
}
fn content_range(headers: &HeaderMap) -> Result<(u64, u64, u64)> {
    let raw = headers.get("content-range").and_then(|v| v.to_str().ok()).context("invalid-content-range")?;
    let caps = CONTENT_RANGE.captures(raw).context("invalid-content-range")?;
    Ok((caps[1].parse()?, caps[2].parse()?, caps[3].parse()?))
}

fn chunk_range(headers: &HeaderMap, max_upload: u64) -> Result<(u64, u64, u64, u64)> {
    let length = content_length(headers)?;
    if length > max_upload {
        bail!("invalid-content-range")
    };
    let (start, end, total) = content_range(headers)?;
    if length == 0 || end < start || end - start != length - 1 {
        bail!("invalid-content-range")
    };
    Ok((length, start, end, total))
}
async fn drain_body(body: Body, expected: u64) -> Result<()> {
    let mut stream = body.into_data_stream();
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        total = total.saturating_add(chunk.len() as u64);
        if total > expected {
            bail!("upload-body-too-large")
        }
    }
    if total != expected {
        bail!("upload-disconnected")
    }
    Ok(())
}
async fn write_body(file: tokio::fs::File, body: Body, expected: u64) -> Result<()> {
    let mut writer = tokio::io::BufWriter::with_capacity(UPLOAD_WRITE_BUFFER_BYTES, file);
    let mut stream = body.into_data_stream();
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        total = total.saturating_add(chunk.len() as u64);
        if total > expected {
            bail!("upload-body-too-large")
        };
        writer.write_all(&chunk).await?;
    }
    if total != expected {
        bail!("upload-disconnected")
    };
    writer.flush().await?;
    let file = writer.into_inner();
    file.sync_data().await?;
    perf::upload_data_sync();
    Ok(())
}

fn upload_candidate(requested: &Path, index: u64) -> PathBuf {
    if index == 0 {
        return requested.to_path_buf();
    }
    let stem = requested.file_stem().and_then(|v| v.to_str()).unwrap_or("");
    let suffix = requested.extension().and_then(|v| v.to_str()).map(|v| format!(".{v}")).unwrap_or_default();
    requested.with_file_name(format!("{stem} ({index}){suffix}"))
}
fn first_free_candidate(requested: &Path) -> Result<PathBuf> {
    for index in 0..1_000_000u64 {
        let candidate = upload_candidate(requested, index);
        match fs::symlink_metadata(&candidate) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(candidate),
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
    }
    bail!("upload-destination-exhausted")
}
fn publish_simple(temp: &Path, requested: &Path) -> Result<PathBuf> {
    for index in 0..1_000_000u64 {
        let dst = upload_candidate(requested, index);
        match mutations::rename_noreplace(temp, &dst) {
            Ok(()) => return Ok(dst),
            Err(error) if mutations::is_exists_error(&error) => continue,
            Err(error) => return Err(error),
        }
    }
    bail!("upload-destination-exhausted")
}

fn private_ingress(config: &Config) -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let directory = config.root.join(".public-ingress");
    match fs::DirBuilder::new().mode(0o700).create(&directory) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    let meta = fs::symlink_metadata(&directory)?;
    if !meta.is_dir()
        || meta.file_type().is_symlink()
        || meta.mode() & 0o077 != 0
        || meta.uid() != unsafe { libc::geteuid() }
    {
        bail!("public-upload-private-storage-required")
    }
    Ok(directory)
}
fn incoming_file(config: &Config) -> Result<(File, tempfile::TempPath)> {
    Ok(tempfile::Builder::new().prefix("incoming-").tempfile_in(private_ingress(config)?)?.into_parts())
}
fn open_directory_chain(path: &Path) -> Result<File> {
    if !path.is_absolute() {
        bail!("invalid-destination")
    }
    let mut directory =
        OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC).open("/")?;
    for component in path.components() {
        let part = match component {
            Component::RootDir | Component::CurDir => continue,
            Component::Normal(value) => CString::new(value.as_bytes())?,
            _ => bail!("invalid-destination"),
        };
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                part.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        directory = unsafe { File::from_raw_fd(fd) };
    }
    Ok(directory)
}
/// Only a scanned immutable FD can become a public upload. O_TMPFILE keeps a
/// destination on another filesystem invisible even to a noncooperating SMB
/// writer. Filesystems without it may use the private same-filesystem spool.
struct PreparedPublic {
    file: File,
    _spool: Option<tempfile::TempPath>,
    parent: File,
    requested: PathBuf,
}
impl PreparedPublic {
    fn new(config: &Config, artifact: &crate::antivirus::CleanArtifact, requested: &Path) -> Result<Self> {
        let parent = open_directory_chain(requested.parent().context("invalid-destination")?)?;
        let dot = CString::new(".").unwrap();
        let fd = unsafe {
            libc::openat(parent.as_raw_fd(), dot.as_ptr(), libc::O_TMPFILE | libc::O_RDWR | libc::O_CLOEXEC, 0o600)
        };
        let (mut file, spool) = if fd >= 0 {
            (unsafe { File::from_raw_fd(fd) }, None)
        } else {
            let error = io::Error::last_os_error();
            if !matches!(error.raw_os_error(), Some(libc::EOPNOTSUPP | libc::EINVAL | libc::EISDIR | libc::ENOSYS)) {
                return Err(error.into());
            }
            let (file, path) = incoming_file(config)?;
            if file.metadata()?.dev() != parent.metadata()?.dev() {
                bail!("public-upload-filesystem-unsupported")
            }
            (file, Some(path))
        };
        let seconds = ((crate::antivirus::upload_lease_seconds() - 60) / 2).max(5) as u64;
        let deadline = Instant::now() + Duration::from_secs(seconds);
        let mut offset = 0u64;
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 1024 * 1024];
        loop {
            if Instant::now() >= deadline {
                bail!("antivirus-publication-timeout")
            }
            let n = artifact.file.read_at(&mut buffer, offset)?;
            if n == 0 {
                break;
            }
            offset = offset.checked_add(n as u64).context("antivirus-source-changed")?;
            if offset > artifact.size {
                bail!("antivirus-source-changed")
            }
            hash.update(&buffer[..n]);
            file.write_all(&buffer[..n])?;
        }
        if offset != artifact.size || hex::encode(hash.finalize()) != artifact.digest {
            bail!("antivirus-source-changed")
        }
        file.set_permissions(fs::Permissions::from_mode(0o660))?;
        file.sync_all()?;
        Ok(Self { file, _spool: spool, parent, requested: requested.to_path_buf() })
    }
    fn publish(&self, attempts: u64) -> Result<PathBuf> {
        for index in 0..attempts.max(1) {
            let target = upload_candidate(&self.requested, index);
            let name = target.file_name().and_then(|v| v.to_str()).context("invalid-destination")?;
            match link_fd_noreplace(self.file.as_raw_fd(), self.parent.as_raw_fd(), name) {
                Ok(()) => {
                    if unsafe { libc::fsync(self.parent.as_raw_fd()) } != 0 {
                        return Err(io::Error::last_os_error().into());
                    }
                    return Ok(target);
                }
                Err(error) if mutations::is_exists_error(&error) => continue,
                Err(error) => return Err(error),
            }
        }
        bail!("upload-destination-contended")
    }
}

/// Publish scanned editor output. The caller supplies the destination identity
/// observed before scanning and keeps its normal editor grant/authorization
/// checks. Filesystem rename is atomic; optimistic metadata comparison is not a
/// kernel compare-and-swap against noncooperating SMB path replacement.
pub fn publish_scanned(
    config: &Config,
    artifact: &crate::antivirus::CleanArtifact,
    target: &Path,
    expected: Option<&fs::Metadata>,
) -> Result<()> {
    let prepared = PreparedPublic::new(config, artifact, target)?;
    let Some(expected) = expected else {
        prepared.publish(1)?;
        return Ok(());
    };
    let directory = tempfile::Builder::new().prefix("editor-").tempdir_in(private_ingress(config)?)?;
    let private_parent = open_directory_chain(directory.path())?;
    if private_parent.metadata()?.dev() != prepared.file.metadata()?.dev() {
        bail!("public-upload-filesystem-unsupported")
    }
    link_fd_noreplace(prepared.file.as_raw_fd(), private_parent.as_raw_fd(), "ready")?;
    let name = CString::new(target.file_name().context("invalid-destination")?.as_bytes())?;
    let fd = unsafe {
        libc::openat(
            prepared.parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        bail!("editor-conflict")
    }
    let current = unsafe { File::from_raw_fd(fd) };
    let meta = current.metadata()?;
    let identity = |m: &fs::Metadata| (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec());
    if !meta.is_file()
        || !expected.is_file()
        || expected.file_type().is_symlink()
        || identity(&meta) != identity(expected)
    {
        bail!("editor-conflict")
    }
    let ready = CString::new("ready").unwrap();
    if unsafe { libc::renameat(private_parent.as_raw_fd(), ready.as_ptr(), prepared.parent.as_raw_fd(), name.as_ptr()) }
        != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    if unsafe { libc::fsync(prepared.parent.as_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

// The reservation follows the actual writer, including when an HTTP future is
// cancelled while its blocking scanner is still running. A publication that
// succeeds but encounters a later metadata error still accounts for its bytes.
struct PublicUploadReservation {
    config: Config,
    id: Option<String>,
    root: PathBuf,
    committed: i64,
}
impl Drop for PublicUploadReservation {
    fn drop(&mut self) {
        mutations::release_quota_committed(&self.config, self.id.as_deref(), &self.root, self.committed);
    }
}

pub async fn public_upload(
    config: &Config,
    owner_id: &str,
    scope: &str,
    root: &Path,
    target: &Path,
    headers: &HeaderMap,
    body: Body,
) -> Result<PathBuf> {
    public_upload_checked(config, owner_id, scope, root, target, headers, body, None).await
}
pub async fn public_share_upload(
    config: &Config,
    grant: &crate::shares::ShareGrant,
    root: &Path,
    target: &Path,
    headers: &HeaderMap,
    body: Body,
) -> Result<PathBuf> {
    public_upload_checked(config, &grant.owner_id, &grant.scope, root, target, headers, body, Some(grant.clone())).await
}
async fn public_upload_checked(
    config: &Config,
    owner_id: &str,
    scope: &str,
    root: &Path,
    target: &Path,
    headers: &HeaderMap,
    body: Body,
    grant: Option<crate::shares::ShareGrant>,
) -> Result<PathBuf> {
    let length = content_length(headers)?;
    if length > config.max_upload {
        bail!("upload-too-large")
    }
    let owner = crate::public_files::principal(config, owner_id, None)?;
    let reservation = mutations::check_quota(config, Some(owner_id), root, scope, length)?;
    let reservation =
        PublicUploadReservation { config: config.clone(), id: reservation, root: root.to_path_buf(), committed: 0 };
    let (file, temp_path) = incoming_file(config)?;
    write_body(tokio::fs::File::from_std(file), body, length).await?;
    let scan_work = crate::scheduler::work(config, "antivirus.scan", Duration::from_secs(2))
        .await
        .map_err(|_| anyhow::anyhow!("antivirus-scan-unavailable"))?;
    let worker_config = config.clone();
    let requested = target.to_path_buf();
    let root = root.to_path_buf();
    let scope = scope.to_owned();
    tokio::task::spawn_blocking(move || -> Result<PathBuf> {
        let _scan_work = scan_work;
        let mut reservation = reservation;
        let artifact = crate::antivirus::scan_private_source(&worker_config, &temp_path)?;
        let prepared = PreparedPublic::new(&worker_config, &artifact, &requested)?;
        let current = crate::public_files::principal(&worker_config, &owner.id, Some(owner.session_epoch))?;
        let parent = requested.parent().context("invalid-destination")?;
        let relative_parent = files::rel(parent, &root)?;
        let (current_root, current_parent, _) =
            mutations::mutation_boundary(&worker_config, &current, &scope, &relative_parent, true)?;
        if current_root != root || current_parent != parent {
            bail!("forbidden")
        }
        let current_directory = open_directory_chain(&current_parent)?;
        let current_identity = current_directory.metadata()?;
        let held_identity = prepared.parent.metadata()?;
        if (current_identity.dev(), current_identity.ino()) != (held_identity.dev(), held_identity.ino()) {
            bail!("public-upload-destination-changed")
        }
        if let Some(grant) = grant.as_ref() {
            crate::shares::validate_upload_grant(&worker_config, grant, &root, &requested)?;
        }
        let dst = prepared.publish(worker_config.upload_publish_attempts as u64)?;
        reservation.committed = i64::try_from(length).unwrap_or(i64::MAX);
        let relative = files::rel(&dst, &root)?;
        if scope == "shared" {
            mutations::register_shared_owner(&worker_config, &owner.id, &relative)?;
        }
        let namespace = content_identity::namespace(&owner.id, &scope);
        catalog::mark_dirty(&worker_config, &namespace, &relative, "file.public-uploaded", None)?;
        Ok(dst)
    })
    .await
    .context("antivirus-scan-unavailable")?
}

/// Operation id for a keyed direct upload. The catalog's unique
/// (namespace, operation_id) index turns a retried PUT into a replay of the
/// first durable result. Hashing in the user id keeps keys private to their
/// owner inside shared namespaces.
fn direct_upload_operation(user: &SessionUser, key: &str) -> Result<Option<String>> {
    if key.is_empty() {
        return Ok(None);
    }
    if key.len() > 128 || key.chars().any(char::is_control) {
        bail!("invalid-upload-key")
    }
    Ok(Some(format!("direct-upload:{}", hex::encode(Sha256::digest(format!("{}\0{}", user.id, key).as_bytes())))))
}
/// The item an earlier attempt with the same key already published, if any.
fn direct_upload_replay(
    config: &Config,
    root: &Path,
    namespace: &str,
    operation: &str,
    length: u64,
) -> Result<Option<Value>> {
    let conn = db::open_readonly(&config.db)?;
    let Some(relative) = conn
        .query_row(
            "SELECT path FROM core_events WHERE namespace=? AND operation_id=?",
            params![namespace, operation],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(None);
    };
    drop(conn);
    let path = paths::user_path(root, &relative)?;
    let meta = fs::symlink_metadata(&path).map_err(|_| anyhow::anyhow!("upload-already-completed"))?;
    if !meta.is_file() || meta.len() != length {
        bail!("idempotency-conflict")
    }
    Ok(Some(files::item(&path, root)?))
}

pub async fn direct_upload(
    config: &Config,
    user: &SessionUser,
    headers: &HeaderMap,
    scope: &str,
    raw_path: &str,
    name: &str,
    key: &str,
    body: Body,
) -> Result<Value> {
    let length = content_length(headers)?;
    if length > config.max_upload {
        bail!("upload-too-large")
    };
    paths::valid_name(name)?;
    let (root, _parent, owner) = mutations::mutation_boundary(config, user, scope, raw_path, true)?;
    upload_target_path(&root, raw_path, name)?;
    let (raw_path, name) = settled(&root, raw_path, name);
    let (raw_path, name) = (raw_path.as_str(), name.as_str());
    let requested = upload_target_path(&root, raw_path, name)?;
    if user.guest {
        if !key.is_empty() {
            bail!("invalid-upload-key")
        }
        let path = public_upload(config, &user.id, scope, &root, &requested, headers, body).await?;
        return files::item(&path, &root);
    }
    let namespace = content_identity::namespace(&user.id, scope);
    let operation = direct_upload_operation(user, key)?;
    if let Some(op) = operation.as_deref() {
        if let Some(item) = direct_upload_replay(config, &root, &namespace, op, length)? {
            return Ok(item);
        }
    }
    let reservation = mutations::check_quota_fast(config, owner.as_deref(), &root, scope, length)?;
    let temp = loop {
        let candidate = requested.with_file_name(format!(".{}.{}.part", name, hex::encode(rand::random::<[u8; 16]>())));
        match open_nofollow(&candidate, false, true, false, true, 0o660) {
            Ok(file) => break (candidate, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                mutations::release_quota(config, reservation.as_deref());
                return Err(e.into());
            }
        }
    };
    // The reservation is retired inside the same commit that records the
    // catalog change, so a successful upload pays one database sync instead of
    // two. On any failure path below, `release_quota` still runs.
    // The catalog commit also queues the antivirus scan when scanning is on, so
    // a successful upload needs no separate queue write.
    let (temp_path, file) = temp;
    let mut released = false;
    let mut replayed = false;
    let result = async {
        write_body(tokio::fs::File::from_std(file), body, length).await?;
        let dst = publish_simple(&temp_path, &requested)?;
        mutations::cooperative_permissions(&dst)?;
        let relative = files::rel(&dst, &root)?;
        if scope == "shared" {
            mutations::register_shared_owner(config, &user.id, &relative)?;
        }
        let op = operation.clone().unwrap_or_else(|| security::random_token(20));
        match catalog::mark_dirty_operation(
            config,
            &namespace,
            &relative,
            "file.uploaded",
            None,
            reservation.as_deref(),
            &op,
            &user.id,
            0,
        ) {
            Ok(true) => released = true,
            // A concurrent retry with the same key committed first. Ours is a
            // duplicate copy that nobody has seen yet; drop it and answer with
            // the first result.
            Ok(false) => {
                let _ = fs::remove_file(&dst);
                replayed = true;
                return direct_upload_replay(config, &root, &namespace, &op, length)?
                    .context("upload-already-completed");
            }
            Err(_) => {
                let _ = crate::antivirus::enqueue(config, &namespace, &relative, "upload");
            }
        }
        files::item(&dst, &root)
    }
    .await;
    let _ = fs::remove_file(&temp_path);
    if !released {
        mutations::release_quota(config, reservation.as_deref());
    }
    if result.is_ok() && !replayed {
        files::note_enforcement_usage_delta(&root, length as i64);
        if root != config.root {
            files::note_enforcement_usage_delta(&config.root, length as i64);
        }
    }
    result
}

pub async fn put_chunk(
    config: &Config,
    user: &SessionUser,
    headers: &HeaderMap,
    id: &str,
    part_index: Option<u64>,
    body: Body,
) -> Result<Value> {
    require_resumable(config)?;
    let (length, start, end, total) = chunk_range(headers, config.max_upload)?;
    let now = auth::now();
    if let Some(index) = part_index {
        let conn = db::open(&config.db)?;
        let row = query_session(config, &conn, user, id)?.context("upload-session-not-found")?;
        if row.finalizing || crate::sync_replace::pending_in(&conn, id)? {
            bail!("upload-lease-conflict")
        };
        drop(conn);
        if !row.approved || !matches!(row.state.as_str(), "created" | "uploading") || row.expires <= now {
            bail!("upload-session-not-ready")
        };
        if row.part_size == 0 {
            bail!("parallel-upload-disabled")
        };
        let (expected_start, expected_size) = parallel_expected(&row, index)?;
        if total != row.total_bytes
            || start != expected_start
            || end != start + expected_size - 1
            || length != expected_size
        {
            bail!("content-range-conflict")
        };
        let (root, target) = {
            let mut conn = db::open(&config.db)?;
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let fresh = query_session(config, &tx, user, id)?.context("upload-session-not-found")?;
            if fresh.finalizing
                || fresh.generation != row.generation
                || !matches!(fresh.state.as_str(), "created" | "uploading")
                || crate::sync_replace::pending_in(&tx, id)?
            {
                bail!("upload-lease-conflict")
            };
            let root = auth::scope_root_checked(&tx, config, user, &row.scope, true)?;
            let target = ensure_parallel_file(&root, &row)?;
            tx.commit()?;
            (root, target)
        };
        let parts = parallel_root(&root, id, true)?;
        let lock_path = parts.join(format!("{index}.lock"));
        let _lock = lock_file(&lock_path, true).map_err(|e| {
            let busy = e
                .downcast_ref::<io::Error>()
                .and_then(|v| v.raw_os_error())
                .is_some_and(|code| code == libc::EWOULDBLOCK || code == libc::EAGAIN);
            if busy { anyhow::anyhow!("upload-part-busy") } else { e }
        })?;
        if parallel_part_durable(config, &row, index)? {
            drain_body(body, length).await?;
            return Ok(
                json!({"v":1,"id":id,"part":index,"size":expected_size,"already_present":true,"durability":"data-durable"}),
            );
        }
        let std_file = open_nofollow(&target, true, true, false, false, 0o660)?;
        flock(&std_file, libc::LOCK_SH | libc::LOCK_NB).map_err(|_| anyhow::anyhow!("upload-lease-conflict"))?;
        let _writing_descriptor = std_file.try_clone()?;
        {
            let conn = db::open_readonly(&config.db)?;
            let fresh = query_session(config, &conn, user, id)?.context("upload-session-not-found")?;
            if fresh.finalizing
                || fresh.generation != row.generation
                || !matches!(fresh.state.as_str(), "created" | "uploading")
                || crate::sync_replace::pending_in(&conn, id)?
            {
                bail!("upload-lease-conflict")
            };
            if auth::scope_root_checked(&conn, config, user, &row.scope, true)? != root {
                bail!("namespace-location-identity-changed")
            }
        }
        let mut file = tokio::fs::File::from_std(std_file);
        file.seek(std::io::SeekFrom::Start(start)).await?;
        write_body(file, body, length).await?;
        let mut conn = db::open(&config.db)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let fresh = tx
            .query_row(
                "SELECT state,expires,finalizing,generation FROM upload_sessions WHERE id=? AND owner_id=?",
                params![id, user.id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, bool>(2)?, r.get::<_, i64>(3)?)),
            )
            .optional()?
            .context("upload-session-not-ready")?;
        if !matches!(fresh.0.as_str(), "created" | "uploading")
            || fresh.1 <= auth::now()
            || fresh.2
            || fresh.3 != row.generation
            || crate::sync_replace::pending_in(&tx, id)?
        {
            bail!("upload-session-not-ready")
        };
        if auth::scope_root_checked(&tx, config, user, &row.scope, true)? != root {
            bail!("namespace-location-identity-changed")
        };
        let durable_bytes = record_parallel_part_tx(&tx, &row, index, expected_size, auth::now())?;
        let renewed = row.expires.max(auth::now() + config.session_ttl.min(86_400));
        tx.execute("UPDATE upload_sessions SET received_bytes=MAX(received_bytes,MIN(total_bytes,?)),state='uploading',updated=?,expires=? WHERE id=? AND owner_id=?",params![durable_bytes as i64,auth::now(),renewed,id,user.id])?;
        if let Some(rid) = row.reservation_id.as_deref() {
            tx.execute("UPDATE quota_reservations SET expires=? WHERE id=?", params![renewed, rid])?;
        }
        tx.commit()?;
        return Ok(json!({"v":1,"id":id,"part":index,"size":expected_size}));
    }
    let lease = security::random_token(24);
    let (row, fence) = {
        let mut conn = db::open(&config.db)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let row = query_session(config, &tx, user, id)?.context("upload-session-not-found")?;
        if row.finalizing || crate::sync_replace::pending_in(&tx, id)? {
            bail!("upload-lease-conflict")
        };
        auth::scope_root_checked(&tx, config, user, &row.scope, true)?;
        if !row.approved
            || !matches!(row.state.as_str(), "created" | "uploading")
            || row.expires <= now
            || total != row.total_bytes
            || start != row.received_bytes
            || end >= total
        {
            bail!("content-range-conflict")
        };
        let changed=tx.execute("UPDATE upload_sessions SET lease_token=?,lease_expires=?,lease_fence=lease_fence+1 WHERE id=? AND received_bytes=? AND state IN ('created','uploading') AND finalizing=0 AND (lease_token IS NULL OR lease_expires<=?)",params![lease,now+60,id,start as i64,now])?;
        if changed == 0 {
            bail!("upload-lease-conflict")
        };
        let fence: i64 =
            tx.query_row("SELECT lease_fence FROM upload_sessions WHERE id=?", params![id], |r| r.get(0))?;
        tx.commit()?;
        (row, fence)
    };
    let result=async{
        let root=auth::scope_write_root(config,user,&row.scope)?;let part=uploads_root(&root)?.join(format!("{id}.part"));let std_file=open_nofollow(&part,true,true,true,false,0o660)?;flock(&std_file,libc::LOCK_EX|libc::LOCK_NB).map_err(|_|anyhow::anyhow!("upload-lease-conflict"))?;{let conn=db::open_readonly(&config.db)?;let fresh=query_session(config,&conn,user,id)?.context("upload-session-not-found")?;if fresh.finalizing||fresh.lease_token.as_deref()!=Some(lease.as_str())||fresh.lease_fence!=fence||crate::sync_replace::pending_in(&conn,id)?{bail!("upload-lease-conflict")};if auth::scope_root_checked(&conn,config,user,&row.scope,true)?!=root{bail!("namespace-location-identity-changed")}}let current=std_file.metadata()?.len();if current<start{bail!("upload-offset-conflict")};if current>start{std_file.set_len(start)?};let mut file=tokio::fs::File::from_std(std_file);file.seek(std::io::SeekFrom::Start(start)).await?;let mut writer=tokio::io::BufWriter::with_capacity(UPLOAD_WRITE_BUFFER_BYTES,file);let mut stream=body.into_data_stream();let mut written=0u64;let mut last_heartbeat=Instant::now();while let Some(chunk)=stream.next().await{let chunk=chunk?;written+=chunk.len() as u64;if written>length{bail!("upload-body-too-large")};writer.write_all(&chunk).await?;if last_heartbeat.elapsed()>=Duration::from_secs(20){if !heartbeat(config,id,&lease,fence)?{bail!("upload-lease-conflict")};last_heartbeat=Instant::now();}}if written!=length{bail!("upload-disconnected")};writer.flush().await?;let file=writer.into_inner();file.sync_data().await?;perf::upload_data_sync();
        let renewed=row.expires.max(auth::now()+config.session_ttl.min(86_400));let mut conn=db::open(&config.db)?;let tx=conn.transaction()?;let changed=tx.execute("UPDATE upload_sessions SET received_bytes=?,state='uploading',updated=?,expires=?,lease_token=NULL,lease_expires=0 WHERE id=? AND received_bytes=? AND lease_token=? AND lease_fence=? AND lease_expires>?",params![(end+1) as i64,auth::now(),renewed,id,start as i64,lease,fence,auth::now()])?;if changed==0{bail!("upload-offset-conflict")};if let Some(rid)=row.reservation_id.as_deref(){tx.execute("UPDATE quota_reservations SET expires=? WHERE id=?",params![renewed,rid])?;}tx.commit()?;Ok::<_,anyhow::Error>(json!({"v":1,"id":id,"received_bytes":end+1,"total_bytes":total,"state":"uploading","expires":renewed}))
    }.await;
    if result.is_err() {
        let _ = release_chunk_lease(config, id, &lease, fence);
    }
    result
}

fn heartbeat(config: &Config, id: &str, token: &str, fence: i64) -> Result<bool> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if crate::sync_replace::pending_in(&tx, id)? {
        return Ok(false);
    }
    let now = auth::now();
    let changed=tx.execute("UPDATE upload_sessions SET lease_expires=? WHERE id=? AND lease_token=? AND lease_fence=? AND state IN ('created','uploading') AND finalizing=0 AND lease_expires>?",params![now+60,id,token,fence,now])?;
    tx.commit()?;
    Ok(changed != 0)
}
fn release_chunk_lease(config: &Config, id: &str, token: &str, fence: i64) -> Result<bool> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if crate::sync_replace::pending_in(&tx, id)? {
        return Ok(false);
    }
    let changed=tx.execute("UPDATE upload_sessions SET lease_token=NULL,lease_expires=0,updated=? WHERE id=? AND lease_token=? AND lease_fence=?",params![auth::now(),id,token,fence])?;
    tx.commit()?;
    Ok(changed != 0)
}

struct RetainedUpload {
    parent: File,
    source: File,
    source_name: String,
    retained_name: String,
    size: u64,
    digest: String,
    device: u64,
    inode: u64,
}
impl Drop for RetainedUpload {
    fn drop(&mut self) {
        if let Ok(name) = CString::new(self.retained_name.as_bytes()) {
            unsafe {
                libc::unlinkat(self.parent.as_raw_fd(), name.as_ptr(), 0);
            }
        }
    }
}
fn open_dir(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
    Ok(options.open(path)?)
}
fn descriptor_identity(file: &File) -> Result<(u64, String, u64, u64)> {
    let before = file.metadata()?;
    if !before.is_file() {
        bail!("regular-file-required")
    }
    let identity = |m: &fs::Metadata| (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec());
    let mut hash = Sha256::new();
    let mut offset = 0u64;
    let mut buffer = vec![0u8; 1024 * 1024];
    // A concurrently extended file cannot turn verification into an unbounded
    // read. Read exactly the original length, then recheck the opened version.
    while offset < before.len() {
        let wanted = (before.len() - offset).min(buffer.len() as u64) as usize;
        let count = file.read_at(&mut buffer[..wanted], offset)?;
        if count == 0 {
            bail!("upload-artifact-changed")
        }
        hash.update(&buffer[..count]);
        offset += count as u64;
    }
    if identity(&before) != identity(&file.metadata()?) {
        bail!("upload-artifact-changed")
    }
    Ok((offset, hex::encode(hash.finalize()), before.dev(), before.ino()))
}
fn link_fd_noreplace(fd: RawFd, parent: RawFd, name: &str) -> Result<()> {
    let source = CString::new(format!("/proc/self/fd/{fd}"))?;
    let target = CString::new(name)?;
    let rc = unsafe { libc::linkat(libc::AT_FDCWD, source.as_ptr(), parent, target.as_ptr(), libc::AT_SYMLINK_FOLLOW) };
    if rc == 0 { Ok(()) } else { Err(io::Error::last_os_error().into()) }
}
fn retain_upload_source(source: &Path) -> Result<RetainedUpload> {
    let parent_path = source.parent().context("invalid-upload")?;
    let parent = open_dir(parent_path)?;
    let source_name = source.file_name().and_then(|v| v.to_str()).context("invalid-upload")?.to_owned();
    let source_file = open_nofollow(source, true, false, false, false, 0)?;
    let (size, digest, device, inode) = descriptor_identity(&source_file)?;
    for _ in 0..128 {
        let retained_name = format!(".{source_name}.retained-{}", hex::encode(rand::random::<[u8; 8]>()));
        match link_fd_noreplace(source_file.as_raw_fd(), parent.as_raw_fd(), &retained_name) {
            Ok(()) => {
                return Ok(RetainedUpload {
                    parent,
                    source: source_file,
                    source_name,
                    retained_name,
                    size,
                    digest,
                    device,
                    inode,
                });
            }
            Err(error) if mutations::is_exists_error(&error) => continue,
            Err(error) => return Err(error),
        }
    }
    bail!("upload-retained-name-exhausted")
}
fn unlink_original_if_same(retained: &RetainedUpload) -> Result<()> {
    let name = CString::new(retained.source_name.as_bytes())?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    let rc = unsafe {
        libc::fstatat(retained.parent.as_raw_fd(), name.as_ptr(), stat.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW)
    };
    if rc != 0 {
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::NotFound {
            return Ok(());
        }
        return Err(e.into());
    };
    let stat = unsafe { stat.assume_init() };
    if stat.st_dev as u64 == retained.device && stat.st_ino as u64 == retained.inode {
        let rc = unsafe { libc::unlinkat(retained.parent.as_raw_fd(), name.as_ptr(), 0) };
        if rc != 0 {
            return Err(io::Error::last_os_error().into());
        }
    }
    Ok(())
}
fn publish_retained(retained: &RetainedUpload, target: &Path) -> Result<PathBuf> {
    let parent = open_dir(target.parent().context("invalid-destination")?)?;
    let name = target.file_name().and_then(|v| v.to_str()).context("invalid-destination")?;
    link_fd_noreplace(retained.source.as_raw_fd(), parent.as_raw_fd(), name)?;
    unlink_original_if_same(retained)?;
    let published = fs::symlink_metadata(target)?;
    let current = retained.source.metadata()?;
    if published.dev() != current.dev() || published.ino() != current.ino() {
        bail!("upload-artifact-changed")
    };
    let rc = unsafe { libc::fsync(parent.as_raw_fd()) };
    if rc != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(target.to_path_buf())
}
fn reclaim_destination(retained: &RetainedUpload, requested: &Path, attempts: u64) -> Result<PathBuf> {
    for index in 0..attempts {
        let candidate = upload_candidate(requested, index);
        match publish_retained(retained, &candidate) {
            Ok(path) => return Ok(path),
            Err(error) if mutations::is_exists_error(&error) => continue,
            Err(error) => return Err(error),
        }
    }
    bail!("upload-destination-contended")
}

fn all_parts_ready(config: &Config, row: &UploadSession, root: &Path) -> Result<bool> {
    if row.part_size == 0 {
        return Ok(false);
    };
    let expected = row.total_bytes.div_ceil(row.part_size);
    Ok(parallel_received(config, row, root)?.len() as u64 == expected)
}
fn register_shared_upload_metadata_tx(
    conn: &Connection,
    config: &Config,
    row: &UploadSession,
    path: &str,
    now: i64,
) -> Result<()> {
    if row.scope != "shared" {
        return Ok(());
    }
    let guest: bool = conn.query_row("SELECT guest FROM users WHERE id=?", params![row.owner_id], |row| row.get(0))?;
    // What a member puts into Shared stays unless they chose a time. A guest's file always has one.
    let ttl = if row.retain_seconds == 0 && guest { config.shared_ttl_default as u64 } else { row.retain_seconds };
    if ttl != 0 && (ttl < 60 || ttl > config.shared_ttl_max as u64) {
        bail!("invalid-shared-ttl")
    }
    conn.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,?) ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id,created=excluded.created",params![path,row.owner_id,now])?;
    if ttl == 0 {
        conn.execute("DELETE FROM shared_expiries WHERE path=?", params![path])?;
    } else {
        conn.execute("INSERT INTO shared_expiries(path,owner_id,expires,created) VALUES(?,?,?,?) ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id,expires=excluded.expires,created=excluded.created",params![path,row.owner_id,now+ttl as i64,now])?;
    }
    if let Some(verifier) = row.guest_file_verifier.as_deref() {
        conn.execute("INSERT INTO guest_file_credentials(path,owner_id,verifier,created) VALUES(?,?,?,?) ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id,verifier=excluded.verifier,created=excluded.created",params![path,row.owner_id,verifier,now])?;
    }
    Ok(())
}
fn enqueue_media_index_tx(conn: &Connection, row: &UploadSession, path: &str, now: i64) -> Result<()> {
    let suffix = Path::new(path).extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase();
    if !MEDIA_SUFFIXES.contains(&suffix.as_str()) {
        return Ok(());
    };
    let enabled = conn
        .query_row("SELECT enabled FROM feature_flags WHERE name='media'", [], |r| r.get::<_, i64>(0))
        .optional()?
        .unwrap_or(0)
        != 0;
    if !enabled {
        return Ok(());
    };
    conn.execute("INSERT INTO media_index_outbox(upload_id,owner_id,scope,path,state,attempts,retry_at,created,updated,content_sha256,captured_at,mime) VALUES(?,?,?,?,'queued',0,0,?,?,?,?,?) ON CONFLICT(upload_id) DO UPDATE SET path=excluded.path,content_sha256=excluded.content_sha256,captured_at=excluded.captured_at,mime=excluded.mime,state='queued',retry_at=0,last_error=NULL,updated=excluded.updated",params![row.id,row.owner_id,row.scope,path,now,now,row.artifact_sha256.as_deref().or(row.media_sha256.as_deref()),row.media_captured_at,row.media_mime])?;
    Ok(())
}

pub fn complete(config: &Config, user: &SessionUser, id: &str) -> Result<(Value, bool)> {
    require_resumable(config)?;
    let now = auth::now();
    let conn = db::open(&config.db)?;
    let mut row = query_session(config, &conn, user, id)?.context("upload-session-not-found")?;
    if crate::sync_replace::pending_in(&conn, id)? {
        bail!("upload-lease-conflict")
    };
    drop(conn);
    if row.state == "complete" {
        return Ok((json!({"v":1,"id":id,"state":"complete","path":row.final_path.unwrap_or_default()}), false));
    };
    if !matches!(row.state.as_str(), "created" | "uploading") || row.finalizing || !row.approved || row.expires <= now {
        bail!("upload-session-not-ready")
    };
    if user.guest && row.scope == "shared" && row.guest_file_verifier.is_none() {
        bail!("guest-file-password-required")
    }
    let root = auth::scope_write_root(config, user, &row.scope)?;
    let part = uploads_root(&root)?.join(format!("{id}.part"));
    if row.total_bytes == 0 && fs::symlink_metadata(&part).is_err() {
        let file = open_nofollow(&part, true, true, false, true, 0o660)?;
        file.sync_all()?;
    }
    if row.part_size > 0 {
        if !all_parts_ready(config, &row, &root)? {
            bail!("incomplete-upload")
        };
        let meta = fs::symlink_metadata(&part)?;
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() != row.total_bytes {
            bail!("incomplete-upload")
        };
        row.received_bytes = row.total_bytes;
    } else {
        let meta = fs::symlink_metadata(&part)?;
        if row.received_bytes != row.total_bytes
            || meta.file_type().is_symlink()
            || !meta.is_file()
            || meta.len() != row.total_bytes
        {
            bail!("incomplete-upload")
        }
    }
    let retained = retain_upload_source(&part)?;
    if retained.size != row.total_bytes {
        bail!("incomplete-upload")
    };
    if let Some(expected) = row.media_sha256.as_deref() {
        if !retained.digest.eq_ignore_ascii_case(expected) {
            bail!("media-hash-mismatch")
        }
    }
    row.artifact_sha256 = Some(retained.digest.clone());
    let requested = upload_target_path(&root, &row.path, &row.name)?;
    let preclaimed = first_free_candidate(&requested)?;
    let preclaimed_rel = files::rel(&preclaimed, &root)?;
    let lease = security::random_token(24);
    let (generation, fence) = {
        let mut conn = db::open(&config.db)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let fresh = query_session(config, &tx, user, id)?.context("upload-session-not-found")?;
        if crate::sync_replace::pending_in(&tx, id)? {
            bail!("upload-lease-conflict")
        };
        if auth::scope_root_checked(&tx, config, user, &row.scope, true)? != root {
            bail!("namespace-location-identity-changed")
        };
        if !matches!(fresh.state.as_str(), "created" | "uploading")
            || fresh.finalizing
            || !fresh.approved
            || fresh.expires <= auth::now()
        {
            bail!("upload-session-not-ready")
        };
        if fresh.part_size > 0 {
            tx.execute(
                "UPDATE upload_sessions SET received_bytes=? WHERE id=?",
                params![fresh.total_bytes as i64, id],
            )?;
        }
        let changed=tx.execute("UPDATE upload_sessions SET lease_token=?,lease_expires=?,lease_fence=lease_fence+1,finalizing=1,final_path=?,artifact_bytes=?,artifact_sha256=?,generation=generation+1 WHERE id=? AND owner_id=? AND generation=? AND state IN ('created','uploading') AND finalizing=0 AND (lease_token IS NULL OR lease_expires<=?)",params![lease,auth::now()+if user.guest{crate::antivirus::upload_lease_seconds()}else{60},preclaimed_rel,retained.size as i64,retained.digest,id,user.id,fresh.generation,auth::now()])?;
        if changed == 0 {
            bail!("upload-lease-conflict")
        };
        let (generation, fence) = tx.query_row(
            "SELECT generation,lease_fence FROM upload_sessions WHERE id=? AND owner_id=?",
            params![id, user.id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )?;
        tx.execute("INSERT INTO upload_publications(upload_id,owner_id,scope,target_path,source_device,source_inode,artifact_bytes,artifact_sha256,state,created,updated) VALUES(?,?,?,?,?,?,?,?,'prepared',?,?) ON CONFLICT(upload_id) DO UPDATE SET target_path=excluded.target_path,source_device=excluded.source_device,source_inode=excluded.source_inode,artifact_bytes=excluded.artifact_bytes,artifact_sha256=excluded.artifact_sha256,state='prepared',updated=excluded.updated WHERE upload_publications.state='failed'",params![id,user.id,row.scope,preclaimed_rel,retained.device as i64,retained.inode as i64,retained.size as i64,retained.digest,auth::now(),auth::now()])?;
        tx.commit()?;
        (generation, fence)
    };
    let publication = (|| -> Result<(PathBuf, u64, u64)> {
        if user.guest {
            let artifact = crate::antivirus::scan_private_source(config, &part)?;
            if artifact.size != retained.size || artifact.digest != retained.digest {
                bail!("antivirus-source-changed")
            }
            let prepared = PreparedPublic::new(config, &artifact, &requested)?;
            let meta = prepared.file.metadata()?;
            let current = crate::public_files::principal(config, &user.id, Some(user.session_epoch))?;
            let (current_root, current_parent, _) =
                mutations::mutation_boundary(config, &current, &row.scope, &row.path, true)?;
            if current_root != root || Some(current_parent.as_path()) != requested.parent() {
                bail!("forbidden")
            }
            let directory = open_directory_chain(&current_parent)?;
            let latest = directory.metadata()?;
            let held = prepared.parent.metadata()?;
            if (latest.dev(), latest.ino()) != (held.dev(), held.ino()) {
                bail!("public-upload-destination-changed")
            }
            let mut conn = db::open(&config.db)?;
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let changed=tx.execute("UPDATE upload_sessions SET lease_expires=? WHERE id=? AND owner_id=? AND generation=? AND lease_token=? AND lease_fence=? AND finalizing=1 AND lease_expires>?",params![auth::now()+60,id,user.id,generation,lease,fence,auth::now()])?;
            if changed != 1 {
                bail!("upload-lease-conflict")
            }
            let changed=tx.execute("UPDATE upload_publications SET source_device=?,source_inode=?,updated=? WHERE upload_id=? AND state='prepared'",params![meta.dev() as i64,meta.ino() as i64,auth::now(),id])?;
            if changed != 1 {
                bail!("upload-state-conflict")
            }
            tx.commit()?;
            Ok((prepared.publish(config.upload_publish_attempts as u64)?, meta.dev(), meta.ino()))
        } else {
            Ok((
                reclaim_destination(&retained, &requested, config.upload_publish_attempts as u64)?,
                retained.device,
                retained.inode,
            ))
        }
    })();
    let (published, published_device, published_inode) = match publication {
        Ok(value) => value,
        Err(error) => {
            let _ = release_finalizer(config, id, &user.id, generation, &lease, fence);
            return Err(error);
        }
    };
    mutations::cooperative_permissions(&published)?;
    let published_path = files::rel(&published, &root)?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let completed = auth::now();
    let changed=tx.execute("UPDATE upload_sessions SET state='complete',finalizing=0,final_path=?,updated=?,lease_token=NULL,lease_expires=0 WHERE id=? AND owner_id=? AND generation=? AND lease_token=? AND lease_fence=? AND finalizing=1 AND lease_expires>? AND artifact_bytes=? AND artifact_sha256=?",params![published_path,completed,id,user.id,generation,lease,fence,completed,retained.size as i64,retained.digest])?;
    if changed == 0 {
        bail!("upload-state-conflict")
    };
    let changed=tx.execute("UPDATE upload_publications SET state='committed',target_path=?,updated=? WHERE upload_id=? AND state='prepared' AND source_device=? AND source_inode=?",params![published_path,completed,id,published_device as i64,published_inode as i64])?;
    if changed == 0 {
        bail!("upload-state-conflict")
    };
    register_shared_upload_metadata_tx(&tx, config, &row, &published_path, completed)?;
    enqueue_media_index_tx(&tx, &row, &published_path, completed)?;
    if let Some(rid) = row.reservation_id.as_deref() {
        tx.execute(
            "DELETE FROM quota_reservations WHERE id=? AND user_id=?",
            params![rid, row.quota_owner_id.as_deref().unwrap_or(&row.owner_id)],
        )?;
    }
    tx.commit()?;
    drop(conn);
    if user.guest {
        let _ = unlink_original_if_same(&retained);
    }
    let namespace = content_identity::namespace(&user.id, &row.scope);
    let _ = content_identity::seed(config, &namespace, &published_path, &published, &retained.digest);
    let _ = catalog::mark_dirty(config, &namespace, &published_path, "file.uploaded", None);
    remove_parallel_state(&root, id);
    Ok((json!({"v":1,"id":id,"state":"complete","path":published_path}), true))
}
fn metadata_ns(seconds: i64, nanos: i64) -> i64 {
    seconds.saturating_mul(1_000_000_000).saturating_add(nanos)
}
#[path = "uploads_sync.rs"]
mod sync_impl;
#[cfg(test)]
pub use sync_impl::complete_sync;
pub use sync_impl::complete_sync_scoped;

fn release_finalizer(config: &Config, id: &str, owner: &str, generation: i64, token: &str, fence: i64) -> Result<bool> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if crate::sync_replace::pending_in(&tx, id)? {
        return Ok(false);
    }
    let now = auth::now();
    let changed=tx.execute("UPDATE upload_sessions SET finalizing=0,lease_token=NULL,lease_expires=0,generation=generation+1,lease_fence=lease_fence+1,updated=? WHERE id=? AND owner_id=? AND generation=? AND lease_token=? AND lease_fence=? AND finalizing=1",params![now,id,owner,generation,token,fence])?;
    if changed != 0 {
        tx.execute(
            "UPDATE upload_publications SET state='failed',updated=? WHERE upload_id=? AND state='prepared'",
            params![now, id],
        )?;
    }
    tx.commit()?;
    Ok(changed != 0)
}

pub fn cancel(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    require_resumable(config)?;
    let now = auth::now();
    let (row, root) = {
        let mut conn = db::open(&config.db)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let row = query_session(config, &tx, user, id)?
            .filter(|r| matches!(r.state.as_str(), "created" | "uploading"))
            .context("upload-session-not-found")?;
        if row.finalizing || crate::sync_replace::pending_in(&tx, id)? {
            bail!("upload-lease-conflict")
        };
        let root = auth::scope_root_checked(&tx, config, user, &row.scope, true)?;
        tx.execute("UPDATE upload_sessions SET state='revoked',lease_token=NULL,lease_expires=0,lease_fence=lease_fence+1,generation=generation+1,updated=? WHERE id=?",params![now,id])?;
        if let Some(rid) = row.reservation_id.as_deref() {
            tx.execute(
                "DELETE FROM quota_reservations WHERE id=? AND user_id=?",
                params![rid, row.quota_owner_id.as_deref().unwrap_or(&row.owner_id)],
            )?;
        }
        tx.commit()?;
        (row, root)
    };
    let _ = fs::remove_file(uploads_root(&root)?.join(format!("{id}.part")));
    remove_parallel_state(&root, id);
    let _ = row;
    Ok(json!({"v":1,"cancelled":true}))
}

fn reconcile_scope_root(config: &Config, conn: &Connection, scope: &str, owner: &str) -> Result<PathBuf> {
    crate::namespace_move::namespace_root_in(conn, config, &content_identity::namespace(owner, scope), true)
}
/// Where the uploads of a folder lie. A folder that is being moved, was deleted or whose disk is missing is left
/// for later: one folder must not stop the cleaning of all others, nor the start of the server.
fn recovery_scope_root(config: &Config, conn: &Connection, scope: &str, owner: &str) -> Result<Option<PathBuf>> {
    match reconcile_scope_root(config, conn, scope, owner) {
        Ok(root) => Ok(Some(root)),
        Err(error) if error.downcast_ref::<rusqlite::Error>().is_some() => Err(error),
        Err(_) => Ok(None),
    }
}

/// The records of all uploads to a team folder that is deleted; its files go with the folder.
pub fn forget_folder(conn: &Connection, scope: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM quota_reservations WHERE id IN (SELECT reservation_id FROM upload_sessions WHERE scope=?)",
        params![scope],
    )?;
    conn.execute("DELETE FROM upload_sessions WHERE scope=?", params![scope])?;
    Ok(())
}

fn import_legacy_parallel_markers(config: &Config) -> Result<usize> {
    let conn = db::open_readonly(&config.db)?;
    let rows = {
        let mut statement=conn.prepare("SELECT * FROM upload_sessions WHERE part_size>0 AND finalizing=0 AND state IN ('created','uploading') AND NOT EXISTS(SELECT 1 FROM sync_replacements r WHERE r.upload_id=upload_sessions.id AND r.state IN ('prepared','exchanged','preserved','blocked'))")?;
        statement.query_map([], session_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    drop(conn);
    let mut imported = 0;
    for row in rows {
        let conn = db::open_readonly(&config.db)?;
        let Some(root) = recovery_scope_root(config, &conn, &row.scope, &row.owner_id)? else { continue };
        drop(conn);
        let legacy = legacy_parallel_received(&row, &root)?;
        if legacy.is_empty() {
            continue;
        }
        let mut conn = db::open(&config.db)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if crate::sync_replace::pending_in(&tx, &row.id)? {
            continue;
        }
        if reconcile_scope_root(config, &tx, &row.scope, &row.owner_id)? != root {
            continue;
        }
        for index in &legacy {
            let size = parallel_expected(&row, *index)?.1;
            tx.execute(
                "INSERT OR IGNORE INTO upload_parts(upload_id,part_index,size,durable_at) VALUES(?,?,?,?)",
                params![row.id, i64::try_from(*index)?, i64::try_from(size)?, auth::now()],
            )?;
            imported += 1;
        }
        tx.commit()?;
        for index in legacy {
            let _ = fs::remove_file(parallel_marker(&root, &row.id, index, false)?);
        }
        if let Ok(parts) = parallel_root(&root, &row.id, false) {
            if let Ok(directory) = File::open(&parts) {
                let _ = directory.sync_all();
                perf::upload_dir_sync();
            }
        }
    }
    Ok(imported)
}

pub fn reconcile_upload_sessions_on_startup(config: &Config) -> Result<()> {
    // A .part can be a displaced original after EXCHANGE. Preserve that inode
    // before resetting process leases or inspecting/truncating live parts.
    crate::sync_replace::reconcile(config)?;
    import_legacy_parallel_markers(config)?;
    let conn = db::open(&config.db)?;
    // Before r306 deleting a team folder left them behind.
    let lost = conn
        .prepare("SELECT DISTINCT scope FROM upload_sessions WHERE scope LIKE 'team:%' AND substr(scope,6) NOT IN (SELECT id FROM team_folders)")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for scope in lost {
        forget_folder(&conn, &scope)?;
    }
    conn.execute("UPDATE upload_sessions SET lease_expires=0 WHERE state IN ('created','uploading') AND lease_token IS NOT NULL AND NOT EXISTS(SELECT 1 FROM sync_replacements r WHERE r.upload_id=upload_sessions.id AND r.state IN ('prepared','exchanged','preserved','blocked')) AND NOT EXISTS(SELECT 1 FROM namespace_write_barriers b WHERE b.namespace=CASE WHEN scope='home' THEN 'home:'||owner_id ELSE scope END)",[])?;
    drop(conn);
    reconcile(config, 0)
}

/// Runs every minute. What is left of finished uploads is looked for among the recent ones only:
/// older ones were cleaned up long ago, and there may be hundreds of thousands of them.
pub fn reconcile_upload_sessions(config: &Config) -> Result<()> {
    reconcile(config, auth::now().saturating_sub(24 * 60 * 60))
}

fn reconcile(config: &Config, finished_since: i64) -> Result<()> {
    crate::sync_replace::reconcile(config)?;
    let now = auth::now();
    let terminal_before = now.saturating_sub(TERMINAL_UPLOAD_RETENTION_SECONDS);
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let finalizers = {
        let mut statement=tx.prepare("SELECT u.*,p.source_device,p.source_inode FROM upload_sessions u LEFT JOIN upload_publications p ON p.upload_id=u.id WHERE u.state IN ('created','uploading') AND u.finalizing=1 AND (u.lease_token IS NULL OR u.lease_expires<=?) AND NOT EXISTS(SELECT 1 FROM sync_replacements r WHERE r.upload_id=u.id AND r.state IN ('prepared','exchanged','blocked'))")?;
        statement
            .query_map(params![now], |r| {
                Ok((
                    session_from_row(r)?,
                    r.get::<_, Option<i64>>("source_device")?,
                    r.get::<_, Option<i64>>("source_inode")?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (row, device, inode) in finalizers {
        let Some(root) = recovery_scope_root(config, &tx, &row.scope, &row.owner_id)? else { continue };
        let Some(relative) = row.final_path.as_deref().filter(|value| !value.is_empty()) else { continue };
        let namespace = content_identity::namespace(&row.owner_id, &row.scope);
        // Nonblocking while inside SQLite: a live publisher owns the opposite
        // lock order (path, then DB). Busy paths are left for the next batch.
        let _guard = match crate::sync_replace::try_lock(config, &namespace, relative) {
            Ok(guard) => guard,
            Err(error) if error.to_string() == "sync-replacement-busy" => continue,
            Err(error) => return Err(error),
        };
        if crate::sync_replace::protects_in(&tx, &row.id)? {
            continue;
        }
        let target = paths::user_path(&root, relative)?;
        let artifact = (|| -> Result<(File, fs::Metadata, String)> {
            let file = open_nofollow(&target, true, false, false, false, 0)?;
            let meta = file.metadata()?;
            let (size, digest, dev, ino) = descriptor_identity(&file)?;
            if Some(size) != row.artifact_bytes
                || Some(digest.as_str()) != row.artifact_sha256.as_deref()
                || device != Some(dev as i64)
                || inode != Some(ino as i64)
            {
                bail!("upload-artifact-changed")
            }
            let path_meta = fs::symlink_metadata(&target)?;
            if (meta.dev(), meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec(), meta.ctime(), meta.ctime_nsec())
                != (
                    path_meta.dev(),
                    path_meta.ino(),
                    path_meta.len(),
                    path_meta.mtime(),
                    path_meta.mtime_nsec(),
                    path_meta.ctime(),
                    path_meta.ctime_nsec(),
                )
            {
                bail!("upload-artifact-changed")
            }
            crate::sync_replace::validate_publication_in(&tx, &row.id, &meta, &digest)?;
            Ok((file, meta, digest))
        })();
        if let Ok((_file, meta, digest)) = artifact {
            let changed=tx.execute("UPDATE upload_sessions SET state='complete',lease_token=NULL,lease_expires=0,finalizing=0,updated=? WHERE id=? AND owner_id=? AND generation=? AND lease_token IS ? AND lease_fence=? AND finalizing=1 AND artifact_bytes=? AND artifact_sha256=?",params![now,row.id,row.owner_id,row.generation,row.lease_token,row.lease_fence,row.artifact_bytes.map(|value|value as i64),row.artifact_sha256])?;
            if changed != 0 {
                tx.execute(
                    "UPDATE upload_publications SET state='committed',updated=? WHERE upload_id=? AND state='prepared'",
                    params![now, row.id],
                )?;
                register_shared_upload_metadata_tx(&tx, config, &row, relative, now)?;
                enqueue_media_index_tx(&tx, &row, relative, now)?;
                if let Some(rid) = row.reservation_id.as_deref() {
                    tx.execute(
                        "DELETE FROM quota_reservations WHERE id=? AND user_id=?",
                        params![rid, row.quota_owner_id.as_deref().unwrap_or(&row.owner_id)],
                    )?;
                }
                crate::sync_replace::commit_in(&tx, &row.id, None)?;
                // When the exact projection was already durable before the
                // crash, recovery stores its ACK in this same completion TX.
                if let Some(object) = crate::sync_feed::object_by_path_in(&tx, &namespace, relative)? {
                    if object.device == meta.dev() as i64
                        && object.inode == meta.ino() as i64
                        && object.size == meta.len() as i64
                        && object.mtime_ns == metadata_ns(meta.mtime(), meta.mtime_nsec())
                        && object.ctime_ns == metadata_ns(meta.ctime(), meta.ctime_nsec())
                    {
                        let body = json!({"v":1,"id":row.id,"state":"complete","object":crate::sync_feed::object_json(&object)});
                        crate::sync_replace::store_upload_receipt_in(
                            &tx,
                            &row.owner_id,
                            &namespace,
                            &row.id,
                            &meta,
                            &digest,
                            &body,
                        )?;
                        crate::sync_replace::commit_in(&tx, &row.id, Some(&body))?;
                    }
                }
            }
        } else if !crate::sync_replace::pending_in(&tx, &row.id)? {
            tx.execute("UPDATE upload_sessions SET finalizing=0,lease_token=NULL,lease_expires=0,generation=generation+1,lease_fence=lease_fence+1,updated=? WHERE id=? AND owner_id=? AND generation=? AND lease_token IS ? AND lease_fence=? AND finalizing=1",params![now,row.id,row.owner_id,row.generation,row.lease_token,row.lease_fence])?;
            tx.execute(
                "UPDATE upload_publications SET state='failed',updated=? WHERE upload_id=? AND state='prepared'",
                params![now, row.id],
            )?;
        }
    }
    tx.execute("UPDATE upload_sessions SET state='expired',lease_token=NULL,lease_expires=0,lease_fence=lease_fence+1,generation=generation+1,updated=? WHERE state IN ('created','uploading') AND finalizing=0 AND expires<=? AND NOT EXISTS(SELECT 1 FROM sync_replacements r WHERE r.upload_id=upload_sessions.id AND r.state IN ('prepared','exchanged','preserved','blocked')) AND NOT EXISTS(SELECT 1 FROM namespace_write_barriers b WHERE b.namespace=CASE WHEN scope='home' THEN 'home:'||owner_id ELSE scope END)",params![now,now])?;
    tx.execute("DELETE FROM quota_reservations WHERE expires>0 AND expires<=? AND NOT EXISTS(SELECT 1 FROM upload_sessions u JOIN sync_replacements r ON r.upload_id=u.id WHERE u.reservation_id=quota_reservations.id AND r.state IN ('prepared','exchanged','preserved','blocked'))",params![now])?;
    let live = {
        let mut statement=tx.prepare("SELECT * FROM upload_sessions WHERE state IN ('created','uploading') AND finalizing=0 AND expires>? AND (lease_token IS NULL OR lease_expires<=?) AND NOT EXISTS(SELECT 1 FROM sync_replacements r WHERE r.upload_id=upload_sessions.id AND r.state IN ('prepared','exchanged','preserved','blocked'))")?;
        statement.query_map(params![now, now], session_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for row in live {
        let Some(root) = recovery_scope_root(config, &tx, &row.scope, &row.owner_id)? else { continue };
        let part = mutations::internal_dir(&root, ".uploads")?.join(format!("{}.part", row.id));
        let _part_guard = match open_nofollow(&part, true, false, false, false, 0) {
            Ok(file) => {
                if flock(&file, libc::LOCK_EX | libc::LOCK_NB).is_err() {
                    continue;
                }
                Some(file)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let mut reservation = row.reservation_id.clone();
        let exists = if let Some(rid) = reservation.as_deref() {
            tx.query_row("SELECT 1 FROM quota_reservations WHERE id=?", params![rid], |r| r.get::<_, i64>(0))
                .optional()?
                .is_some()
        } else {
            false
        };
        if !exists {
            let rid = hex::encode(rand::random::<[u8; 16]>());
            tx.execute(
                "INSERT INTO quota_reservations(id,user_id,scope,bytes,created,expires) VALUES(?,?,?,?,?,?)",
                params![
                    rid,
                    row.quota_owner_id.as_deref().unwrap_or(&row.owner_id),
                    row.scope,
                    row.total_bytes as i64,
                    now,
                    row.expires
                ],
            )?;
            tx.execute("UPDATE upload_sessions SET reservation_id=? WHERE id=?", params![rid, row.id])?;
            reservation = Some(rid);
        } else if let Some(rid) = reservation.as_deref() {
            tx.execute(
                "UPDATE quota_reservations SET scope=?,bytes=?,expires=? WHERE id=?",
                params![row.scope, row.total_bytes as i64, row.expires, rid],
            )?;
        }
        let actual = if row.part_size > 0 {
            if let Ok(meta) = fs::symlink_metadata(&part) {
                if meta.file_type().is_symlink() || !meta.is_file() || meta.len() != row.total_bytes {
                    bail!("invalid-upload-part")
                }
            }
            parallel_received(config, &row, &root)?
                .iter()
                .map(|&index| parallel_expected(&row, index).map(|value| value.1).unwrap_or(0))
                .sum()
        } else {
            match fs::symlink_metadata(&part) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() || !meta.is_file() {
                        bail!("invalid-upload-part")
                    };
                    if meta.len() > row.total_bytes {
                        let file = open_nofollow(&part, false, true, false, false, 0o660)?;
                        file.set_len(row.total_bytes)?;
                        file.sync_all()?;
                        row.total_bytes
                    } else {
                        meta.len()
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
                Err(error) => return Err(error.into()),
            }
        };
        tx.execute(
            "UPDATE upload_sessions SET received_bytes=?,lease_token=NULL,lease_expires=0,updated=? WHERE id=?",
            params![actual as i64, now, row.id],
        )?;
    }
    let vault_live = {
        let mut stmt=tx.prepare("SELECT id,user_id,reservation_id,plaintext_size,chunk_count,expires FROM encrypted_vault_items WHERE state='uploading' AND expires>?")?;
        stmt.query_map(params![now], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, i64>(3)?.max(0) as u64,
                r.get::<_, i64>(4)?.max(0) as u64,
                r.get::<_, i64>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, owner, reservation, plain, count, expires) in vault_live {
        let total =
            plain.checked_add(count.checked_mul(28).context("invalid-vault-size")?).context("invalid-vault-size")?;
        let rid = reservation.unwrap_or_else(|| hex::encode(rand::random::<[u8; 16]>()));
        tx.execute(
            "INSERT OR IGNORE INTO quota_reservations(id,user_id,scope,bytes,created,expires) VALUES(?,?,'home',?,?,?)",
            params![rid, owner, total as i64, now, expires],
        )?;
        tx.execute(
            "UPDATE quota_reservations SET scope='home',bytes=?,expires=? WHERE id=? AND user_id=?",
            params![total as i64, expires, rid, owner],
        )?;
        tx.execute(
            "UPDATE encrypted_vault_items SET reservation_id=? WHERE id=? AND user_id=? AND state='uploading'",
            params![rid, id, owner],
        )?;
    }
    tx.execute("DELETE FROM quota_reservations WHERE id IN (SELECT reservation_id FROM upload_sessions u WHERE u.state IN ('expired','revoked') AND u.reservation_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM sync_replacements r WHERE r.upload_id=u.id AND r.state IN ('prepared','exchanged','preserved','blocked')))",[])?;
    tx.execute("DELETE FROM quota_reservations WHERE id NOT IN (SELECT reservation_id FROM upload_sessions u WHERE ((u.state IN ('created','uploading') AND u.expires>?) OR EXISTS(SELECT 1 FROM sync_replacements r WHERE r.upload_id=u.id AND r.state IN ('prepared','exchanged','preserved','blocked'))) AND u.reservation_id IS NOT NULL UNION SELECT reservation_id FROM encrypted_vault_items WHERE state='uploading' AND expires>? AND reservation_id IS NOT NULL)",params![now,now])?;
    let terminal_candidates = {
        let mut statement=tx.prepare("SELECT u.id,u.owner_id,u.scope FROM upload_sessions u WHERE u.state IN ('expired','revoked') AND u.updated<=? AND u.finalizing=0 AND NOT EXISTS(SELECT 1 FROM upload_publications p WHERE p.upload_id=u.id AND p.state='prepared') AND NOT EXISTS(SELECT 1 FROM sync_replacements r WHERE r.upload_id=u.id AND r.state IN ('prepared','exchanged','preserved','blocked'))")?;
        statement
            .query_map(params![terminal_before], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let finished_candidates = {
        let mut statement=tx.prepare("SELECT u.id,u.owner_id,u.scope FROM upload_sessions u WHERE u.state IN ('complete','expired','revoked') AND u.updated>=? AND u.finalizing=0 AND NOT EXISTS(SELECT 1 FROM sync_replacements r WHERE r.upload_id=u.id AND r.state IN ('prepared','exchanged','preserved','blocked'))")?;
        statement
            .query_map(params![finished_since], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut terminal_cleanup = Vec::new();
    let mut finished_cleanup = Vec::new();
    for (id, owner, scope) in terminal_candidates {
        if let Some(root) = recovery_scope_root(config, &tx, &scope, &owner)? {
            terminal_cleanup.push((id, owner, scope, root));
        }
    }
    for (id, owner, scope) in finished_candidates {
        if let Some(root) = recovery_scope_root(config, &tx, &scope, &owner)? {
            if has_leftovers(&root, &id) {
                finished_cleanup.push((id, owner, scope, root));
            }
        }
    }
    tx.commit()?;
    drop(conn);
    for (id, owner, scope, root) in &finished_cleanup {
        cleanup_terminal_upload(config, id, owner, scope, root, false, terminal_before)?;
    }
    for (id, owner, scope, root) in &terminal_cleanup {
        cleanup_terminal_upload(config, id, owner, scope, root, true, terminal_before)?;
    }
    Ok(())
}

/// Whether temporary files of an upload are still there. Any doubt counts as yes.
fn has_leftovers(root: &Path, id: &str) -> bool {
    let Ok(uploads) = uploads_root(root) else { return true };
    [format!("{id}.part"), format!("{id}.parts"), format!(".{id}.parts"), format!("{id}.alloc.lock")]
        .iter()
        .any(|name| !matches!(fs::symlink_metadata(uploads.join(name)), Err(error) if error.kind() == io::ErrorKind::NotFound))
}

fn cleanup_terminal_upload(
    config: &Config,
    id: &str,
    owner: &str,
    scope: &str,
    expected_root: &Path,
    remove_session: bool,
    terminal_before: i64,
) -> Result<()> {
    // Revalidate the current namespace and journal under a writer transaction;
    // a namespace cutover or stale cleanup snapshot cannot erase retained data.
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let Some(root) = recovery_scope_root(config, &tx, scope, owner)? else { return Ok(()) };
    if root != expected_root || crate::sync_replace::pending_in(&tx, id)? {
        return Ok(());
    }
    let eligible:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM upload_sessions u WHERE id=? AND owner_id=? AND scope=? AND finalizing=0 AND ((?=0 AND state IN ('complete','expired','revoked')) OR (?=1 AND state IN ('expired','revoked') AND updated<=?)) AND NOT EXISTS(SELECT 1 FROM upload_publications p WHERE p.upload_id=u.id AND p.state='prepared'))",params![id,owner,scope,remove_session,remove_session,terminal_before],|r|r.get(0))?;
    if !eligible {
        return Ok(());
    }
    if let Ok(uploads) = uploads_root(&root) {
        let _ = fs::remove_file(uploads.join(format!("{id}.part")));
        let _ = fs::remove_dir_all(uploads.join(format!(".{id}.parts")));
    }
    remove_parallel_state(&root, id);
    if remove_session {
        tx.execute("DELETE FROM upload_sessions WHERE id=? AND owner_id=? AND state IN ('expired','revoked') AND updated<=? AND finalizing=0",params![id,owner,terminal_before])?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod crash_recovery_tests {
    use super::*;
    use std::{
        net::{IpAddr, Ipv4Addr},
        sync::Arc,
    };
    use tempfile::tempdir;

    fn cfg(root: &Path) -> Config {
        Config {
            root: root.to_path_buf(),
            db: root.join(".shnas.db"),
            static_root: root.join("web"),
            host: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            secret: Arc::new(b"phase4-upload-crash-test-secret".to_vec()),
            session_ttl: 3600,
            device_ttl: 86400,
            max_upload: 64 * 1024 * 1024,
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

    fn user(owner: &str) -> SessionUser {
        let now = auth::now();
        SessionUser {
            id: owner.into(),
            username: "syncupload".into(),
            role: "user".into(),
            state: "active".into(),
            quota_bytes: 1024 * 1024 * 1024,
            must_change_password: false,
            session_epoch: 0,
            guest: false,
            created: now,
            password_changed: now,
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

    fn r207_fixture() -> (tempfile::TempDir, Config, SessionUser) {
        let t = tempdir().unwrap();
        let config = cfg(t.path());
        db::initialize(&config).unwrap();
        let mut guest = user("r207-guest");
        guest.guest = true;
        guest.sid = "r207-session-a".into();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,guest,created) VALUES(?,?,?,?,?,'active',0,0,1,?)",params![guest.id,guest.username,guest.role,"fixture-not-a-password",guest.quota_bytes,auth::now()]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'", []).unwrap();
        conn.execute("INSERT OR REPLACE INTO settings(name,value) VALUES('guest_access','1')", []).unwrap();
        fs::create_dir_all(t.path().join("shared")).unwrap();
        (t, config, guest)
    }
    fn r207_request(name: &str, key: &str) -> Value {
        json!({"v":1,"scope":"shared","path":"r207","name":name,"total_bytes":4,"idempotency_key":key,"guest_file_password":"3141"})
    }
    #[tokio::test]
    async fn r207_guest_sessions_cannot_read_write_complete_cancel_or_reclaim_each_other() {
        let (_tmp, config, a) = r207_fixture();
        let mut b = a.clone();
        b.sid = "r207-session-b".into();
        let request = r207_request("a.txt", "same-client-key");
        let created = create(&config, &a, &request).unwrap();
        let id = created["id"].as_str().unwrap();
        assert!(id.len() <= 128);
        assert!(!id.contains(&a.sid));
        assert_eq!(lookup(&config, &a, "same-client-key").unwrap()["id"], id);
        assert_eq!(lookup(&config, &b, "same-client-key").unwrap()["found"], false);
        assert_eq!(status(&config, &b, id, true).unwrap_err().to_string(), "upload-session-not-found");
        assert_eq!(complete(&config, &b, id).unwrap_err().to_string(), "upload-session-not-found");
        assert_eq!(cancel(&config, &b, id).unwrap_err().to_string(), "upload-session-not-found");
        assert_eq!(create(&config, &b, &request).unwrap_err().to_string(), "upload-destination-busy");
        let mut headers = HeaderMap::new();
        headers.insert("content-length", "4".parse().unwrap());
        headers.insert("content-range", "bytes 0-3/4".parse().unwrap());
        assert_eq!(
            put_chunk(&config, &b, &headers, id, None, Body::from("evil")).await.unwrap_err().to_string(),
            "upload-session-not-found"
        );
        assert_eq!(
            put_chunk(&config, &b, &headers, id, Some(0), Body::from("evil")).await.unwrap_err().to_string(),
            "upload-session-not-found"
        );
        put_chunk(&config, &a, &headers, id, None, Body::from("safe")).await.unwrap();
        crate::apps::install_for_test(&config, "clamav", &crate::antivirus::fake_clamd("stream: OK\0")).unwrap();
        let (done, _) = complete(&config, &a, id).unwrap();
        assert_eq!(fs::read(config.root.join("shared").join(done["path"].as_str().unwrap())).unwrap(), b"safe");
        let second = create(&config, &b, &r207_request("b.txt", "same-client-key")).unwrap();
        assert_ne!(second["id"], created["id"]);
        assert_eq!(create(&config, &a, &request).unwrap()["id"], created["id"]);
        assert!(!guest_owns_upload(&config, &a, "legacy-unbound-upload-id"));
        let mut registered = a.clone();
        registered.guest = false;
        assert!(guest_owns_upload(&config, &registered, "legacy-unbound-upload-id"));
    }
    #[test]
    fn r207_capacity_is_persistent_and_rejected_create_has_no_directory_or_quota_leak() {
        let (_tmp, config, guest) = r207_fixture();
        let mut ids = Vec::new();
        for i in 0..UPLOAD_ACTIVE_GUEST_SESSION {
            ids.push(
                create(&config, &guest, &r207_request(&format!("{i}.txt"), &format!("key-{i}"))).unwrap()["id"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            )
        }
        let conn = db::open(&config.db).unwrap();
        let before: i64 = conn.query_row("SELECT COUNT(*) FROM quota_reservations", [], |r| r.get(0)).unwrap();
        drop(conn);
        let mut rejected = r207_request("no.txt", "rejected");
        rejected["path"] = json!("must-not-be-created/nested");
        assert_eq!(create(&config, &guest, &rejected).unwrap_err().to_string(), "upload-capacity-exceeded");
        assert!(!config.root.join("shared/must-not-be-created").exists());
        let conn = db::open(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM quota_reservations", [], |r| r.get::<_, i64>(0)).unwrap(),
            before
        );
        drop(conn);
        assert_eq!(create(&config, &guest, &r207_request("0.txt", "key-0")).unwrap()["id"], ids[0]);
        let reopened = cfg(&config.root);
        assert_eq!(create(&reopened, &guest, &rejected).unwrap_err().to_string(), "upload-capacity-exceeded");
        cancel(&config, &guest, &ids[0]).unwrap();
        assert!(create(&config, &guest, &rejected).is_ok());
    }
    #[test]
    fn r207_guest_session_capacity_is_atomic_under_parallel_create() {
        let (_tmp, config, guest) = r207_fixture();
        let barrier = Arc::new(std::sync::Barrier::new(12));
        let mut handles = Vec::new();
        for i in 0..12 {
            let config = config.clone();
            let guest = guest.clone();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                create(&config, &guest, &r207_request(&format!("parallel-{i}.txt"), &format!("parallel-{i}")))
            }))
        }
        let mut accepted = 0;
        for h in handles {
            match h.join().unwrap() {
                Ok(_) => accepted += 1,
                Err(e) => assert_eq!(e.to_string(), "upload-capacity-exceeded"),
            }
        }
        assert_eq!(accepted, UPLOAD_ACTIVE_GUEST_SESSION);
        let conn = db::open(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM upload_sessions WHERE owner_id=?", params![guest.id], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            UPLOAD_ACTIVE_GUEST_SESSION
        );
    }
    #[test]
    fn r207_capacity_counts_guest_accounts_globally_and_has_user_and_global_bounds() {
        let (_tmp, config, guest) = r207_fixture();
        let mut conn = db::open(&config.db).unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
        for i in 0..UPLOAD_ACTIVE_GUEST_GLOBAL {
            tx.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated) VALUES(?,?,'shared','r207',?,4,0,'created',?,?,?)",params![format!("other-session-{i}"),guest.id,format!("other-{i}"),auth::now()+3600,auth::now(),auth::now()]).unwrap();
        }
        assert_eq!(
            check_upload_capacity(&config, &tx, &guest, auth::now()).unwrap_err().to_string(),
            "upload-capacity-exceeded"
        );
        let mut registered = guest.clone();
        registered.guest = false;
        assert_eq!(
            check_upload_capacity(&config, &tx, &registered, auth::now()).unwrap_err().to_string(),
            "upload-capacity-exceeded"
        );
        tx.execute("UPDATE upload_sessions SET expires=0", []).unwrap();
        assert!(check_upload_capacity(&config, &tx, &guest, auth::now()).is_ok());
        tx.rollback().unwrap();
    }

    #[test]
    fn guest_shared_upload_persists_password_for_the_actual_published_path() {
        let t = tempdir().unwrap();
        let root = t.path();
        let config = cfg(root);
        db::initialize(&config).unwrap();
        let owner = "guest-upload-user";
        let mut guest = user(owner);
        guest.username = "guestupload".into();
        guest.guest = true;
        let now = auth::now();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,guest,created) VALUES(?,?,?,?,?,'active',0,0,1,?)",params![owner,guest.username,guest.role,"x",guest.quota_bytes,now]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'", []).unwrap();
        conn.execute("INSERT OR REPLACE INTO settings(name,value) VALUES('guest_access','1')", []).unwrap();
        drop(conn);
        fs::create_dir_all(root.join("shared")).unwrap();
        let missing=create(&config,&guest,&json!({"v":1,"scope":"shared","path":"Family/Nested","name":"note.txt","total_bytes":4,"idempotency_key":"guest-missing"})).unwrap_err();
        assert_eq!(missing.to_string(), "guest-file-password-required");
        let invalid=create(&config,&guest,&json!({"v":1,"scope":"shared","path":"Family/Nested","name":"note.txt","total_bytes":4,"idempotency_key":"guest-invalid","guest_file_password":"12ab"})).unwrap_err();
        assert_eq!(invalid.to_string(), "invalid-guest-file-password");
        let request = json!({"v":1,"scope":"shared","path":"Family/Nested","name":"note.txt","total_bytes":4,"idempotency_key":"guest-folder-file","retain_seconds":3600,"guest_file_password":"3141"});
        let created = create(&config, &guest, &request).unwrap();
        let id = created["id"].as_str().unwrap().to_owned();
        let duplicate = create(&config, &guest, &request).unwrap();
        assert_eq!(duplicate["id"], id);
        let changed=create(&config,&guest,&json!({"v":1,"scope":"shared","path":"Family/Nested","name":"note.txt","total_bytes":4,"idempotency_key":"guest-folder-file","retain_seconds":3600,"guest_file_password":"2718"})).unwrap_err();
        assert_eq!(changed.to_string(), "idempotency-conflict");
        let shared = root.join("shared");
        let part = uploads_root(&shared).unwrap().join(format!("{id}.part"));
        fs::write(&part, b"data").unwrap();
        File::open(&part).unwrap().sync_all().unwrap();
        let requested = shared.join("Family/Nested/note.txt");
        fs::write(&requested, b"raced").unwrap();
        let conn = db::open(&config.db).unwrap();
        let session_verifier: String = conn
            .query_row("SELECT guest_file_verifier FROM upload_sessions WHERE id=?", params![id], |row| row.get(0))
            .unwrap();
        assert_eq!(session_verifier, security::guest_file_password_verifier(&config.secret, "3141").unwrap());
        assert!(!session_verifier.contains("3141"));
        conn.execute(
            "UPDATE upload_sessions SET received_bytes=total_bytes,state='uploading',updated=? WHERE id=?",
            params![auth::now(), id],
        )
        .unwrap();
        drop(conn);
        crate::apps::install_for_test(&config, "clamav", &crate::antivirus::fake_clamd("stream: OK\0")).unwrap();
        let (done, committed) = complete(&config, &guest, &id).unwrap();
        assert!(committed);
        let published = done["path"].as_str().unwrap();
        assert_eq!(published, "Family/Nested/note (1).txt");
        assert_eq!(fs::read(shared.join(published)).unwrap(), b"data");
        let conn = db::open(&config.db).unwrap();
        let (stored_owner, stored_verifier): (String, String) = conn
            .query_row("SELECT owner_id,verifier FROM guest_file_credentials WHERE path=?", params![published], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(stored_owner, owner);
        assert_eq!(stored_verifier, session_verifier);
        assert_eq!(
            conn.query_row("SELECT owner_id FROM shared_path_owners WHERE path=?", params![published], |row| row
                .get::<_, String>(0))
                .unwrap(),
            owner
        );
        let expiry: i64 = conn
            .query_row("SELECT expires FROM shared_expiries WHERE path=?", params![published], |row| row.get(0))
            .unwrap();
        assert!(expiry >= now + 3500);
        assert_eq!(conn.query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0)).unwrap(), "ok");
        drop(conn);
        assert!(
            crate::editors::guest_edit(&config, &guest, &json!({"v":1,"scope":"shared","path":published}), "3141")
                .is_ok()
        );
        assert!(
            crate::editors::guest_edit(&config, &guest, &json!({"v":1,"scope":"shared","path":published}), "2718")
                .is_err()
        );
    }

    #[test]
    fn sync_complete_overwrites_exact_revision_preserves_file_id_and_releases_quota() {
        let t = tempdir().unwrap();
        let root = t.path();
        let config = cfg(root);
        db::initialize(&config).unwrap();
        let owner = "sync-complete-user";
        let user = user(owner);
        let now = auth::now();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,'active',0,0,?)",params![owner,user.username,user.role,"x",user.quota_bytes,now]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'", []).unwrap();
        drop(conn);
        let home = root.join("homes").join(owner);
        fs::create_dir_all(&home).unwrap();
        let target = home.join("resume.bin");
        fs::write(&target, b"old-sync-content").unwrap();
        sync_catalog::reconcile(&config, &user, "home").unwrap();
        let seeded = sync_catalog::changes(&config, &user, "home", 0, 100, "").unwrap();
        let item = &seeded["items"][0];
        let file_id = item["file_id"].as_str().unwrap().to_owned();
        let revision = item["revision"].as_i64().unwrap();
        let replacement = vec![0x6du8; 2 * 1024 * 1024 + 17];
        let created=create(&config,&user,&serde_json::json!({"v":1,"scope":"home","path":"","name":"resume.bin","total_bytes":replacement.len(),"idempotency_key":"sync-complete-contract"})).unwrap();
        let upload_id = created["id"].as_str().unwrap().to_owned();
        let uploads = uploads_root(&home).unwrap();
        let part = uploads.join(format!("{upload_id}.part"));
        fs::write(&part, &replacement).unwrap();
        File::open(&part).unwrap().sync_all().unwrap();
        let conn = db::open(&config.db).unwrap();
        let reservation: String = conn
            .query_row("SELECT reservation_id FROM upload_sessions WHERE id=?", params![upload_id], |r| r.get(0))
            .unwrap();
        conn.execute(
            "UPDATE upload_sessions SET received_bytes=total_bytes,state='uploading',updated=? WHERE id=?",
            params![auth::now(), upload_id],
        )
        .unwrap();
        drop(conn);
        let (done, committed) = complete_sync(&config, &user, &upload_id, Some(&file_id), revision).unwrap();
        assert!(committed);
        assert_eq!(done["state"], "complete");
        assert_eq!(done["object"]["file_id"], file_id);
        let revision2 = done["object"]["revision"].as_i64().unwrap();
        assert!(revision2 > revision);
        assert_eq!(fs::read(&target).unwrap(), replacement);
        assert!(!part.exists());
        let conn = db::open(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT state FROM upload_sessions WHERE id=?", params![upload_id], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "complete"
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM quota_reservations WHERE id=?", params![reservation], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row("SELECT state FROM upload_publications WHERE upload_id=?", params![upload_id], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "committed"
        );
        assert_eq!(conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
        drop(conn);
        let (done_again, committed_again) =
            complete_sync(&config, &user, &upload_id, Some(&file_id), revision).unwrap();
        assert!(!committed_again);
        assert_eq!(done_again["object"]["file_id"], file_id);
        assert_eq!(done_again["object"]["revision"].as_i64().unwrap(), revision2);
    }

    #[tokio::test]
    async fn keyed_direct_upload_replays_without_duplicate_and_rejects_changed_size() {
        let t = tempdir().unwrap();
        let root = t.path();
        let config = cfg(root);
        db::initialize(&config).unwrap();
        let owner = "direct-key-user";
        let user = user(owner);
        let now = auth::now();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,'active',0,0,?)",params![owner,user.username,user.role,"x",user.quota_bytes,now]).unwrap();
        drop(conn);
        let home = root.join("homes").join(owner);
        fs::create_dir_all(&home).unwrap();
        let headers = |n: usize| {
            let mut h = HeaderMap::new();
            h.insert("content-length", n.to_string().parse().unwrap());
            h
        };
        let visible = || {
            let mut v: Vec<String> = fs::read_dir(&home)
                .unwrap()
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !n.starts_with('.'))
                .collect();
            v.sort();
            v
        };
        let first =
            direct_upload(&config, &user, &headers(4), "home", "", "note.txt", "client-key-1", Body::from("data"))
                .await
                .unwrap();
        assert_eq!(first["path"], "note.txt");
        // A retried PUT with the same key answers with the first item and writes nothing.
        let again =
            direct_upload(&config, &user, &headers(4), "home", "", "note.txt", "client-key-1", Body::from("data"))
                .await
                .unwrap();
        assert_eq!(again["path"], first["path"]);
        assert_eq!(visible(), vec!["note.txt".to_string()]);
        assert_eq!(
            direct_upload(&config, &user, &headers(5), "home", "", "note.txt", "client-key-1", Body::from("data!"))
                .await
                .unwrap_err()
                .to_string(),
            "idempotency-conflict"
        );
        // A different key is a separate upload and gets the next free name.
        let other =
            direct_upload(&config, &user, &headers(4), "home", "", "note.txt", "client-key-2", Body::from("more"))
                .await
                .unwrap();
        assert_eq!(other["path"], "note (1).txt");
        assert_eq!(
            direct_upload(&config, &user, &headers(4), "home", "", "x.txt", &"k".repeat(129), Body::from("data"))
                .await
                .unwrap_err()
                .to_string(),
            "invalid-upload-key"
        );
        assert_eq!(visible(), vec!["note (1).txt".to_string(), "note.txt".to_string()]);
        assert_eq!(fs::read(home.join("note.txt")).unwrap(), b"data");
        let conn = db::open(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM core_events WHERE operation_id LIKE 'direct-upload:%'", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            2
        );
        assert_eq!(conn.query_row("SELECT count(*) FROM quota_reservations", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn startup_recovery_invalidates_process_lease_and_recovers_partial_offset() {
        let t = tempdir().unwrap();
        let root = t.path();
        let config = cfg(root);
        db::initialize(&config).unwrap();
        let now = auth::now();
        let owner = "startup-resume-user";
        let id = "startup-resume-session";
        let total = 12 * 1024 * 1024u64;
        let committed = 4 * 1024 * 1024u64;
        let partial = committed + 77_824;
        let lease = "dead-process-lease";
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,'active',0,0,?)",params![owner,"startupresume","user","x",1024*1024*1024i64,now]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'", []).unwrap();
        conn.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,reservation_id,idempotency_key,quota_owner_id,retain_seconds,guest_file_verifier,part_size,lease_token,lease_expires,lease_fence) VALUES(?,?,?,?,?,?,?,'uploading',?,?,?,?,?,?,?,?,?,?,?,?)",params![id,owner,"home","","resume.bin",total as i64,committed as i64,now+3600,now,now,Option::<String>::None,"startup-resume",owner,0i64,Option::<String>::None,0i64,lease,now+60,7i64]).unwrap();
        drop(conn);
        let home = root.join("homes").join(owner);
        fs::create_dir_all(&home).unwrap();
        let uploads = uploads_root(&home).unwrap();
        let part = uploads.join(format!("{id}.part"));
        let file = OpenOptions::new().read(true).write(true).create_new(true).open(&part).unwrap();
        file.set_len(partial).unwrap();
        file.sync_all().unwrap();
        drop(file);
        reconcile_upload_sessions_on_startup(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        let row = conn.query_row("SELECT * FROM upload_sessions WHERE id=?", params![id], session_from_row).unwrap();
        assert_eq!(row.received_bytes, partial);
        assert!(row.lease_token.is_none());
        let lease: i64 =
            conn.query_row("SELECT lease_expires FROM upload_sessions WHERE id=?", params![id], |r| r.get(0)).unwrap();
        assert_eq!(lease, 0);
        assert_eq!(row.state, "uploading");
        assert_eq!(conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
    }

    #[test]
    fn partial_parallel_upload_crash_reconciles_without_false_completion_and_can_resume() {
        let t = tempdir().unwrap();
        let root = t.path();
        let config = cfg(root);
        db::initialize(&config).unwrap();
        let now = auth::now();
        let owner = "upload-crash-user";
        let id = "upload-crash-session";
        let total = 8 * 1024 * 1024u64;
        let part_size = 4 * 1024 * 1024u64;
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,'active',0,0,?)",params![owner,"uploadcrash","user","x",1024*1024*1024i64,now]).unwrap();
        conn.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,reservation_id,idempotency_key,quota_owner_id,retain_seconds,guest_file_verifier,part_size) VALUES(?,?,?,?,?,?,0,'uploading',?,?,?,?,?,?,?,?,?)",params![id,owner,"home","","crash.bin",total as i64,now+3600,now,now,Option::<String>::None,"phase4-crash",owner,0i64,Option::<String>::None,part_size as i64]).unwrap();
        drop(conn);
        let home = root.join("homes").join(owner);
        fs::create_dir_all(&home).unwrap();
        let uploads = uploads_root(&home).unwrap();
        let part = uploads.join(format!("{id}.part"));
        let file = OpenOptions::new().read(true).write(true).create_new(true).open(&part).unwrap();
        file.set_len(total).unwrap();
        let partial = vec![0x5au8; 1024 * 1024];
        file.write_at(&partial, 0).unwrap();
        file.sync_all().unwrap();
        drop(file);
        parallel_root(&home, id, true).unwrap();
        reconcile_upload_sessions(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        let row = conn.query_row("SELECT * FROM upload_sessions WHERE id=?", params![id], session_from_row).unwrap();
        assert_eq!(row.received_bytes, 0);
        assert!(parallel_received(&config, &row, &home).unwrap().is_empty());
        assert_eq!(conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
        drop(conn);
        let file = OpenOptions::new().read(true).write(true).open(&part).unwrap();
        let full = vec![0xa5u8; part_size as usize];
        file.write_at(&full, 0).unwrap();
        file.sync_all().unwrap();
        drop(file);
        let marker = parallel_marker(&home, id, 0, true).unwrap();
        fs::write(&marker, part_size.to_string()).unwrap();
        File::open(&marker).unwrap().sync_all().unwrap();
        reconcile_upload_sessions(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        let row = conn.query_row("SELECT * FROM upload_sessions WHERE id=?", params![id], session_from_row).unwrap();
        assert_eq!(row.received_bytes, part_size);
        assert_eq!(parallel_received(&config, &row, &home).unwrap(), vec![0]);
        assert_eq!(conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
        // A server that was off for hours keeps what had arrived; only the deadline ends it.
        conn.execute("UPDATE upload_sessions SET updated=?", params![now - 3 * 3600]).unwrap();
        reconcile_upload_sessions_on_startup(&config).unwrap();
        let state = || -> (String, i64) {
            conn.query_row("SELECT state,received_bytes FROM upload_sessions WHERE id=?", params![id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap()
        };
        assert_eq!(state(), ("uploading".into(), part_size as i64));
        assert_eq!(parallel_received(&config, &row, &home).unwrap(), vec![0]);
        conn.execute("UPDATE upload_sessions SET expires=?", params![now - 1]).unwrap();
        reconcile_upload_sessions(&config).unwrap();
        assert_eq!(state().0, "expired");
        assert!(!part.exists() && !has_leftovers(&home, id), "its space is free at once");
        // An old finished upload is looked at again only when the server starts.
        fs::write(&part, b"left over").unwrap();
        conn.execute("UPDATE upload_sessions SET state='complete',updated=?", params![now - 3 * 86_400]).unwrap();
        reconcile_upload_sessions(&config).unwrap();
        assert!(part.exists());
        reconcile_upload_sessions_on_startup(&config).unwrap();
        assert!(!part.exists());
    }

    #[test]
    fn durable_parallel_part_catalog_survives_without_marker_files() {
        let t = tempdir().unwrap();
        let root = t.path();
        let config = cfg(root);
        db::initialize(&config).unwrap();
        let now = auth::now();
        let owner = "db-part-user";
        let id = "db-part-session";
        let total = 8 * 1024 * 1024u64;
        let part_size = 4 * 1024 * 1024u64;
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,'active',0,0,?)",params![owner,"dbpart","user","x",1024*1024*1024i64,now]).unwrap();
        conn.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,idempotency_key,quota_owner_id,retain_seconds,part_size) VALUES(?,?,?,?,?,?,0,'uploading',?,?,?,?,?,?,?)",params![id,owner,"home","","db-part.bin",total as i64,now+3600,now,now,"db-part-contract",owner,0i64,part_size as i64]).unwrap();
        drop(conn);
        let home = root.join("homes").join(owner);
        fs::create_dir_all(&home).unwrap();
        let uploads = uploads_root(&home).unwrap();
        let part = uploads.join(format!("{id}.part"));
        let file = OpenOptions::new().read(true).write(true).create_new(true).open(&part).unwrap();
        file.set_len(total).unwrap();
        file.write_at(&vec![0x7bu8; part_size as usize], 0).unwrap();
        file.sync_data().unwrap();
        drop(file);
        let mut conn = db::open(&config.db).unwrap();
        let row = conn.query_row("SELECT * FROM upload_sessions WHERE id=?", params![id], session_from_row).unwrap();
        let tx = conn.transaction().unwrap();
        let durable = record_parallel_part_tx(&tx, &row, 0, part_size, now).unwrap();
        assert_eq!(durable, part_size);
        tx.execute("UPDATE upload_sessions SET received_bytes=? WHERE id=?", params![durable as i64, id]).unwrap();
        tx.commit().unwrap();
        drop(conn);
        assert!(!parallel_marker(&home, id, 0, false).unwrap().exists());
        let conn = db::open(&config.db).unwrap();
        let row = conn.query_row("SELECT * FROM upload_sessions WHERE id=?", params![id], session_from_row).unwrap();
        drop(conn);
        assert_eq!(parallel_received(&config, &row, &home).unwrap(), vec![0]);
        assert!(parallel_part_durable(&config, &row, 0).unwrap());
        assert!(!all_parts_ready(&config, &row, &home).unwrap());
        let conn = db::open(&config.db).unwrap();
        assert_eq!(conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
    }

    #[test]
    fn startup_imports_legacy_parallel_markers_into_schema54_catalog() {
        let t = tempdir().unwrap();
        let root = t.path();
        let config = cfg(root);
        db::initialize(&config).unwrap();
        let now = auth::now();
        let owner = "legacy-part-user";
        let id = "legacy-part-session";
        let total = 4 * 1024 * 1024u64;
        let part_size = 4 * 1024 * 1024u64;
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,'active',0,0,?)",params![owner,"legacypart","user","x",1024*1024*1024i64,now]).unwrap();
        conn.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,idempotency_key,quota_owner_id,retain_seconds,part_size) VALUES(?,?,?,?,?,?,0,'uploading',?,?,?,?,?,?,?)",params![id,owner,"home","","legacy.bin",total as i64,now+3600,now,now,"legacy-part-contract",owner,0i64,part_size as i64]).unwrap();
        drop(conn);
        let home = root.join("homes").join(owner);
        fs::create_dir_all(&home).unwrap();
        let uploads = uploads_root(&home).unwrap();
        let part = uploads.join(format!("{id}.part"));
        let file = OpenOptions::new().read(true).write(true).create_new(true).open(&part).unwrap();
        file.set_len(total).unwrap();
        file.write_at(&vec![0x44u8; part_size as usize], 0).unwrap();
        file.sync_data().unwrap();
        drop(file);
        let marker = parallel_marker(&home, id, 0, true).unwrap();
        fs::write(&marker, part_size.to_string()).unwrap();
        File::open(&marker).unwrap().sync_data().unwrap();
        assert_eq!(import_legacy_parallel_markers(&config).unwrap(), 1);
        assert!(!marker.exists());
        let conn = db::open(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM upload_parts WHERE upload_id=?", params![id], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        let row = conn.query_row("SELECT * FROM upload_sessions WHERE id=?", params![id], session_from_row).unwrap();
        drop(conn);
        assert_eq!(parallel_received(&config, &row, &home).unwrap(), vec![0]);
    }

    #[test]
    fn media_metadata_contract_is_strict() {
        let digest = "a".repeat(64);
        let captured = auth::now();
        let (value, when, mime) =
            validate_media_create_values(Some(&digest), Some(captured), "image/jpeg", "home", "IMG_0001.jpg", 4)
                .unwrap();
        assert_eq!(value.as_deref(), Some(digest.as_str()));
        assert_eq!(when, Some(captured));
        assert_eq!(mime, "image/jpeg");
        assert!(
            validate_media_create_values(Some("abc"), Some(captured), "image/jpeg", "home", "IMG_0001.jpg", 4).is_err()
        );
        assert!(
            validate_media_create_values(Some(&digest), Some(captured), "image/jpeg", "shared", "IMG_0001.jpg", 4)
                .is_err()
        );
        assert!(
            validate_media_create_values(Some(&digest), Some(captured), "image/jpeg", "home", "notes.txt", 4).is_err()
        );
        assert!(
            validate_media_create_values(
                Some(&digest),
                Some(captured),
                "image/jpeg\ninvalid",
                "home",
                "IMG_0001.jpg",
                4
            )
            .is_err()
        );
    }

    #[test]
    fn duplicate_media_create_reuses_verified_existing_asset_without_quota() {
        let t = tempdir().unwrap();
        let root = t.path();
        let config = cfg(root);
        db::initialize(&config).unwrap();
        let owner = "media-dedup-user";
        let user = user(owner);
        let now = auth::now();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,'active',0,0,?)",params![owner,"mediadedup","user","x",user.quota_bytes,now]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name IN ('resumable_upload','media')", []).unwrap();
        drop(conn);
        let home = root.join("homes").join(owner);
        let folder = home.join("Photos/Camera Uploads/2026/08");
        fs::create_dir_all(&folder).unwrap();
        let original = folder.join("IMG_0001.jpg");
        let bytes = vec![0xff, 0xd8, 0xff, 0xd9];
        fs::write(&original, &bytes).unwrap();
        let digest = hex::encode(Sha256::digest(&bytes));
        media::index_with_metadata(&config, &user, "home", &home, &original, Some(&digest), Some(now), "image/jpeg")
            .unwrap();
        let response=create(&config,&user,&serde_json::json!({"v":1,"scope":"home","path":"Photos/Camera Uploads/2026/08","name":"IMG_COPY.jpg","total_bytes":bytes.len(),"idempotency_key":"media-dedup-contract","part_size":UPLOAD_PART_MIN,"media_sha256":digest,"media_captured_at":now,"media_mime":"image/jpeg"})).unwrap();
        assert_eq!(response["state"], "complete");
        assert_eq!(response["duplicate"], true);
        assert_eq!(response["path"], "Photos/Camera Uploads/2026/08/IMG_0001.jpg");
        let upload_id = response["id"].as_str().unwrap();
        let conn = db::open(&config.db).unwrap();
        let (state, final_path, reservation): (String, String, Option<String>) = conn
            .query_row(
                "SELECT state,final_path,reservation_id FROM upload_sessions WHERE id=?",
                params![upload_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(state, "complete");
        assert_eq!(final_path, "Photos/Camera Uploads/2026/08/IMG_0001.jpg");
        assert!(reservation.is_none());
        assert_eq!(conn.query_row("SELECT count(*) FROM quota_reservations", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
    }

    #[test]
    fn media_upload_complete_indexes_gallery_and_dedups() {
        let t = tempdir().unwrap();
        let root = t.path();
        let config = cfg(root);
        db::initialize(&config).unwrap();
        let owner = "media-flow-user";
        let user = user(owner);
        let now = auth::now();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,'active',0,0,?)",params![owner,"mediaflow","user","x",user.quota_bytes,now]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name IN ('resumable_upload','media')", []).unwrap();
        drop(conn);
        let bytes = vec![0xff, 0xd8, 0xff, 0xd9];
        let digest = hex::encode(Sha256::digest(&bytes));
        let path = "Photos/Camera Uploads/2026/08";
        let created=create(&config,&user,&serde_json::json!({"v":1,"scope":"home","path":path,"name":"IMG_FLOW.jpg","total_bytes":bytes.len(),"idempotency_key":"media-flow-contract","media_sha256":digest,"media_captured_at":now,"media_mime":"image/jpeg"})).unwrap();
        let id = created["id"].as_str().unwrap().to_owned();
        let home = root.join("homes").join(owner);
        let part = uploads_root(&home).unwrap().join(format!("{id}.part"));
        fs::write(&part, &bytes).unwrap();
        File::open(&part).unwrap().sync_all().unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute(
            "UPDATE upload_sessions SET received_bytes=total_bytes,state='uploading',updated=? WHERE id=?",
            params![auth::now(), id],
        )
        .unwrap();
        drop(conn);
        let (done, committed) = complete(&config, &user, &id).unwrap();
        assert!(committed);
        assert_eq!(done["state"], "complete");
        assert_eq!(done["path"], format!("{path}/IMG_FLOW.jpg"));
        assert_eq!(media::process_index_outbox(&config, 64).unwrap(), 1);
        let (rows, next) = media::gallery(&config, &user, "home", "", 20, "", None, Default::default()).unwrap();
        assert!(next.is_none());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["path"], format!("{path}/IMG_FLOW.jpg"));
        assert_eq!(rows[0]["sha256"], digest);
        assert_eq!(rows[0]["captured_at"], now);
        assert_eq!(rows[0]["mime"], "image/jpeg");
        let duplicate=create(&config,&user,&serde_json::json!({"v":1,"scope":"home","path":path,"name":"IMG_FLOW_COPY.jpg","total_bytes":bytes.len(),"idempotency_key":"media-flow-duplicate","media_sha256":digest,"media_captured_at":now,"media_mime":"image/jpeg"})).unwrap();
        assert_eq!(duplicate["state"], "complete");
        assert_eq!(duplicate["duplicate"], true);
        assert_eq!(duplicate["path"], format!("{path}/IMG_FLOW.jpg"));
        assert!(!home.join(path).join("IMG_FLOW_COPY.jpg").exists());
        let conn = db::open(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM media_assets WHERE owner_id=?", params![owner], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(conn.query_row("SELECT count(*) FROM quota_reservations", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
    }

    #[test]
    fn encrypted_folder_addresses_take_no_plain_uploads() {
        let t = tempdir().unwrap();
        let id = "8c3574d3-1a7f-4ed6-91d2-66a40940fa9f";
        let old = format!("__shnas_secure_folder__/{id}");
        fs::create_dir_all(t.path().join(&old)).unwrap();
        for path in [old.clone(), format!("/{old}/trip"), format!(".shnas-vault/{id}")] {
            assert_eq!(
                upload_target_path(t.path(), &path, "a.png").unwrap_err().to_string(),
                "reserved-path",
                "{path}"
            );
        }
        // What was stored there by mistake stays an ordinary file that can be opened, moved and deleted.
        assert!(paths::user_path(t.path(), &format!("{old}/a.png")).is_ok());
        assert!(
            upload_target_path(t.path(), "__shnas_secure_folder__", "a.png").is_ok()
                && upload_target_path(t.path(), "photos", ".shnas-vault").is_ok()
        );
    }

    #[test]
    fn media_hash_mismatch_never_publishes() {
        let t = tempdir().unwrap();
        let root = t.path();
        let config = cfg(root);
        db::initialize(&config).unwrap();
        let owner = "media-hash-user";
        let user = user(owner);
        let now = auth::now();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,?,?,?,'active',0,0,?)",params![owner,"mediahash","user","x",user.quota_bytes,now]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name IN ('resumable_upload','media')", []).unwrap();
        drop(conn);
        let bytes = vec![0xff, 0xd8, 0xff, 0xd9];
        let bad = "0".repeat(64);
        let response=create(&config,&user,&serde_json::json!({"v":1,"scope":"home","path":"Photos/Camera Uploads/2026/08","name":"IMG_BAD.jpg","total_bytes":bytes.len(),"idempotency_key":"media-hash-contract","media_sha256":bad,"media_captured_at":now,"media_mime":"image/jpeg"})).unwrap();
        let upload_id = response["id"].as_str().unwrap().to_owned();
        let home = root.join("homes").join(owner);
        let part = uploads_root(&home).unwrap().join(format!("{upload_id}.part"));
        fs::write(&part, &bytes).unwrap();
        File::open(&part).unwrap().sync_all().unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute(
            "UPDATE upload_sessions SET received_bytes=total_bytes,state='uploading',updated=? WHERE id=?",
            params![auth::now(), upload_id],
        )
        .unwrap();
        drop(conn);
        let error = complete(&config, &user, &upload_id).expect_err("mismatched media digest must fail closed");
        assert!(error.to_string().contains("media-hash-mismatch"), "unexpected: {error:#}");
        assert!(part.is_file());
        assert!(!home.join("Photos/Camera Uploads/2026/08/IMG_BAD.jpg").exists());
        let conn = db::open(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT state FROM upload_sessions WHERE id=?", params![upload_id], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "uploading"
        );
        assert_eq!(conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
    }
}

#[cfg(test)]
mod r216_parallel_directory_tests {
    use super::*;
    #[test]
    fn concurrent_cold_upload_directories_are_idempotent() {
        for round in 0..24 {
            let temp = tempfile::tempdir().unwrap();
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(12));
            std::thread::scope(|scope| {
                let mut jobs = Vec::new();
                for _ in 0..12 {
                    let gate = barrier.clone();
                    let root = temp.path();
                    jobs.push(scope.spawn(move || {
                        gate.wait();
                        parallel_root(root, &format!("cold-{round}"), true)
                    }));
                }
                for job in jobs {
                    assert!(job.join().unwrap().is_ok());
                }
            });
            assert_eq!(
                fs::metadata(temp.path().join(".uploads").join(format!("cold-{round}.parts")))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o770
            );
        }
    }
    #[test]
    fn raced_directory_acceptance_never_accepts_links_or_files() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let base = uploads_root(temp.path()).unwrap();
        let target = temp.path().join("untouched");
        fs::create_dir(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&target, base.join("link.parts")).unwrap();
        assert!(parallel_root(temp.path(), "link", true).is_err());
        assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o700);
        fs::write(base.join("file.parts"), b"unchanged").unwrap();
        assert!(parallel_root(temp.path(), "file", true).is_err());
        assert_eq!(fs::read(base.join("file.parts")).unwrap(), b"unchanged");
        fs::create_dir(base.join("existing.parts")).unwrap();
        fs::set_permissions(base.join("existing.parts"), fs::Permissions::from_mode(0o700)).unwrap();
        assert!(parallel_root(temp.path(), "existing", true).is_ok());
        assert_eq!(fs::metadata(base.join("existing.parts")).unwrap().permissions().mode() & 0o777, 0o700);
    }
}

#[cfg(test)]
#[path = "uploads_fuzz_tests.rs"]
mod fuzz_tests;
