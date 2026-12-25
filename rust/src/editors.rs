use crate::{
    antivirus::{self, CleanArtifact},
    auth::{self, SessionUser},
    config::Config,
    db, files, http_clients, mutations, office_sessions, paths, resource_limits, security,
};
use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::StreamExt;
use once_cell::sync::Lazy;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Mutex,
};
use subtle::ConstantTimeEq;
use tokio::io::AsyncWriteExt;

struct OfficeSource {
    artifact: CleanArtifact,
    label: String,
    expires: i64,
}
static OFFICE_SOURCES: Lazy<Mutex<HashMap<String, OfficeSource>>> = Lazy::new(|| Mutex::new(HashMap::new()));
struct SourceLease(String);
impl Drop for SourceLease {
    fn drop(&mut self) {
        remove_source(&self.0);
    }
}
/// Expired transient bearer sources release their descriptors and byte budget.
/// This is also called by periodic maintenance so an idle source cannot retain
/// the AV cache forever after its converter disconnects.
pub fn cleanup_office_sources() {
    let now = auth::now();
    OFFICE_SOURCES.lock().unwrap().retain(|_, source| source.expires > now);
}

fn hwp_suffixes() -> HashSet<&'static str> {
    ["hwp", "hwpx"].into_iter().collect()
}
fn hwp_native() -> HashSet<&'static str> {
    ["hwp", "hwpx", "hml"].into_iter().collect()
}
fn hwp_convert() -> HashSet<&'static str> {
    [
        "bmp", "docm", "docx", "dotm", "dotx", "epub", "fb2", "gif", "html", "htm", "jpg", "odt", "ott", "pdf", "pdfa",
        "png", "rtf", "txt",
    ]
    .into_iter()
    .collect()
}
fn text_suffixes() -> HashSet<&'static str> {
    [
        "txt", "text", "md", "log", "tsv", "json", "yml", "yaml", "xml", "ini", "conf", "js", "mjs", "ts", "py",
        "java", "c", "cc", "cpp", "h", "go", "rs", "rb", "php", "sh", "css", "html", "htm", "sql", "toml",
    ]
    .into_iter()
    .collect()
}
fn office_types() -> HashMap<&'static str, &'static str> {
    [
        ("docx", "word"),
        ("doc", "word"),
        ("odt", "word"),
        ("rtf", "word"),
        ("txt", "word"),
        ("xlsx", "cell"),
        ("xls", "cell"),
        ("ods", "cell"),
        ("csv", "cell"),
        ("pptx", "slide"),
        ("ppt", "slide"),
        ("odp", "slide"),
    ]
    .into_iter()
    .collect()
}
fn office_editable() -> HashSet<&'static str> {
    ["docx", "xlsx", "pptx", "odt", "ods", "odp", "txt", "csv", "rtf"].into_iter().collect()
}
fn office_save_types() -> HashSet<&'static str> {
    [
        "bmp", "csv", "doc", "docm", "docx", "dot", "dotm", "dotx", "djvu", "epub", "fb2", "fodt", "gif", "htm",
        "html", "jpg", "jpeg", "odt", "ods", "odp", "otp", "ott", "pdf", "pdfa", "png", "pot", "potm", "potx", "pps",
        "ppsm", "ppsx", "ppt", "pptm", "pptx", "rtf", "txt", "xls", "xlsb", "xlsm", "xlsx", "xlt", "xltm", "xltx",
        "xps",
    ]
    .into_iter()
    .collect()
}
fn office_image_types() -> HashSet<&'static str> {
    ["bmp", "gif", "jpg", "jpeg", "png"].into_iter().collect()
}
fn suffix(path: &Path) -> String {
    path.extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase()
}
/// How long a document may stay open and still be saved. What was typed is lost when this ends, so
/// it is long: saving also needs the account, its rights and, in the browser, a session of now.
const EDITING: i64 = 7 * 86400;
fn editor_ttl() -> i64 {
    std::env::var("NAS_EDITOR_GRANT_TTL").ok().and_then(|v| v.parse().ok()).unwrap_or(EDITING).max(60)
}
fn office_editing() -> i64 {
    office_ttl().max(EDITING)
}
fn guest_ttl() -> i64 {
    std::env::var("NAS_GUEST_EDIT_GRANT_TTL").ok().and_then(|v| v.parse().ok()).unwrap_or(300).max(60)
}
fn office_ttl() -> i64 {
    std::env::var("NAS_OFFICE_GRANT_TTL").ok().and_then(|v| v.parse().ok()).unwrap_or(3600).max(60)
}
fn hwp_save_max() -> usize {
    std::env::var("NAS_HWP_SAVE_MAX").ok().and_then(|v| v.parse().ok()).unwrap_or(512 * 1024 * 1024)
}
fn text_max() -> usize {
    std::env::var("NAS_TEXT_EDIT_MAX").ok().and_then(|v| v.parse().ok()).unwrap_or(4 * 1024 * 1024)
}
fn office_save_max() -> usize {
    std::env::var("NAS_OFFICE_SAVE_MAX").ok().and_then(|v| v.parse().ok()).unwrap_or(512 * 1024 * 1024)
}
fn office_public() -> String {
    std::env::var("NAS_OFFICE_PUBLIC_URL").unwrap_or_default().trim_end_matches('/').to_owned()
}
// Editing is an optional capability. An installed editor app supplies the
// internal address; the environment variable remains the fallback so an
// appliance configured before the app store existed keeps editing after upgrade.
fn office_internal() -> String {
    let config = crate::config::current();
    crate::apps::service_url(
        config.as_ref(),
        "documents.edit",
        "onlyoffice",
        &std::env::var("NAS_OFFICE_INTERNAL_URL").unwrap_or_default(),
    )
    .unwrap_or_default()
}
fn callback_base() -> String {
    std::env::var("NAS_OFFICE_CALLBACK_BASE").unwrap_or_default().trim_end_matches('/').to_owned()
}
fn office_jwt_secret() -> String {
    std::env::var("NAS_OFFICE_JWT_SECRET").unwrap_or_default()
}
pub fn office_enabled() -> bool {
    !office_internal().is_empty()
        && !office_public().is_empty()
        && !office_jwt_secret().is_empty()
        && !callback_base().is_empty()
}
fn hmac_hex(key: &[u8], data: &[u8]) -> String {
    hex::encode(security::hmac_sha256(key, data))
}
fn quoted(params: &[(&str, &str)]) -> String {
    let mut s = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in params {
        s.append_pair(k, v);
    }
    s.finish()
}

fn editor_grant(
    config: &Config,
    kind: &str,
    user: &SessionUser,
    scope: &str,
    path: &str,
    expires: i64,
    mtime_ns: i64,
    size: u64,
) -> String {
    let payload = format!("{kind}\0{}\0{scope}\0{path}\0edit\0{expires}\0{mtime_ns}\0{size}", user.id);
    let mac = hmac_hex(&config.secret, format!("shnas/{kind}-grant/v1\0{payload}").as_bytes());
    format!("{expires}.edit.{mtime_ns}.{size}.{}", &mac[..40])
}
#[derive(Clone, Copy)]
pub struct EditorGrant {
    expires: i64,
    pub mtime_ns: i64,
    pub size: u64,
}
fn parse_editor_grant(
    config: &Config,
    kind: &str,
    owner: &str,
    scope: &str,
    path: &str,
    token: &str,
) -> Option<EditorGrant> {
    let p = token.split('.').collect::<Vec<_>>();
    if p.len() != 5 || p[1] != "edit" {
        return None;
    }
    let expires = p[0].parse::<i64>().ok()?;
    let mtime = p[2].parse::<i64>().ok()?;
    let size = p[3].parse::<u64>().ok()?;
    let now = auth::now();
    if expires <= now || expires > now + editor_ttl() * 2 {
        return None;
    }
    let payload = format!("{kind}\0{owner}\0{scope}\0{path}\0edit\0{expires}\0{mtime}\0{size}");
    let mac = hmac_hex(&config.secret, format!("shnas/{kind}-grant/v1\0{payload}").as_bytes());
    if !bool::from(mac[..40].as_bytes().ct_eq(p[4].as_bytes())) {
        return None;
    }
    Some(EditorGrant { expires, mtime_ns: mtime, size })
}
fn meta_mtime_ns(m: &fs::Metadata) -> i64 {
    m.mtime().saturating_mul(1_000_000_000).saturating_add(m.mtime_nsec())
}
/// A file that is there, and is no link.
fn plain_file(path: &Path) -> Result<fs::Metadata> {
    fs::symlink_metadata(path).ok().filter(fs::Metadata::is_file).context("not-found")
}
fn supported(kind: &str, path: &Path) -> bool {
    let ext = suffix(path);
    if kind == "hwp" { hwp_suffixes().contains(ext.as_str()) } else { text_suffixes().contains(ext.as_str()) }
}
fn editor_limit(kind: &str) -> usize {
    if kind == "hwp" { hwp_save_max() } else { text_max() }
}
pub fn editor_body_limit(kind: &str) -> usize {
    editor_limit(kind)
}

/// `copy` is for a file beside this one, which may be saved whatever became of this one.
pub fn editor_staging_path(
    config: &Config,
    user: &SessionUser,
    kind: &str,
    q: &HashMap<String, String>,
    copy: bool,
) -> Result<PathBuf> {
    let owner = q.get("owner").map(String::as_str).unwrap_or("");
    let scope = q.get("scope").map(String::as_str).unwrap_or("home");
    let path = q.get("path").map(String::as_str).unwrap_or("");
    let token = q.get("grant").map(String::as_str).unwrap_or("");
    if owner != user.id {
        bail!("forbidden")
    };
    let grant = parse_editor_grant(config, kind, owner, scope, path, token).context("forbidden")?;
    let root = auth::scope_root(config, user, scope)?;
    let target = paths::user_path(&root, path)?;
    if copy {
        check_copied(config, user, kind, scope, path, &target)?
    } else {
        let m = plain_file(&target)?;
        if !supported(kind, &target) {
            bail!("unsupported-media")
        };
        if meta_mtime_ns(&m) != grant.mtime_ns || m.len() != grant.size {
            bail!("editor-conflict")
        }
    }
    let uploads = mutations::internal_dir(&root, ".uploads")?;
    Ok(uploads.join(format!("{kind}-stream-{}", security::random_token(18))))
}

fn guest_grant(config: &Config, user: &SessionUser, scope: &str, path: &str, expires: i64) -> String {
    let payload = format!("{}\0{}\0{scope}\0{path}\0{expires}", user.id, user.sid);
    let mac = hmac_hex(&config.secret, format!("shNAS/guest-edit-grant/v1\0{payload}").as_bytes());
    format!("{expires}.{mac}")
}
fn guest_grant_valid(config: &Config, user: &SessionUser, scope: &str, path: &str, token: &str) -> bool {
    if !user.guest {
        return false;
    }
    let p = token.split('.').collect::<Vec<_>>();
    if p.len() != 2 {
        return false;
    }
    let Ok(expires) = p[0].parse::<i64>() else { return false };
    let n = auth::now();
    if expires <= n || expires > n + guest_ttl() * 2 {
        return false;
    }
    let expected = guest_grant(config, user, scope, path, expires);
    expected.as_bytes().ct_eq(token.as_bytes()).into()
}
/// Authorize a guest mutation against one uploaded file or an uploaded folder.
///
/// A folder does not have a credential row of its own.  Folder deletion is
/// therefore allowed only when every regular file below it belongs to this
/// guest and has the supplied verifier.  The complete tree is collected and
/// checked before this function returns, so callers never start deleting a
/// partially authorized folder.
pub fn require_guest_file_password(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    root: &Path,
    target: &Path,
    password: Option<&str>,
    recursive: bool,
) -> Result<()> {
    if !user.guest {
        return Ok(());
    }
    if scope != "shared" {
        bail!("guest-scope-forbidden")
    }
    let subject = target.canonicalize()?.to_string_lossy().into_owned();
    // The file-wide budget survives a new anonymous session. A visitor cannot
    // reset guessing limits by clearing cookies or using another browser.
    if !auth::security_budget(config, "guest-file-day", &subject, 100, 86_400)?
        || !auth::security_budget(config, "guest-file-window", &subject, 10, 300)?
        || !auth::security_budget(config, "guest-file-visitor", &format!("{}\0{subject}", user.sid), 5, 300)?
    {
        bail!("guest-file-throttled")
    }
    let password = password.context("guest-file-password-required")?;
    let expected =
        security::guest_file_password_verifier(&config.secret, password).context("guest-file-password-invalid")?;
    let metadata = fs::symlink_metadata(target)?;
    if metadata.file_type().is_symlink() {
        bail!("symlink-mutation-forbidden")
    }

    let mut paths_to_check = Vec::new();
    if metadata.is_file() {
        paths_to_check.push(files::rel(target, root)?);
    } else if metadata.is_dir() && recursive {
        for entry in walkdir::WalkDir::new(target).min_depth(1).follow_links(false) {
            let entry = entry?;
            if entry.file_type().is_symlink() {
                bail!("symlink-mutation-forbidden")
            }
            if entry.file_type().is_file() {
                paths_to_check.push(files::rel(entry.path(), root)?)
            } else if !entry.file_type().is_dir() {
                bail!("guest-file-password-invalid")
            }
        }
    } else if metadata.is_dir() {
        bail!("guest-folder-forbidden")
    } else {
        bail!("guest-file-password-invalid")
    }
    // An empty directory has no durable guest ownership proof.  Letting a
    // guest remove it would allow deletion of another user's empty folder.
    if paths_to_check.is_empty() {
        bail!("guest-file-password-invalid")
    }

    let conn = db::open_readonly(&config.db)?;
    let mut statement = conn.prepare("SELECT verifier FROM guest_file_credentials WHERE owner_id=? AND path=?")?;
    for path in paths_to_check {
        let stored = statement
            .query_row(params![user.id, path], |row| row.get::<_, String>(0))
            .optional()?
            .context("guest-file-password-invalid")?;
        if !bool::from(stored.as_bytes().ct_eq(expected.as_bytes())) {
            bail!("guest-file-password-invalid")
        }
    }
    Ok(())
}

fn guest_password_ok(config: &Config, user: &SessionUser, scope: &str, path: &str, password: &str) -> Result<()> {
    let root = auth::scope_root(config, user, scope)?;
    let target = paths::user_path(&root, path)?;
    require_guest_file_password(config, user, scope, &root, &target, Some(password), false)
}
fn inherit_guest(config: &Config, user: &SessionUser, scope: &str, src: &str, dst: &str) -> Result<()> {
    if !user.guest {
        return Ok(());
    }
    if scope != "shared" {
        bail!("guest-scope-forbidden")
    };
    let n = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let verifier = tx
        .query_row(
            "SELECT verifier FROM guest_file_credentials WHERE owner_id=? AND path=?",
            params![user.id, src],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .context("guest-file-password-invalid")?;
    let expiry = tx
        .query_row("SELECT expires FROM shared_expiries WHERE owner_id=? AND path=?", params![user.id, src], |r| {
            r.get::<_, i64>(0)
        })
        .optional()?
        .filter(|v| *v > n)
        .context("guest-file-password-invalid")?;
    tx.execute(
        "INSERT INTO guest_file_credentials(path,owner_id,verifier,created) VALUES(?,?,?,?)",
        params![dst, user.id, verifier, n],
    )?;
    tx.execute(
        "INSERT INTO shared_expiries(path,owner_id,expires,created) VALUES(?,?,?,?)",
        params![dst, user.id, expiry, n],
    )?;
    tx.commit()?;
    Ok(())
}

fn stage_bytes(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    root: &Path,
    target: &Path,
    bytes: &[u8],
    replace: bool,
    prefix: &str,
) -> Result<fs::Metadata> {
    let old = fs::symlink_metadata(target).ok().filter(|m| m.is_file() && !m.file_type().is_symlink());
    let growth = if replace {
        (bytes.len() as u64).saturating_sub(old.as_ref().map_or(0, files::freed))
    } else {
        bytes.len() as u64
    };
    let owner = mutations::quota_owner_id(user, scope);
    let reservation = mutations::check_quota(config, owner.as_deref(), root, scope, growth)?;
    let result = (|| -> Result<fs::Metadata> {
        let written = if user.guest {
            if replace && old.is_none() {
                bail!("editor-conflict")
            }
            let mut staging = tempfile::Builder::new().prefix("editor-").tempfile_in(source_root(config)?)?;
            staging.write_all(bytes)?;
            staging.as_file().sync_all()?;
            let path = staging.into_temp_path();
            let artifact = antivirus::scan_private_source(config, &path)?;
            crate::uploads::publish_scanned(config, &artifact, target, if replace { old.as_ref() } else { None })?;
            fs::symlink_metadata(target)?
        } else {
            if replace && target.exists() {
                let _ = mutations::capture_version(config, user, scope, root, target);
            }
            let uploads = mutations::internal_dir(root, ".uploads")?;
            let staging = uploads.join(format!("{prefix}-{}", security::random_token(18)));
            let published = (|| -> Result<fs::Metadata> {
                let mut file = OpenOptions::new().write(true).create_new(true).mode(0o660).open(&staging)?;
                file.write_all(bytes)?;
                file.sync_all()?;
                let written = file.metadata()?;
                if replace {
                    fs::rename(&staging, target)?
                } else {
                    mutations::rename_noreplace(&staging, target)?
                }
                Ok(written)
            })();
            if published.is_err() {
                let _ = fs::remove_file(&staging);
            }
            published?
        };
        mutations::cooperative_permissions(target)?;
        let relative = files::rel(target, root)?;
        let namespace = crate::content_identity::namespace(&user.id, scope);
        if let Some(old) = old.as_ref().filter(|_| replace) {
            let new = fs::symlink_metadata(target)?;
            crate::comments::replaced(config, &namespace, &relative, (old.dev(), old.ino()), (new.dev(), new.ino()))
        }
        let _ = antivirus::enqueue(config, &namespace, &relative, "upload");
        let _ = crate::catalog::mark_dirty(config, &namespace, &relative, "file.editor-saved", None);
        Ok(written)
    })();
    mutations::release_quota(config, reservation.as_deref());
    result
}
fn stage_file(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    root: &Path,
    target: &Path,
    staging: &Path,
    size: u64,
    replace: bool,
) -> Result<()> {
    let old = fs::symlink_metadata(target).ok().filter(|m| m.is_file() && !m.file_type().is_symlink());
    let growth = if replace { size.saturating_sub(old.as_ref().map_or(0, files::freed)) } else { size };
    let owner = mutations::quota_owner_id(user, scope);
    let reservation = mutations::check_quota(config, owner.as_deref(), root, scope, growth)?;
    let result = (|| -> Result<()> {
        if !staging.is_file()
            || staging.symlink_metadata()?.file_type().is_symlink()
            || staging.metadata()?.len() != size
        {
            bail!("invalid-editor-body")
        }
        if user.guest {
            if replace && old.is_none() {
                bail!("editor-conflict")
            }
            let artifact = antivirus::scan_private_source(config, staging)?;
            if artifact.size != size {
                bail!("invalid-editor-body")
            }
            crate::uploads::publish_scanned(config, &artifact, target, if replace { old.as_ref() } else { None })?;
            let _ = fs::remove_file(staging);
        } else {
            if replace && target.exists() {
                let _ = mutations::capture_version(config, user, scope, root, target);
            }
            if replace { fs::rename(staging, target)? } else { mutations::rename_noreplace(staging, target)? }
        }
        mutations::cooperative_permissions(target)?;
        let relative = files::rel(target, root)?;
        let namespace = crate::content_identity::namespace(&user.id, scope);
        if let Some(old) = old.as_ref().filter(|_| replace) {
            let new = fs::symlink_metadata(target)?;
            crate::comments::replaced(config, &namespace, &relative, (old.dev(), old.ino()), (new.dev(), new.ino()))
        }
        let _ = antivirus::enqueue(config, &namespace, &relative, "upload");
        let _ = crate::catalog::mark_dirty(config, &namespace, &relative, "file.editor-saved", None);
        Ok(())
    })();
    mutations::release_quota(config, reservation.as_deref());
    result
}
async fn stage_bytes_async(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    root: &Path,
    target: &Path,
    bytes: Vec<u8>,
    replace: bool,
    prefix: &str,
) -> Result<fs::Metadata> {
    let config = config.clone();
    let user = user.clone();
    let scope = scope.to_owned();
    let root = root.to_path_buf();
    let target = target.to_path_buf();
    let prefix = prefix.to_owned();
    tokio::task::spawn_blocking(move || stage_bytes(&config, &user, &scope, &root, &target, &bytes, replace, &prefix))
        .await?
}
async fn stage_file_async(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    root: &Path,
    target: &Path,
    staging: &Path,
    size: u64,
    replace: bool,
) -> Result<()> {
    let config = config.clone();
    let user = user.clone();
    let scope = scope.to_owned();
    let root = root.to_path_buf();
    let target = target.to_path_buf();
    let staging = staging.to_path_buf();
    tokio::task::spawn_blocking(move || stage_file(&config, &user, &scope, &root, &target, &staging, size, replace))
        .await?
}

pub fn editor_save_staged(
    config: &Config,
    user: &SessionUser,
    kind: &str,
    q: &HashMap<String, String>,
    staging: &Path,
    size: u64,
) -> Result<Value> {
    let owner = q.get("owner").map(String::as_str).unwrap_or("");
    let scope = q.get("scope").map(String::as_str).unwrap_or("home");
    let path = q.get("path").map(String::as_str).unwrap_or("");
    let token = q.get("grant").map(String::as_str).unwrap_or("");
    if owner != user.id {
        bail!("forbidden")
    };
    let grant = parse_editor_grant(config, kind, owner, scope, path, token).context("forbidden")?;
    if size > editor_limit(kind) as u64 {
        bail!("invalid-editor-body")
    };
    if kind == "hwp" && size == 0 {
        bail!("editor-empty-result")
    };
    let root = auth::scope_root(config, user, scope)?;
    mutations::require_scope_write(config, user, scope)?;
    mutations::require_shared_owner(config, user, scope, path, false)?;
    let target = paths::user_path(&root, path)?;
    let m = plain_file(&target)?;
    if !supported(kind, &target) {
        bail!("unsupported-media")
    };
    if meta_mtime_ns(&m) != grant.mtime_ns || m.len() != grant.size {
        bail!("editor-conflict")
    };
    stage_file(config, user, scope, &root, &target, staging, size, true)?;
    mutations::audit_event(config, &user.id, &format!("{kind}.save"), path, json!(size))?;
    Ok(json!({"saved":true,"size":size}))
}

/// What a page needs to read and save a file as it is now. The right ends at `expires`.
fn editor_links(
    config: &Config,
    kind: &str,
    user: &SessionUser,
    scope: &str,
    path: &str,
    expires: i64,
    m: &fs::Metadata,
) -> Value {
    let mtime = meta_mtime_ns(m);
    let grant = editor_grant(config, kind, user, scope, path, expires, mtime, m.len());
    let query = quoted(&[("owner", &user.id), ("scope", scope), ("path", path), ("grant", &grant)]);
    let link = |action: &str| format!("/api/v2/files/{kind}-{action}?{query}");
    json!({
        "grant": grant, "expires": expires, "size": m.len(), "mtime_ns": mtime,
        "content_url": link("content"), "save_url": link("save"), "save_as_url": link("save-as"),
    })
}
/// A copy may be saved after the file itself was moved or deleted: what somebody wrote must not be
/// lost with it. Guests need the file, because its password goes on to the copy.
fn check_copied(config: &Config, user: &SessionUser, kind: &str, scope: &str, path: &str, file: &Path) -> Result<()> {
    if !supported(kind, file) {
        bail!("unsupported-media")
    }
    match fs::symlink_metadata(file) {
        Ok(m) if m.is_file() => mutations::require_shared_owner(config, user, scope, path, false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if user.guest {
                bail!("not-found")
            }
            Ok(())
        }
        _ => bail!("unsupported-media"),
    }
}

pub fn editor_session(config: &Config, user: &SessionUser, kind: &str, body: &Value) -> Result<Value> {
    if body.get("v").and_then(Value::as_i64) != Some(1) {
        bail!("invalid-editor-dto")
    };
    let scope = body.get("scope").and_then(Value::as_str).unwrap_or("home");
    let relative = body.get("path").and_then(Value::as_str).unwrap_or("");
    let root = auth::scope_root(config, user, scope)?;
    mutations::require_scope_write(config, user, scope)?;
    let source = paths::user_path(&root, relative)?;
    let m = plain_file(&source)?;
    if !supported(kind, &source) {
        bail!("unsupported-media")
    };
    mutations::require_shared_owner(config, user, scope, relative, false)?;
    if user.guest
        && !guest_grant_valid(
            config,
            user,
            scope,
            relative,
            body.get("guest_edit_grant").and_then(Value::as_str).unwrap_or(""),
        )
    {
        bail!("guest-file-password-invalid")
    };
    if m.len() > editor_limit(kind) as u64 {
        bail!("editor-source-too-large")
    };
    let expires = auth::now() + editor_ttl();
    let mut out = editor_links(config, kind, user, scope, relative, expires, &m);
    out["v"] = json!(1);
    out["kind"] = json!(kind);
    out["file_name"] = json!(source.file_name().and_then(|v| v.to_str()).unwrap_or(""));
    if kind == "hwp" {
        out["format"] = json!(if suffix(&source) == "hwpx" { "hwpx" } else { "hwp" });
        out["studio_url"] = json!("/assets/vendor/rhwp/index.html")
    } else {
        out["encoding"] = json!("utf-8")
    };
    mutations::audit_event(config, &user.id, &format!("{kind}.session"), relative, json!("edit"))?;
    Ok(out)
}
pub fn editor_content(
    config: &Config,
    user: &SessionUser,
    kind: &str,
    q: &HashMap<String, String>,
) -> Result<(PathBuf, String)> {
    let owner = q.get("owner").map(String::as_str).unwrap_or("");
    let scope = q.get("scope").map(String::as_str).unwrap_or("home");
    let path = q.get("path").map(String::as_str).unwrap_or("");
    let token = q.get("grant").map(String::as_str).unwrap_or("");
    if owner != user.id {
        bail!("forbidden")
    };
    let grant = parse_editor_grant(config, kind, owner, scope, path, token).context("forbidden")?;
    let root = auth::scope_root(config, user, scope)?;
    let source = paths::user_path(&root, path)?;
    let m = plain_file(&source)?;
    if !supported(kind, &source) {
        bail!("unsupported-media")
    };
    if meta_mtime_ns(&m) != grant.mtime_ns || m.len() != grant.size {
        bail!("editor-conflict")
    };
    if m.len() > editor_limit(kind) as u64 {
        bail!("editor-source-too-large")
    };
    Ok((source.clone(), source.file_name().and_then(|v| v.to_str()).unwrap_or("file").to_owned()))
}
pub fn editor_save(
    config: &Config,
    user: &SessionUser,
    kind: &str,
    q: &HashMap<String, String>,
    payload: &[u8],
) -> Result<Value> {
    let owner = q.get("owner").map(String::as_str).unwrap_or("");
    let scope = q.get("scope").map(String::as_str).unwrap_or("home");
    let path = q.get("path").map(String::as_str).unwrap_or("");
    let token = q.get("grant").map(String::as_str).unwrap_or("");
    if owner != user.id {
        bail!("forbidden")
    };
    let grant = parse_editor_grant(config, kind, owner, scope, path, token).context("forbidden")?;
    if payload.len() > editor_limit(kind) {
        bail!("invalid-editor-body")
    };
    if kind == "hwp" && payload.is_empty() {
        bail!("editor-empty-result")
    };
    if kind == "text" && std::str::from_utf8(payload).is_err() {
        bail!("invalid-text-encoding")
    };
    let root = auth::scope_root(config, user, scope)?;
    mutations::require_scope_write(config, user, scope)?;
    mutations::require_shared_owner(config, user, scope, path, false)?;
    let target = paths::user_path(&root, path)?;
    let m = plain_file(&target)?;
    if !supported(kind, &target) {
        bail!("unsupported-media")
    };
    if meta_mtime_ns(&m) != grant.mtime_ns || m.len() != grant.size {
        bail!("editor-conflict")
    };
    let written = stage_bytes(config, user, scope, &root, &target, payload, true, kind)?;
    mutations::audit_event(config, &user.id, &format!("{kind}.save"), path, json!(payload.len()))?;
    // The next save is for the file as it is now, so the page need not ask again.
    let mut out = editor_links(config, kind, user, scope, path, grant.expires, &written);
    out["saved"] = json!(true);
    Ok(out)
}

pub async fn editor_save_as(
    config: &Config,
    user: &SessionUser,
    kind: &str,
    q: &HashMap<String, String>,
    mut payload: Vec<u8>,
) -> Result<Value> {
    let owner = q.get("owner").map(String::as_str).unwrap_or("");
    let scope = q.get("scope").map(String::as_str).unwrap_or("home");
    let src = q.get("path").map(String::as_str).unwrap_or("");
    let token = q.get("grant").map(String::as_str).unwrap_or("");
    let grant =
        parse_editor_grant(config, kind, owner, scope, src, token).filter(|_| owner == user.id).context("forbidden")?;
    let root = auth::scope_root(config, user, scope)?;
    mutations::require_scope_write(config, user, scope)?;
    let target = paths::user_path(&root, src)?;
    check_copied(config, user, kind, scope, src, &target)?;
    let mut name = q.get("name").map(|v| v.trim().to_owned()).unwrap_or_default();
    let requested = q.get("format").map(|v| v.trim_start_matches('.').to_ascii_lowercase()).unwrap_or_default();
    if name.is_empty() {
        bail!("invalid-save-as-name")
    };
    if Path::new(&name).extension().is_none() {
        let default_ext = suffix(&target);
        let chosen = if requested.is_empty() { default_ext.as_str() } else { requested.as_str() };
        name.push('.');
        name.push_str(chosen)
    }
    paths::valid_name(&name)?;
    let out = suffix(Path::new(&name));
    if !requested.is_empty() && out != requested {
        bail!("invalid-save-as-name")
    };
    if kind == "hwp" && !hwp_native().contains(out.as_str()) && !hwp_convert().contains(out.as_str()) {
        bail!("invalid-save-as-name")
    };
    if kind == "text" && !text_suffixes().contains(out.as_str()) {
        bail!("invalid-save-as-name")
    };
    if payload.len() > editor_limit(kind) {
        bail!("invalid-editor-body")
    };
    if kind == "hwp" && payload.is_empty() {
        bail!("editor-empty-result")
    };
    if kind == "text" && std::str::from_utf8(&payload).is_err() {
        bail!("invalid-text-encoding")
    };
    if kind == "hwp" && !hwp_native().contains(out.as_str()) {
        payload = office_convert_bytes(config, &payload, &suffix(&target), &out, &name).await?
    }
    let dir = paths::user_path(&root, q.get("directory").map(String::as_str).unwrap_or(""))?;
    if !dir.is_dir() || dir.symlink_metadata()?.file_type().is_symlink() {
        bail!("invalid-save-as-path")
    };
    let destination = dir.join(&name);
    let written =
        stage_bytes_async(config, user, scope, &root, &destination, payload, false, &format!("{kind}-copy")).await?;
    let relative = files::rel(&destination, &root)?;
    if scope == "shared" {
        if user.guest {
            inherit_guest(config, user, scope, src, &relative)?
        } else {
            mutations::register_shared_owner(config, &user.id, &relative)?
        }
    }
    mutations::audit_event(config, &user.id, &format!("{kind}.save_as"), &relative, json!(written.len()))?;
    // The page goes on with the new file. A guest needs its password for that.
    let mut out = if user.guest {
        json!({"size": written.len()})
    } else {
        editor_links(config, kind, user, scope, &relative, grant.expires, &written)
    };
    out["saved"] = json!(true);
    out["path"] = json!(relative);
    Ok(out)
}

pub async fn editor_save_as_staged(
    config: &Config,
    user: &SessionUser,
    kind: &str,
    q: &HashMap<String, String>,
    staging: PathBuf,
    size: u64,
) -> Result<Value> {
    let owner = q.get("owner").map(String::as_str).unwrap_or("");
    let scope = q.get("scope").map(String::as_str).unwrap_or("home");
    let src = q.get("path").map(String::as_str).unwrap_or("");
    let token = q.get("grant").map(String::as_str).unwrap_or("");
    if owner != user.id || parse_editor_grant(config, kind, owner, scope, src, token).is_none() {
        bail!("forbidden")
    };
    if size > editor_limit(kind) as u64 || size == 0 {
        bail!("invalid-editor-body")
    };
    let root = auth::scope_root(config, user, scope)?;
    mutations::require_scope_write(config, user, scope)?;
    let target = paths::user_path(&root, src)?;
    check_copied(config, user, kind, scope, src, &target)?;
    let mut name = q.get("name").map(|v| v.trim().to_owned()).unwrap_or_default();
    let requested = q.get("format").map(|v| v.trim_start_matches('.').to_ascii_lowercase()).unwrap_or_default();
    if name.is_empty() {
        bail!("invalid-save-as-name")
    };
    if Path::new(&name).extension().is_none() {
        let default_ext = suffix(&target);
        let chosen = if requested.is_empty() { default_ext.as_str() } else { requested.as_str() };
        name.push('.');
        name.push_str(chosen)
    }
    paths::valid_name(&name)?;
    let out = suffix(Path::new(&name));
    if !requested.is_empty() && out != requested {
        bail!("invalid-save-as-name")
    };
    if kind == "hwp" && !hwp_native().contains(out.as_str()) && !hwp_convert().contains(out.as_str()) {
        bail!("invalid-save-as-name")
    };
    if kind != "hwp" {
        bail!("invalid-editor-body")
    };
    let dir = paths::user_path(&root, q.get("directory").map(String::as_str).unwrap_or(""))?;
    if !dir.is_dir() || dir.symlink_metadata()?.file_type().is_symlink() {
        bail!("invalid-save-as-path")
    };
    let destination = dir.join(&name);
    let (final_stage, final_size) = if hwp_native().contains(out.as_str()) {
        (staging, size)
    } else {
        let uploads = mutations::internal_dir(&root, ".uploads")?;
        office_convert_file(config, staging, &suffix(&target), &out, &name, &uploads).await?
    };
    stage_file_async(config, user, scope, &root, &destination, &final_stage, final_size, false).await?;
    let relative = files::rel(&destination, &root)?;
    if scope == "shared" {
        if user.guest {
            inherit_guest(config, user, scope, src, &relative)?
        } else {
            mutations::register_shared_owner(config, &user.id, &relative)?
        }
    }
    mutations::audit_event(config, &user.id, "hwp.save_as", &relative, json!(final_size))?;
    Ok(json!({"saved":true,"size":final_size,"path":relative}))
}

pub fn guest_edit(config: &Config, user: &SessionUser, body: &Value, password: &str) -> Result<Value> {
    if !user.guest {
        bail!("guest-scope-forbidden")
    };
    if body.get("v").and_then(Value::as_i64) != Some(1) {
        bail!("invalid-editor-dto")
    };
    let scope = body.get("scope").and_then(Value::as_str).unwrap_or("shared");
    let path = body.get("path").and_then(Value::as_str).unwrap_or("");
    let root = auth::scope_root(config, user, scope)?;
    let source = paths::user_path(&root, path)?;
    plain_file(&source)?;
    guest_password_ok(config, user, scope, path, password)?;
    let ext = suffix(&source);
    if !office_editable().contains(ext.as_str())
        && !hwp_suffixes().contains(ext.as_str())
        && !text_suffixes().contains(ext.as_str())
    {
        bail!("unsupported-media")
    };
    let expires = auth::now() + guest_ttl();
    Ok(json!({"v":1,"grant":guest_grant(config,user,scope,path,expires),"expires":expires}))
}

fn office_grant(config: &Config, owner: &str, scope: &str, path: &str, expires: i64, mode: &str, epoch: i64) -> String {
    let payload = format!("shnas/office-grant/v2\0{owner}\0{scope}\0{path}\0{mode}\0{expires}\0{epoch}");
    let mac = hmac_hex(&config.secret, payload.as_bytes());
    format!("{expires}.{mode}.{epoch}.{}", &mac[..40])
}
fn office_grant_valid(config: &Config, owner: &str, scope: &str, path: &str, token: &str) -> Option<String> {
    let p = token.split('.').collect::<Vec<_>>();
    if p.len() != 4 || !matches!(p[1], "edit" | "view") {
        return None;
    }
    let expires = p[0].parse::<i64>().ok()?;
    let epoch = p[2].parse::<i64>().ok()?;
    let now = auth::now();
    if expires <= now || expires > now + office_editing() * 2 {
        return None;
    }
    let expected = office_grant(config, owner, scope, path, expires, p[1], epoch);
    if !bool::from(expected.as_bytes().ct_eq(token.as_bytes())) {
        return None;
    }
    crate::public_files::principal(config, owner, Some(epoch)).ok()?;
    Some(p[1].to_owned())
}
fn office_read_grant(
    config: &Config,
    owner: &str,
    scope: &str,
    path: &str,
    expires: i64,
    epoch: i64,
    digest: &str,
) -> String {
    let payload = format!("shnas/office-read/v2\0{owner}\0{scope}\0{path}\0{expires}\0{epoch}\0{digest}");
    let mac = hmac_hex(&config.secret, payload.as_bytes());
    format!("{expires}.{epoch}.{digest}.{}", &mac[..40])
}
fn parse_office_read_grant(
    config: &Config,
    owner: &str,
    scope: &str,
    path: &str,
    token: &str,
) -> Option<(i64, String)> {
    let p = token.split('.').collect::<Vec<_>>();
    if p.len() != 4 {
        return None;
    }
    let expires = p[0].parse::<i64>().ok()?;
    let epoch = p[1].parse::<i64>().ok()?;
    let digest = p[2];
    let now = auth::now();
    if expires <= now
        || expires > now + office_ttl() * 2
        || digest.len() != 64
        || !digest.bytes().all(|v| v.is_ascii_hexdigit())
    {
        return None;
    }
    let expected = office_read_grant(config, owner, scope, path, expires, epoch, digest);
    if !bool::from(expected.as_bytes().ct_eq(token.as_bytes())) {
        return None;
    }
    Some((epoch, digest.to_owned()))
}

fn jwt(payload: &Value) -> Result<String> {
    let secret = office_jwt_secret();
    if secret.is_empty() {
        bail!("office-disabled")
    };
    let head = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&json!({"alg":"HS256","typ":"JWT"}))?);
    let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(payload)?);
    let signing = format!("{head}.{body}");
    let sig = URL_SAFE_NO_PAD.encode(security::hmac_sha256(secret.as_bytes(), signing.as_bytes()));
    Ok(format!("{signing}.{sig}"))
}
fn jwt_payload(token: &str) -> Option<Value> {
    let p = token.split('.').collect::<Vec<_>>();
    if p.len() != 3 {
        return None;
    }
    let secret = office_jwt_secret();
    let signing = format!("{}.{}", p[0], p[1]);
    let sig = URL_SAFE_NO_PAD.encode(security::hmac_sha256(secret.as_bytes(), signing.as_bytes()));
    if !bool::from(sig.as_bytes().ct_eq(p[2].as_bytes())) {
        return None;
    }
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(p[1]).ok()?).ok()
}
fn load_user(config: &Config, id: &str) -> Result<SessionUser> {
    let conn = db::open_readonly(&config.db)?;
    conn.query_row("SELECT id,username,role,state,quota_bytes,must_change_password,session_epoch,guest,created,COALESCE(password_changed,0),COALESCE(privacy_mode,0),COALESCE(display_name,''),COALESCE(email,''),COALESCE(timezone,''),COALESCE(locale,'') FROM users WHERE id=? AND state NOT IN ('disabled','retired')",params![id],|r|Ok(SessionUser{id:r.get(0)?,username:r.get(1)?,role:r.get(2)?,state:r.get(3)?,quota_bytes:r.get(4)?,must_change_password:r.get::<_,i64>(5)?!=0,session_epoch:r.get(6)?,guest:r.get::<_,i64>(7)?!=0,created:r.get(8)?,password_changed:r.get(9)?,privacy_mode:r.get::<_,i64>(10)?!=0,display_name:r.get(11)?,email:r.get(12)?,timezone:r.get(13)?,locale:r.get(14)?,csrf:String::new(),sid:String::new(),restricted:false,device_id:String::new()})).map_err(Into::into)
}

pub fn office_session(config: &Config, user: &SessionUser, body: &Value) -> Result<Value> {
    if !office_enabled() {
        bail!("office-disabled")
    };
    if body.get("v").and_then(Value::as_i64) != Some(1) {
        bail!("invalid-office-dto")
    };
    let scope = body.get("scope").and_then(Value::as_str).unwrap_or("home");
    let path = body.get("path").and_then(Value::as_str).unwrap_or("");
    let mode = body.get("mode").and_then(Value::as_str).unwrap_or("edit");
    if !matches!(mode, "edit" | "view") {
        bail!("invalid-office-dto")
    };
    let lang = match body.get("lang").and_then(Value::as_str).unwrap_or("en") {
        "ko" => "ko",
        _ => "en",
    };
    let root = auth::scope_root(config, user, scope)?;
    let source = paths::user_path(&root, path)?;
    let m = plain_file(&source)?;
    let ext = suffix(&source);
    let kind = *office_types().get(ext.as_str()).context("unsupported-media")?;
    if mode == "edit" {
        if !office_editable().contains(ext.as_str()) {
            bail!("unsupported-media")
        };
        mutations::require_scope_write(config, user, scope)?;
        mutations::require_shared_owner(config, user, scope, path, false)?;
        if user.guest
            && !guest_grant_valid(
                config,
                user,
                scope,
                path,
                body.get("guest_edit_grant").and_then(Value::as_str).unwrap_or(""),
            )
        {
            bail!("guest-file-password-invalid")
        }
    }
    let relative = files::rel(&source, &root)?;
    let namespace = crate::content_identity::namespace(&user.id, scope);
    let artifact = crate::public_files::open(config, &namespace, &relative)?;
    let expires = auth::now() + office_ttl();
    let resource_key = format!("{}\0{}\0{}", user.id, scope, path);
    let _ = resource_limits::hold(
        config,
        resource_limits::OFFICE,
        &resource_key,
        resource_limits::office_request_bytes(m.len(), false),
        office_ttl() + 300,
    );
    let grant = office_grant(config, &user.id, scope, path, auth::now() + office_editing(), mode, user.session_epoch);
    let key =
        office_sessions::open(&config.db, &namespace, &relative, &artifact.digest, mode == "edit", office_editing())?;
    let read_grant = office_read_grant(config, &user.id, scope, path, expires, user.session_epoch, &artifact.digest);
    let base = if callback_base().is_empty() { office_public() } else { callback_base() };
    let query = quoted(&[("owner", &user.id), ("scope", scope), ("path", path), ("grant", &grant)]);
    let read_query = quoted(&[("owner", &user.id), ("scope", scope), ("path", path), ("grant", &read_grant)]);
    let fetch = format!("{base}/api/v2/files/office-content?{read_query}");
    let callback = format!("{base}/api/v2/files/office-callback?{query}");
    let mut cfg = json!({"document":{"fileType":ext,"key":key,"title":source.file_name().and_then(|v|v.to_str()).unwrap_or("file"),"url":fetch,"permissions":{"edit":mode=="edit","download":true,"print":true}},"documentType":kind,"editorConfig":{"mode":mode,"lang":lang,"callbackUrl":callback,"user":{"id":user.id,"name":user.username},"customization":{"autosave":true,"forcesave":true}}});
    cfg["token"] = json!(jwt(&cfg)?);
    mutations::audit_event(config, &user.id, "office.session", path, json!(mode))?;
    let save_query = quoted(&[("owner", &user.id), ("scope", scope), ("path", path), ("grant", &grant)]);
    Ok(
        json!({"v":1,"server":office_public(),"key":key,"mode":mode,"expires":expires,"save_as_url":format!("/api/v2/files/office-save-as?{save_query}"),"convert_save_url":format!("/api/v2/files/office-convert-save?{save_query}"),"config":cfg}),
    )
}
pub fn office_content(config: &Config, q: &HashMap<String, String>) -> Result<(CleanArtifact, String)> {
    if !office_enabled() {
        bail!("office-disabled")
    }
    office_content_inner(config, q)
}
fn office_content_inner(config: &Config, q: &HashMap<String, String>) -> Result<(CleanArtifact, String)> {
    let owner = q.get("owner").map(String::as_str).unwrap_or("");
    let scope = q.get("scope").map(String::as_str).unwrap_or("home");
    let path = q.get("path").map(String::as_str).unwrap_or("");
    let (epoch, digest) =
        parse_office_read_grant(config, owner, scope, path, q.get("grant").map(String::as_str).unwrap_or(""))
            .context("forbidden")?;
    let user = crate::public_files::principal(config, owner, Some(epoch)).map_err(|_| anyhow::anyhow!("forbidden"))?;
    let root = auth::scope_root(config, &user, scope)?;
    let source = paths::user_path(&root, path)?;
    if !office_types().contains_key(suffix(&source).as_str()) {
        bail!("unsupported-media")
    }
    let relative = files::rel(&source, &root)?;
    let artifact = crate::public_files::open(config, &crate::content_identity::namespace(&user.id, scope), &relative)?;
    if artifact.digest != digest {
        bail!("office-source-version-changed")
    }
    Ok((artifact, source.file_name().and_then(|v| v.to_str()).unwrap_or("file").to_owned()))
}

/// Where to fetch what the editor made. It names the address the browser uses, which may carry a
/// certificate only that browser accepts, so the same path is asked from the editor directly.
fn result_address(raw: &str, internal: &str, public: &str) -> Result<url::Url> {
    let bad = || anyhow::anyhow!("office-bad-result-url");
    let given = url::Url::parse(raw).map_err(|_| bad())?;
    let same = |other: &url::Url| {
        other.host_str() == given.host_str() && other.port_or_known_default() == given.port_or_known_default()
    };
    if !matches!(given.scheme(), "http" | "https") {
        bail!("office-bad-result-url")
    }
    let internal = url::Url::parse(internal).ok();
    if internal.as_ref().is_some_and(same) {
        return Ok(given);
    }
    // "/office-server" stands for the address the visitor used, whichever it was.
    let folder = match url::Url::parse(public) {
        Ok(public) if same(&public) => public.path().trim_end_matches('/').to_owned(),
        Err(_) if public.starts_with('/') && given.path().starts_with(&format!("{public}/")) => public.to_owned(),
        _ => bail!("office-bad-result-url"),
    };
    let Some(mut address) = internal else { return Ok(given) };
    let path = given.path().strip_prefix(&folder).filter(|rest| rest.starts_with('/')).unwrap_or(given.path());
    address.set_path(&format!("{}{path}", address.path().trim_end_matches('/')));
    address.set_query(given.query());
    Ok(address)
}

async fn fetch_result(url: &str) -> Result<Vec<u8>> {
    let parsed = result_address(url, &office_internal(), &office_public())?;
    let mut res = http_clients::office().get(parsed).timeout(std::time::Duration::from_secs(60)).send().await?;
    if !res.status().is_success() {
        bail!("office-unreachable")
    };
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await? {
        if bytes.len() + chunk.len() > office_save_max() {
            bail!("office-result-too-large")
        };
        bytes.extend_from_slice(&chunk)
    }
    if bytes.is_empty() {
        bail!("office-empty-result")
    };
    Ok(bytes)
}
fn end_session(config: &Config, owner: &str, scope: &str, key: &str) {
    let namespace = crate::content_identity::namespace(owner, scope);
    if let Err(error) = db::open(&config.db).and_then(|conn| office_sessions::close(&conn, key, &namespace)) {
        eprintln!("office session: {error:#}"); // it goes away by itself later
    }
}

/// Writes what the document server saved. A file that somebody changed, moved or deleted since is
/// left alone and the document becomes a file of its own next to it, for this and every later save.
/// Returns where it is now and whether that is such a copy, made just now.
fn save_edited(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    root: &Path,
    asked: &str,
    key: &str,
    bytes: &[u8],
) -> Result<(String, bool)> {
    // One after the other: whether the file is still ours is asked and answered in here.
    static SAVING: Mutex<()> = Mutex::new(());
    let _turn = SAVING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let namespace = crate::content_identity::namespace(&user.id, scope);
    let conn = db::open_readonly(&config.db)?;
    let session = office_sessions::find(&conn, key, &namespace)?;
    drop(conn);
    let target = match &session {
        // A name from the file system, not one from an address.
        Some(session) => paths::user_path(root, &session.path)?,
        None => paths::user_path(root, asked)?,
    };
    let there = fs::symlink_metadata(&target).is_ok_and(|meta| meta.is_file());
    let now = if there { Some(mutations::sha256_file(&target)?) } else { None };
    let edited = hex::encode(security::sha256(bytes));
    let ours = session.as_ref().is_none_or(|session| now.as_ref() == Some(&session.digest));
    let mut copied = false;
    let written = if now.as_ref() == Some(&edited) {
        files::rel(&target, root)?
    } else if there && ours {
        let relative = files::rel(&target, root)?;
        mutations::require_shared_owner(config, user, scope, &relative, false)?;
        stage_bytes(config, user, scope, root, &target, bytes, true, "office")?;
        relative
    } else {
        copied = true;
        save_beside(config, user, scope, root, asked, &target, bytes)?
    };
    let conn = db::open(&config.db)?;
    office_sessions::saved(&conn, key, &namespace, &written, &edited)?;
    Ok((written, copied))
}

/// Puts the document next to `target` under a free name, or under its own if nothing is there.
fn save_beside(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    root: &Path,
    asked: &str,
    target: &Path,
    bytes: &[u8],
) -> Result<String> {
    let folder = target.parent().filter(|folder| folder.is_dir()).unwrap_or(root);
    let stem = target.file_stem().and_then(|name| name.to_str()).unwrap_or("document");
    let mut end = stem.len().min(200); // room for the addition in a name of at most 255 bytes
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    let (stem, suffix) = (&stem[..end], suffix(target));
    let word = if user.locale.starts_with("en") { "edited copy" } else { "편집본" };
    for number in 0..100 {
        let name = match number {
            0 => format!("{stem}.{suffix}"),
            1 => format!("{stem} ({word}).{suffix}"),
            number => format!("{stem} ({word} {number}).{suffix}"),
        };
        let place = folder.join(name);
        if fs::symlink_metadata(&place).is_ok() {
            continue;
        }
        match stage_bytes(config, user, scope, root, &place, bytes, false, "office-copy") {
            Err(error) if mutations::is_exists_error(&error) => continue,
            result => drop(result?),
        }
        let relative = files::rel(&place, root)?;
        if scope == "shared" {
            if user.guest {
                inherit_guest(config, user, scope, asked, &relative)?
            } else {
                mutations::register_shared_owner(config, &user.id, &relative)?
            }
        }
        return Ok(relative);
    }
    bail!("editor-conflict")
}

/// Tells an open editor that its document is saved to another file than the one it opened.
pub fn office_place(config: &Config, user: &SessionUser, q: &HashMap<String, String>) -> Result<Value> {
    let get = |name: &str| q.get(name).map(String::as_str).unwrap_or("");
    auth::scope_root(config, user, get("scope"))?;
    let namespace = crate::content_identity::namespace(&user.id, get("scope"));
    let conn = db::open_readonly(&config.db)?;
    let session = office_sessions::find(&conn, get("key"), &namespace)?;
    Ok(json!({"v":1,"path":session.map(|session| session.path)}))
}

pub async fn office_callback(
    config: &Config,
    q: &HashMap<String, String>,
    headers: &axum::http::HeaderMap,
    body: &Value,
) -> Result<Value> {
    if !office_enabled() {
        bail!("office-disabled")
    };
    let owner = q.get("owner").map(String::as_str).unwrap_or("");
    let scope = q.get("scope").map(String::as_str).unwrap_or("home");
    let path = q.get("path").map(String::as_str).unwrap_or("");
    if office_grant_valid(config, owner, scope, path, q.get("grant").map(String::as_str).unwrap_or("")).as_deref()
        != Some("edit")
    {
        bail!("forbidden")
    };
    let token = body
        .get("token")
        .and_then(Value::as_str)
        .or_else(|| headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")))
        .context("forbidden")?;
    let claims = jwt_payload(token).context("forbidden")?;
    let data = claims.get("payload").filter(|v| v.is_object()).unwrap_or(&claims);
    let status = data.get("status").and_then(Value::as_i64).unwrap_or(0);
    let resource_key = format!("{}\0{}\0{}", owner, scope, path);
    let key = data.get("key").and_then(Value::as_str).unwrap_or("").to_owned();
    if status == 4 {
        end_session(config, owner, scope, &key);
        resource_limits::release_hold(config, resource_limits::OFFICE, &resource_key);
        return Ok(json!({"error":0}));
    }
    if status == 1 {
        let _ = resource_limits::renew_hold(config, resource_limits::OFFICE, &resource_key, office_ttl() + 300);
        return Ok(json!({"error":0}));
    }
    if !matches!(status, 2 | 6) {
        return Ok(json!({"error":0}));
    }
    let url = data.get("url").and_then(Value::as_str).context("invalid-office-callback")?;
    let user = load_user(config, owner)?;
    let root = auth::scope_root(config, &user, scope)?;
    mutations::require_scope_write(config, &user, scope)?;
    let edited = fetch_result(url).await?;
    let (owned, person, place, asked, session) =
        (config.clone(), user.clone(), scope.to_owned(), path.to_owned(), key.clone());
    let (written, copied) =
        tokio::task::spawn_blocking(move || save_edited(&owned, &person, &place, &root, &asked, &session, &edited))
            .await??;
    let action = if copied { "office.copy" } else { "office.save" };
    mutations::audit_event(config, &user.id, action, &written, json!(status))?;
    if status == 2 {
        end_session(config, owner, scope, &key);
        resource_limits::release_hold(config, resource_limits::OFFICE, &resource_key)
    } else {
        let _ = resource_limits::renew_hold(config, resource_limits::OFFICE, &resource_key, office_ttl() + 300);
    }
    Ok(json!({"error":0}))
}

fn source_root(config: &Config) -> Result<PathBuf> {
    let root = config.root.join(".office-ingress");
    match fs::DirBuilder::new().mode(0o700).create(&root) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let meta = fs::symlink_metadata(&root)?;
    // SAFETY: geteuid has no memory or ownership preconditions.
    if !meta.is_dir()
        || meta.file_type().is_symlink()
        || meta.mode() & 0o077 != 0
        || meta.uid() != unsafe { libc::geteuid() }
    {
        bail!("office-source-unavailable")
    }
    Ok(root)
}
fn source_sig(config: &Config, id: &str, expires: i64) -> String {
    let mac = hmac_hex(&config.secret, format!("shnas/office-source/v1\0{id}\0{expires}").as_bytes());
    mac[..40].to_owned()
}
fn publish_source_path(config: &Config, path: PathBuf, ext: &str) -> Result<(String, String)> {
    if !matches!(ext, "hwp" | "hwpx" | "pdf") {
        bail!("office-invalid-source-type")
    }
    let artifact = antivirus::scan_private_source(config, &path)?;
    if artifact.size == 0 {
        bail!("office-empty-source")
    }
    let label = format!("source.{ext}");
    let id = security::random_token(24);
    let expires = auth::now() + 600;
    let mut map = OFFICE_SOURCES.lock().unwrap();
    map.retain(|_, source| source.expires > auth::now());
    if map.len() >= 64 {
        bail!("office-source-capacity")
    }
    map.insert(id.clone(), OfficeSource { artifact, label, expires });
    let token = format!("{expires}.{id}.{}", source_sig(config, &id, expires));
    let base = if callback_base().is_empty() { "http://web:8080".to_owned() } else { callback_base() };
    Ok((id, format!("{base}/api/v2/files/office-source?token={}", urlencoding::encode(&token))))
}
fn publish_source(config: &Config, payload: &[u8], ext: &str) -> Result<(String, String)> {
    if payload.is_empty() {
        bail!("office-empty-source")
    }
    let root = source_root(config)?;
    let mut staging = tempfile::Builder::new().prefix("source-").suffix(&format!(".{ext}")).tempfile_in(&root)?;
    staging.write_all(payload)?;
    staging.as_file().sync_all()?;
    let path = staging.into_temp_path(); // closes the writable descriptor before scanning
    publish_source_path(config, path.to_path_buf(), ext)
}
pub fn office_source(config: &Config, token: &str) -> Result<(CleanArtifact, String)> {
    let p = token.split('.').collect::<Vec<_>>();
    if p.len() != 3 {
        bail!("office-source-expired")
    }
    let expires = p[0].parse::<i64>().map_err(|_| anyhow::anyhow!("office-source-expired"))?;
    let id = p[1];
    if expires <= auth::now()
        || expires > auth::now() + 600
        || !bool::from(source_sig(config, id, expires).as_bytes().ct_eq(p[2].as_bytes()))
    {
        bail!("office-source-expired")
    }
    let mut map = OFFICE_SOURCES.lock().unwrap();
    map.retain(|_, source| source.expires > auth::now());
    let source = map.get(id).filter(|source| source.expires == expires).context("office-source-expired")?;
    Ok((source.artifact.independent_reader()?, source.label.clone()))
}
fn remove_source(id: &str) {
    OFFICE_SOURCES.lock().unwrap().remove(id);
}

async fn fetch_result_file(url: &str, dir: &Path) -> Result<(PathBuf, u64)> {
    let parsed = result_address(url, &office_internal(), &office_public())?;
    let res = http_clients::office().get(parsed).timeout(std::time::Duration::from_secs(120)).send().await?;
    if !res.status().is_success() {
        bail!("office-unreachable")
    };
    let max = office_save_max() as u64;
    let path = dir.join(format!("office-result-{}", security::random_token(18)));
    let mut out = tokio::fs::OpenOptions::new().write(true).create_new(true).open(&path).await?;
    let mut stream = res.bytes_stream();
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        total = total.saturating_add(chunk.len() as u64);
        if total > max {
            let _ = tokio::fs::remove_file(&path).await;
            bail!("office-result-too-large")
        };
        out.write_all(&chunk).await?
    }
    out.flush().await?;
    out.sync_all().await?;
    drop(out);
    if total == 0 {
        let _ = tokio::fs::remove_file(&path).await;
        bail!("office-empty-result")
    };
    Ok((path, total))
}

pub async fn office_convert_file(
    config: &Config,
    source: PathBuf,
    source_type: &str,
    output_type: &str,
    title: &str,
    output_dir: &Path,
) -> Result<(PathBuf, u64)> {
    if !office_enabled() {
        bail!("office-disabled")
    };
    let src = source_type.trim_start_matches('.').to_ascii_lowercase();
    let out = output_type.trim_start_matches('.').to_ascii_lowercase();
    if !matches!(src.as_str(), "hwp" | "hwpx" | "pdf") || !office_save_types().contains(out.as_str()) {
        bail!("office-invalid-output-type")
    };
    let size = source.metadata()?.len();
    let _memory_lease = resource_limits::acquire(
        config,
        resource_limits::OFFICE,
        resource_limits::office_request_bytes(size, true),
        420,
    )
    .await
    .ok();
    let cfg = config.clone();
    let kind = src.clone();
    let source_path = source.clone();
    let (id, url) = tokio::task::spawn_blocking(move || publish_source_path(&cfg, source_path, &kind)).await??;
    let _source_lease = SourceLease(id.clone());
    let _ = tokio::fs::remove_file(source).await;
    let key = hex::encode(rand::random::<[u8; 16]>());
    let mut body = json!({"async":false,"filetype":src,"key":key,"outputtype":if out=="jpeg"{"jpg"}else{&out},"title":title.chars().take(255).collect::<String>(),"url":url});
    if office_image_types().contains(out.as_str()) {
        body["thumbnail"] = json!({"aspect":2,"first":true,"height":2400,"width":2400})
    }
    body["token"] = json!(jwt(&body)?);
    let endpoint = format!("{}/converter?shardkey={}", office_internal(), urlencoding::encode(&key));
    let result = async {
        let res = http_clients::office()
            .post(endpoint)
            .json(&body)
            .timeout(std::time::Duration::from_secs(
                std::env::var("NAS_OFFICE_CONVERSION_TIMEOUT").ok().and_then(|v| v.parse().ok()).unwrap_or(300),
            ))
            .send()
            .await?;
        if !res.status().is_success() {
            bail!("office-convert-failed")
        };
        let v: Value = res.json().await?;
        if v.get("error").and_then(Value::as_i64).unwrap_or(0) != 0 {
            bail!("office-convert-error")
        };
        if v.get("endConvert").and_then(Value::as_bool) != Some(true) {
            bail!("office-convert-timeout")
        };
        fetch_result_file(
            v.get("fileUrl").and_then(Value::as_str).context("office-convert-invalid-result")?,
            output_dir,
        )
        .await
    }
    .await;
    remove_source(&id);
    result
}

pub async fn office_convert_bytes(
    config: &Config,
    payload: &[u8],
    source_type: &str,
    output_type: &str,
    title: &str,
) -> Result<Vec<u8>> {
    if !office_enabled() {
        bail!("office-disabled")
    };
    let src = source_type.trim_start_matches('.').to_ascii_lowercase();
    let out = output_type.trim_start_matches('.').to_ascii_lowercase();
    if !matches!(src.as_str(), "hwp" | "hwpx" | "pdf") || !office_save_types().contains(out.as_str()) {
        bail!("office-invalid-output-type")
    };
    let _memory_lease = resource_limits::acquire(
        config,
        resource_limits::OFFICE,
        resource_limits::office_request_bytes(payload.len() as u64, true),
        420,
    )
    .await
    .ok();
    let cfg = config.clone();
    let owned = payload.to_vec();
    let kind = src.clone();
    let (id, url) = tokio::task::spawn_blocking(move || publish_source(&cfg, &owned, &kind)).await??;
    let _source_lease = SourceLease(id.clone());
    let key = hex::encode(rand::random::<[u8; 16]>());
    let mut body = json!({"async":false,"filetype":src,"key":key,"outputtype":if out=="jpeg"{"jpg"}else{&out},"title":title.chars().take(255).collect::<String>(),"url":url});
    if office_image_types().contains(out.as_str()) {
        body["thumbnail"] = json!({"aspect":2,"first":true,"height":2400,"width":2400})
    }
    body["token"] = json!(jwt(&body)?);
    let endpoint = format!("{}/converter?shardkey={}", office_internal(), urlencoding::encode(&key));
    let result = async {
        let res = http_clients::office()
            .post(endpoint)
            .json(&body)
            .timeout(std::time::Duration::from_secs(
                std::env::var("NAS_OFFICE_CONVERSION_TIMEOUT").ok().and_then(|v| v.parse().ok()).unwrap_or(300),
            ))
            .send()
            .await?;
        if !res.status().is_success() {
            bail!("office-convert-failed")
        };
        let v: Value = res.json().await?;
        if v.get("error").and_then(Value::as_i64).unwrap_or(0) != 0 {
            bail!("office-convert-error")
        };
        if v.get("endConvert").and_then(Value::as_bool) != Some(true) {
            bail!("office-convert-timeout")
        };
        fetch_result(v.get("fileUrl").and_then(Value::as_str).context("office-convert-invalid-result")?).await
    }
    .await;
    remove_source(&id);
    result
}

pub async fn office_save_as(
    config: &Config,
    user: &SessionUser,
    q: &HashMap<String, String>,
    body: &Value,
) -> Result<Value> {
    let owner = q.get("owner").map(String::as_str).unwrap_or("");
    let scope = q.get("scope").map(String::as_str).unwrap_or("home");
    let src = q.get("path").map(String::as_str).unwrap_or("");
    if owner != user.id
        || office_grant_valid(config, owner, scope, src, q.get("grant").map(String::as_str).unwrap_or("")).as_deref()
            != Some("edit")
    {
        bail!("forbidden")
    };
    let root = auth::scope_root(config, user, scope)?;
    mutations::require_scope_write(config, user, scope)?;
    mutations::require_shared_owner(config, user, scope, src, false)?;
    let original = paths::user_path(&root, src)?;
    if !original.is_file() || !office_editable().contains(suffix(&original).as_str()) {
        bail!("unsupported-media")
    };
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .context("invalid-office-save-as")?;
    paths::valid_name(name)?;
    let typ = body.get("file_type").and_then(Value::as_str).unwrap_or("").trim_start_matches('.').to_ascii_lowercase();
    if suffix(Path::new(name)) != typ || !office_save_types().contains(typ.as_str()) {
        bail!("invalid-save-as-name")
    };
    let url = body.get("source_url").and_then(Value::as_str).context("invalid-office-save-as")?;
    let payload = fetch_result(url).await?;
    let dir = paths::user_path(&root, body.get("directory").and_then(Value::as_str).unwrap_or(""))?;
    if !dir.is_dir() || dir.symlink_metadata()?.file_type().is_symlink() {
        bail!("invalid-save-as-path")
    };
    let dst = dir.join(name);
    let written = stage_bytes_async(config, user, scope, &root, &dst, payload, false, "office-copy").await?;
    let relative = files::rel(&dst, &root)?;
    if scope == "shared" {
        if user.guest {
            inherit_guest(config, user, scope, src, &relative)?
        } else {
            mutations::register_shared_owner(config, &user.id, &relative)?
        }
    }
    Ok(json!({"saved":true,"size":written.len(),"path":relative}))
}
pub async fn office_convert_save(
    config: &Config,
    user: &SessionUser,
    q: &HashMap<String, String>,
    body: &Value,
) -> Result<Value> {
    let owner = q.get("owner").map(String::as_str).unwrap_or("");
    let scope = q.get("scope").map(String::as_str).unwrap_or("home");
    let src = q.get("path").map(String::as_str).unwrap_or("");
    if owner != user.id
        || office_grant_valid(config, owner, scope, src, q.get("grant").map(String::as_str).unwrap_or("")).as_deref()
            != Some("edit")
    {
        bail!("forbidden")
    };
    let root = auth::scope_root(config, user, scope)?;
    mutations::require_scope_write(config, user, scope)?;
    mutations::require_shared_owner(config, user, scope, src, false)?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .context("invalid-office-convert")?;
    paths::valid_name(name)?;
    let out = body.get("file_type").and_then(Value::as_str).unwrap_or("").trim_start_matches('.').to_ascii_lowercase();
    let source_type =
        body.get("source_type").and_then(Value::as_str).unwrap_or("pdf").trim_start_matches('.').to_ascii_lowercase();
    if source_type != "pdf" || suffix(Path::new(name)) != out || !office_image_types().contains(out.as_str()) {
        bail!("invalid-save-as-name")
    };
    let source =
        fetch_result(body.get("source_url").and_then(Value::as_str).context("invalid-office-convert")?).await?;
    let payload = office_convert_bytes(config, &source, &source_type, &out, name).await?;
    let dir = paths::user_path(&root, body.get("directory").and_then(Value::as_str).unwrap_or(""))?;
    if !dir.is_dir() {
        bail!("invalid-save-as-path")
    };
    let dst = dir.join(name);
    let written = stage_bytes_async(config, user, scope, &root, &dst, payload, false, "office-image-copy").await?;
    let relative = files::rel(&dst, &root)?;
    if scope == "shared" {
        if user.guest {
            inherit_guest(config, user, scope, src, &relative)?
        } else {
            mutations::register_shared_owner(config, &user.id, &relative)?
        }
    }
    Ok(json!({"saved":true,"size":written.len(),"path":relative}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::IpAddr, sync::Arc};

    #[test]
    fn what_the_editor_made_is_fetched_from_the_editor_itself() {
        let at = |raw: &str, public: &str| result_address(raw, "http://office", public).map(|url| url.to_string());
        let file = "cache/files/k1/output.docx?md5=a%2Bb&expires=9";
        let direct = format!("http://office/{file}");
        for (host, public) in [
            ("https://nas.home.arpa/office-server", "https://nas.home.arpa/office-server"),
            ("https://nas.example.com", "https://nas.example.com/office-server"), // a proxy that hides the folder
            ("https://office.example.com", "https://office.example.com"),
            ("https://192.168.0.10/office-server", "/office-server"),
            ("https://nas.local/office-server", "/office-server"),
            ("http://office", "/office-server"),
        ] {
            let raw = format!("{host}/{file}");
            assert_eq!(at(&raw, public).unwrap(), direct, "{raw} {public}");
        }
        for (raw, public) in [
            ("https://evil.example/cache/x", "https://nas.example.com/office-server"),
            ("https://nas.example.com:8443/cache/x", "https://nas.example.com/office-server"),
            ("https://192.168.0.1/admin", "/office-server"),
            ("https://192.168.0.1/office-server-x/a", "/office-server"),
            ("https://192.168.0.1/office-server/../admin", "/office-server"),
            ("file:///office-server/etc/passwd", "/office-server"),
            ("https://nas.example.com/cache/x", ""),
        ] {
            assert!(at(raw, public).is_err(), "{raw} {public}");
        }
        let inside =
            result_address("https://a.example/f?q=1", "http://office:8000/base/", "https://a.example").unwrap();
        assert_eq!(inside.as_str(), "http://office:8000/base/f?q=1");
    }

    fn test_config(root: &Path) -> Config {
        Config {
            root: root.to_path_buf(),
            db: root.join(".shnas.db"),
            static_root: root.join("web"),
            host: "127.0.0.1".parse::<IpAddr>().unwrap(),
            port: 0,
            secret: Arc::new(b"guest-password-test-secret".to_vec()),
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

    fn guest(id: &str) -> SessionUser {
        SessionUser {
            id: id.into(),
            username: id.into(),
            role: "user".into(),
            state: "active".into(),
            quota_bytes: 0,
            must_change_password: false,
            session_epoch: 0,
            guest: true,
            created: 1,
            password_changed: 1,
            privacy_mode: false,
            csrf: String::new(),
            sid: "guest-session".into(),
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
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = test_config(&root);
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO settings(name,value) VALUES('guest_access','1') ON CONFLICT(name) DO UPDATE SET value=excluded.value",[]).unwrap();
        for (id, name) in [("guest-1", "guest_one"), ("guest-2", "guest_two")] {
            conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created,password_changed,guest) VALUES(?,?,'user','x',0,'active',0,0,1,1,1)",params![id,name]).unwrap();
        }
        drop(conn);
        let shared = root.join("shared");
        fs::create_dir_all(&shared).unwrap();
        (temporary, config, guest("guest-1"), guest("guest-2"))
    }

    fn add_credential(config: &Config, owner: &str, path: &str, password: &str) {
        let verifier = security::guest_file_password_verifier(&config.secret, password).unwrap();
        db::open(&config.db)
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO guest_file_credentials(path,owner_id,verifier,created) VALUES(?,?,?,1)",
                params![path, owner, verifier],
            )
            .unwrap();
    }

    /// The query of the address that a page got for one of its actions.
    fn query(links: &Value, action: &str) -> HashMap<String, String> {
        let link = url::Url::parse("http://nas").unwrap().join(links[action].as_str().unwrap()).unwrap();
        link.query_pairs().into_owned().collect()
    }

    #[tokio::test]
    async fn text_is_saved_again_and_again_and_never_over_somebody_elses_words() {
        let (_temporary, config, _, _) = setup();
        db::open(&config.db)
            .unwrap()
            .execute("UPDATE users SET guest=0,quota_bytes=1000000 WHERE id='guest-1'", [])
            .unwrap();
        let user = crate::public_files::principal(&config, "guest-1", Some(0)).unwrap();
        let root = auth::scope_root(&config, &user, "home").unwrap();
        fs::create_dir_all(root.join("notes")).unwrap();
        let file = root.join("notes/a.txt");
        fs::write(&file, "one").unwrap();
        let ask = json!({"v": 1, "scope": "home", "path": "notes/a.txt"});
        let mut links = editor_session(&config, &user, "text", &ask).unwrap();
        let ends = links["expires"].clone();
        for text in ["two", "three"] {
            links = editor_save(&config, &user, "text", &query(&links, "save_url"), text.as_bytes()).unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
            assert_eq!(links["expires"], ends, "saving does not lengthen the right to save");
        }
        fs::write(&file, "from elsewhere").unwrap();
        let error = editor_save(&config, &user, "text", &query(&links, "save_url"), b"four").unwrap_err();
        assert_eq!(error.to_string(), "editor-conflict");
        // The words can still be saved when the file and its folder are gone.
        fs::remove_dir_all(root.join("notes")).unwrap();
        let error = editor_save(&config, &user, "text", &query(&links, "save_url"), b"four").unwrap_err();
        assert_eq!(error.to_string(), "not-found");
        let mut copy = query(&links, "save_as_url");
        copy.insert("name".into(), "b.txt".into());
        let saved = editor_save_as(&config, &user, "text", &copy, b"four".to_vec()).await.unwrap();
        assert_eq!(saved["path"], "b.txt");
        assert_eq!(fs::read_to_string(root.join("b.txt")).unwrap(), "four");
        editor_save(&config, &user, "text", &query(&saved, "save_url"), b"five").unwrap();
        assert_eq!(fs::read_to_string(root.join("b.txt")).unwrap(), "five");
        let taken = editor_save_as(&config, &user, "text", &copy, b"six".to_vec()).await.unwrap_err();
        assert!(mutations::is_exists_error(&taken), "{taken:#}");
        assert_eq!(fs::read_dir(root.join(".uploads")).unwrap().count(), 0, "nothing is left behind");
    }

    #[test]
    fn reserved_editor_inputs_reject_even_previously_signed_grants() {
        let (_temporary, config, _, _) = setup();
        db::open(&config.db).unwrap().execute("UPDATE users SET guest=0 WHERE id='guest-1'", []).unwrap();
        let user = crate::public_files::principal(&config, "guest-1", Some(0)).unwrap();
        let root = auth::scope_root(&config, &user, "home").unwrap();
        fs::create_dir_all(&root).unwrap();
        for name in paths::RESERVED_SCOPE_COMPONENTS {
            fs::create_dir_all(root.join(name)).unwrap();
            let path = format!("{name}/private.txt");
            fs::write(root.join(&path), b"internal editor sentinel").unwrap();
            let meta = fs::metadata(root.join(&path)).unwrap();
            let grant = editor_grant(
                &config,
                "text",
                &user,
                "home",
                &path,
                auth::now() + 300,
                meta_mtime_ns(&meta),
                meta.len(),
            );
            let mut query = HashMap::from([
                ("owner".into(), user.id.clone()),
                ("scope".into(), "home".into()),
                ("path".into(), path.clone()),
                ("grant".into(), grant),
            ]);
            assert_eq!(
                editor_session(&config, &user, "text", &json!({"v":1,"scope":"home","path":path}))
                    .unwrap_err()
                    .to_string(),
                "reserved-path"
            );
            assert_eq!(editor_content(&config, &user, "text", &query).unwrap_err().to_string(), "reserved-path");
            assert_eq!(
                editor_save(&config, &user, "text", &query, b"attempted write").unwrap_err().to_string(),
                "reserved-path"
            );
            let token = office_read_grant(
                &config,
                &user.id,
                "home",
                &path,
                auth::now() + 300,
                user.session_epoch,
                &"a".repeat(64),
            );
            query.insert("grant".into(), token);
            assert_eq!(office_content_inner(&config, &query).unwrap_err().to_string(), "reserved-path");
            assert_eq!(fs::read(root.join(&path)).unwrap(), b"internal editor sentinel");
        }
        fs::create_dir_all(root.join("project/.uploads")).unwrap();
        for path in [".notes.txt", "project/.uploads/note.txt"] {
            fs::write(root.join(path), b"normal user file").unwrap();
            assert!(editor_session(&config, &user, "text", &json!({"v":1,"scope":"home","path":path})).is_ok());
        }
    }

    #[test]
    fn guest_file_password_distinguishes_missing_invalid_and_owner() {
        let (_temporary, config, user, other) = setup();
        let root = config.root.join("shared");
        let target = root.join("single.txt");
        fs::write(&target, b"guest file").unwrap();
        add_credential(&config, &user.id, "single.txt", "3141");

        assert_eq!(
            require_guest_file_password(&config, &user, "shared", &root, &target, None, false).unwrap_err().to_string(),
            "guest-file-password-required"
        );
        assert_eq!(
            require_guest_file_password(&config, &user, "shared", &root, &target, Some("31ab"), false)
                .unwrap_err()
                .to_string(),
            "guest-file-password-invalid"
        );
        assert_eq!(
            require_guest_file_password(&config, &user, "shared", &root, &target, Some("2718"), false)
                .unwrap_err()
                .to_string(),
            "guest-file-password-invalid"
        );
        require_guest_file_password(&config, &user, "shared", &root, &target, Some("3141"), false).unwrap();

        add_credential(&config, &other.id, "single.txt", "3141");
        assert_eq!(
            require_guest_file_password(&config, &user, "shared", &root, &target, Some("3141"), false)
                .unwrap_err()
                .to_string(),
            "guest-file-password-invalid"
        );
    }

    #[test]
    fn guest_folder_password_requires_every_descendant_before_delete() {
        let (_temporary, config, user, other) = setup();
        let root = config.root.join("shared");
        let folder = root.join("folder");
        fs::create_dir_all(folder.join("nested")).unwrap();
        fs::write(folder.join("first.txt"), b"first").unwrap();
        fs::write(folder.join("nested/second.txt"), b"second").unwrap();
        add_credential(&config, &user.id, "folder/first.txt", "3141");
        add_credential(&config, &user.id, "folder/nested/second.txt", "3141");
        require_guest_file_password(&config, &user, "shared", &root, &folder, Some("3141"), true).unwrap();

        add_credential(&config, &other.id, "folder/nested/second.txt", "3141");
        assert_eq!(
            require_guest_file_password(&config, &user, "shared", &root, &folder, Some("3141"), true)
                .unwrap_err()
                .to_string(),
            "guest-file-password-invalid"
        );
        assert!(folder.join("first.txt").is_file());
        assert!(folder.join("nested/second.txt").is_file());

        add_credential(&config, &user.id, "folder/nested/second.txt", "2718");
        assert_eq!(
            require_guest_file_password(&config, &user, "shared", &root, &folder, Some("3141"), true)
                .unwrap_err()
                .to_string(),
            "guest-file-password-invalid"
        );
        assert!(folder.join("first.txt").is_file());
        assert!(folder.join("nested/second.txt").is_file());

        let empty = root.join("empty");
        fs::create_dir(&empty).unwrap();
        assert_eq!(
            require_guest_file_password(&config, &user, "shared", &root, &empty, Some("3141"), true)
                .unwrap_err()
                .to_string(),
            "guest-file-password-invalid"
        );
    }
    fn read_query(config: &Config, user: &SessionUser, path: &str, digest: &str) -> HashMap<String, String> {
        let grant = office_read_grant(config, &user.id, "shared", path, auth::now() + 600, user.session_epoch, digest);
        [
            ("owner".into(), user.id.clone()),
            ("scope".into(), "shared".into()),
            ("path".into(), path.into()),
            ("grant".into(), grant),
        ]
        .into_iter()
        .collect()
    }
    async fn clean_office(config: &Config, path: &str) {
        db::open(&config.db).unwrap().execute("DELETE FROM app_installs WHERE app_id='clamav'", []).unwrap();
        crate::apps::install_for_test(config, "clamav", &antivirus::fake_clamd("stream: OK\0")).unwrap();
        assert_eq!(antivirus::scan_one(config, "shared", path).await.unwrap(), antivirus::Verdict::Clean);
    }
    #[tokio::test]
    async fn office_bearer_read_is_bound_to_clean_digest_and_current_session_epoch() {
        use std::io::Read;
        let (_temporary, config, user, _other) = setup();
        let source = config.root.join("shared/file.docx");
        fs::write(&source, b"old clean bytes").unwrap();
        clean_office(&config, "file.docx").await;
        let digest = hex::encode(security::sha256(b"old clean bytes"));
        let query = read_query(&config, &user, "file.docx", &digest);
        let (mut artifact, label) = office_content_inner(&config, &query).unwrap();
        assert_eq!(label, "file.docx");
        fs::write(&source, b"new clean bytes").unwrap();
        let mut bytes = Vec::new();
        artifact.file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"old clean bytes");
        assert_eq!(office_content_inner(&config, &query).unwrap_err().to_string(), "antivirus-source-changed");
        clean_office(&config, "file.docx").await;
        assert_eq!(office_content_inner(&config, &query).unwrap_err().to_string(), "office-source-version-changed");
        let next = read_query(&config, &user, "file.docx", &hex::encode(security::sha256(b"new clean bytes")));
        assert!(office_content_inner(&config, &next).is_ok());
        let write_grant = office_grant(&config, &user.id, "shared", "file.docx", auth::now() + 600, "edit", 0);
        assert_eq!(office_grant_valid(&config, &user.id, "shared", "file.docx", &write_grant).as_deref(), Some("edit"));
        db::open(&config.db).unwrap().execute("UPDATE users SET session_epoch=1 WHERE id=?", params![user.id]).unwrap();
        assert_eq!(office_content_inner(&config, &next).unwrap_err().to_string(), "forbidden");
        assert!(office_grant_valid(&config, &user.id, "shared", "file.docx", &write_grant).is_none());
    }
    #[test]
    fn a_document_never_replaces_what_somebody_else_saved_meanwhile() {
        let (_temporary, config, _, _) = setup();
        db::open(&config.db)
            .unwrap()
            .execute("UPDATE users SET guest=0,quota_bytes=1000000 WHERE id='guest-1'", [])
            .unwrap();
        let user = crate::public_files::principal(&config, "guest-1", Some(0)).unwrap();
        let home = auth::scope_root(&config, &user, "home").unwrap();
        fs::create_dir_all(home.join("일")).unwrap();
        let file = home.join("일/100%.docx");
        let read = |name: &str| fs::read_to_string(home.join(name)).unwrap();
        let open = |name: &str| {
            let digest = mutations::sha256_file(&home.join(name)).unwrap();
            office_sessions::open(&config.db, "home:guest-1", name, &digest, true, 3600).unwrap()
        };
        let save = |key: &str, text: &str| {
            save_edited(&config, &user, "home", &home, "일/100%25.docx", key, text.as_bytes()).unwrap()
        };
        let versions = || -> i64 {
            let conn = db::open_readonly(&config.db).unwrap();
            conn.query_row("SELECT count(*) FROM versions", [], |r| r.get(0)).unwrap()
        };
        fs::write(&file, "one").unwrap();
        let key = open("일/100%.docx");
        assert_eq!(save(&key, "two"), ("일/100%.docx".into(), false));
        assert_eq!((read("일/100%.docx"), versions()), ("two".into(), 1));
        assert_eq!(open("일/100%.docx"), key, "the next person edits together with this one");
        assert_eq!(save(&key, "two"), ("일/100%.docx".into(), false));
        assert_eq!(versions(), 1, "nothing new, no new version");

        fs::write(&file, "from the computer").unwrap();
        let copy = "일/100% (편집본).docx";
        assert_eq!(save(&key, "three"), (copy.into(), true));
        assert_eq!((read("일/100%.docx"), read(copy)), ("from the computer".into(), "three".into()));
        assert_eq!(save(&key, "four"), (copy.into(), false), "one copy, however often it is saved");
        assert_eq!((read("일/100%.docx"), read(copy)), ("from the computer".into(), "four".into()));
        assert_ne!(open("일/100%.docx"), key);

        let key = open("일/100%.docx");
        fs::rename(&file, home.join("moved.docx")).unwrap();
        assert_eq!(save(&key, "five"), ("일/100%.docx".into(), true), "the name is free again");
        assert_eq!((read("moved.docx"), read("일/100%.docx")), ("from the computer".into(), "five".into()));
        fs::remove_dir_all(home.join("일")).unwrap();
        assert_eq!(save(&key, "six"), ("100%.docx".into(), true), "its folder is gone");
        // A session of the version before this one.
        assert_eq!(
            save_edited(&config, &user, "home", &home, "moved.docx", "unknown", b"seven").unwrap(),
            ("moved.docx".into(), false)
        );
    }
    #[test]
    fn a_document_can_be_saved_after_a_day_of_editing() {
        let (_temporary, config, user, _other) = setup();
        let opened = auth::now() - 86400;
        let grant = office_grant(&config, &user.id, "shared", "a.docx", opened + office_editing(), "edit", 0);
        assert!(office_grant_valid(&config, &user.id, "shared", "a.docx", &grant).is_some());
    }
    #[test]
    fn office_read_capability_cannot_be_reused_as_a_write_or_for_another_path() {
        let (_temporary, config, user, other) = setup();
        let digest = "a".repeat(64);
        let read = office_read_grant(&config, &user.id, "shared", "one.docx", auth::now() + 600, 0, &digest);
        assert!(parse_office_read_grant(&config, &user.id, "shared", "one.docx", &read).is_some());
        assert!(parse_office_read_grant(&config, &user.id, "shared", "two.docx", &read).is_none());
        assert!(parse_office_read_grant(&config, &other.id, "shared", "one.docx", &read).is_none());
        assert!(office_grant_valid(&config, &user.id, "shared", "one.docx", &read).is_none());
        let write = office_grant(&config, &user.id, "shared", "one.docx", auth::now() + 600, "view", 0);
        assert!(parse_office_read_grant(&config, &user.id, "shared", "one.docx", &write).is_none());
        let expired = office_read_grant(&config, &user.id, "shared", "one.docx", auth::now() - 1, 0, &digest);
        assert!(parse_office_read_grant(&config, &user.id, "shared", "one.docx", &expired).is_none());
    }
    #[test]
    fn office_converter_source_keeps_scanned_bytes_without_reopening_the_input() {
        use std::io::{Read, Seek, SeekFrom};
        let (_temporary, config, _user, _other) = setup();
        let source = config.root.join("staged.hwpx");
        fs::write(&source, b"scanned source").unwrap();
        crate::apps::install_for_test(&config, "clamav", &antivirus::fake_clamd("stream: OK\0")).unwrap();
        let (id, url) = publish_source_path(&config, source.clone(), "hwpx").unwrap();
        let url = url::Url::parse(&url).unwrap();
        let token = url.query_pairs().find(|(key, _)| key == "token").unwrap().1.into_owned();
        fs::write(&source, b"changed source").unwrap();
        let (mut first, label) = office_source(&config, &token).unwrap();
        assert_eq!(label, "source.hwpx");
        let (mut second, _) = office_source(&config, &token).unwrap();
        first.file.seek(SeekFrom::Start(4)).unwrap();
        let mut bytes = Vec::new();
        second.file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"scanned source");
        assert_eq!(first.file.stream_position().unwrap(), 4);
        remove_source(&id);
        assert_eq!(office_source(&config, &token).unwrap_err().to_string(), "office-source-expired");
        drop(first);
        drop(second);
        assert_eq!(antivirus::cleanup_artifacts(&config).unwrap(), 1);
    }
    #[test]
    fn office_converter_rejects_infected_input_without_publishing_a_source() {
        let (_temporary, config, _user, _other) = setup();
        let source = config.root.join("staged.hwpx");
        fs::write(&source, b"infected sample").unwrap();
        crate::apps::install_for_test(&config, "clamav", &antivirus::fake_clamd("stream: Sample FOUND\0")).unwrap();
        assert_eq!(publish_source_path(&config, source.clone(), "hwpx").unwrap_err().to_string(), "antivirus-infected");
        assert_eq!(fs::read(source).unwrap(), b"infected sample");
        let count: i64 = db::open_readonly(&config.db)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM antivirus_blobs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
    #[test]
    fn guest_editor_failure_preserves_the_original_and_cleans_staging() {
        let (_temporary, config, user, _other) = setup();
        let root = config.root.join("shared");
        let target = root.join("file.txt");
        fs::write(&target, b"original").unwrap();
        crate::apps::install_for_test(&config, "clamav", &antivirus::fake_clamd("stream: Test FOUND\0")).unwrap();
        assert_eq!(
            stage_bytes(&config, &user, "shared", &root, &target, b"untrusted", true, "text").unwrap_err().to_string(),
            "antivirus-infected"
        );
        assert_eq!(fs::read(&target).unwrap(), b"original");
        assert_eq!(fs::read_dir(source_root(&config).unwrap()).unwrap().count(), 0);
    }
    #[test]
    fn guest_editor_publishes_the_scanned_copy_and_detects_a_target_conflict() {
        let (_temporary, config, user, _other) = setup();
        let root = config.root.join("shared");
        let target = root.join("file.txt");
        fs::write(&target, b"original").unwrap();
        crate::apps::install_for_test(&config, "clamav", &antivirus::fake_clamd("stream: OK\0")).unwrap();
        stage_bytes(&config, &user, "shared", &root, &target, b"clean edit", true, "text").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"clean edit");
        db::open(&config.db).unwrap().execute("DELETE FROM app_installs WHERE app_id='clamav'", []).unwrap();
        let competing = target.clone();
        crate::apps::install_for_test(
            &config,
            "clamav",
            &antivirus::fake_clamd_action("stream: OK\0", move |_| {
                fs::write(competing, b"other writer").unwrap();
            }),
        )
        .unwrap();
        assert!(stage_bytes(&config, &user, "shared", &root, &target, b"later edit", true, "text").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"other writer");
    }
}
