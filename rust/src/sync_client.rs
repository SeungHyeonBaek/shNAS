use anyhow::{Context, Result, anyhow, bail};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL},
};
use chrono::Local;
use futures_util::StreamExt;
use reqwest::{
    Client, Method, Response,
    header::{
        ACCEPT, AUTHORIZATION, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, IF_MATCH,
        IF_NONE_MATCH, SET_COOKIE,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    env,
    fs::{self, File, FileTimes},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;
use url::Url;
use uuid::Uuid;
use walkdir::WalkDir;

const STATE_DIR_NAME: &str = ".shnas-sync-state";
const IDENTITY_NAME: &str = "identity.json";
const IDENTITY_KIND: &str = "shnas-sync-pair";
const IDENTITY_VERSION: i64 = 1;
const MAX_IDENTITY_BYTES: u64 = 4096;
const MANIFEST_NAME: &str = "manifest.json";
const MANIFEST_VERSION: i64 = 1;
const CURSOR_NAME: &str = "cursor.json";
const QUEUE_NAME: &str = "queue.json";
const PAUSE_NAME: &str = "pause.json";
const UPLOAD_STATE_NAME: &str = "upload.json";
const CURSOR_VERSION: i64 = 1;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CURSOR_BYTES: u64 = 64 * 1024;
const MAX_QUEUE_BYTES: u64 = 16 * 1024;
const MAX_PAUSE_BYTES: u64 = 4096;
const MAX_UPLOAD_STATE_BYTES: u64 = 16 * 1024;
const RESUMABLE_CHUNK_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
#[error("HTTP {status}: {message}")]
struct ApiError {
    status: u16,
    #[allow(dead_code)]
    code: String,
    message: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct FileRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_size: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_mtime_ns: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote_size: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote_modified: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote_file_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote_revision: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote_etag: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct SyncChange {
    seq: i64,
    file_id: String,
    kind: String,
    path: String,
    old_path: Option<String>,
    revision: i64,
    size: i64,
    mtime_ns: i64,
    etag: String,
}

impl FileRecord {
    fn truthy(&self) -> bool {
        self.local_size.is_some()
            || self.local_mtime_ns.is_some()
            || self.remote_size.is_some()
            || self.remote_modified.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LocalInfo {
    size: i64,
    mtime_ns: i64,
}

#[derive(Clone, Debug)]
struct RemoteInfo {
    size: i64,
    modified: i64,
    file_id: Option<String>,
    revision: Option<i64>,
    etag: Option<String>,
}

#[derive(Debug)]
struct SyncArgs {
    server: String,
    username: String,
    password_env: Option<String>,
    totp_env: Option<String>,
    token_env: Option<String>,
    scope: String,
    remote_path: String,
    local: PathBuf,
    direction: String,
    delete: bool,
    dry_run: bool,
    insecure: bool,
    once: bool,
    interval: u64,
    bandwidth_kbps: u64,
    pause: bool,
    resume: bool,
    status: bool,
    includes: Vec<String>,
    ignores: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct RetryState {
    version: i64,
    server: String,
    scope: String,
    remote_root: String,
    attempts: u32,
    next_retry: i64,
    retryable: bool,
    last_error: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct UploadResumeState {
    version: i64,
    server: String,
    scope: String,
    remote_name: String,
    local_size: i64,
    local_mtime_ns: i64,
    idempotency_key: String,
    upload_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct PairIdentity {
    kind: String,
    version: i64,
    pair_id: String,
    server: String,
    scope: String,
    remote_root: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device_id: Option<String>,
}

#[derive(Clone,Debug)]
pub struct CredentialTarget{pub account:String,pub server:String,pub local_root:PathBuf}

fn normalize_remote_path(value: &str) -> Result<String> {
    let normalized = value.replace('\\', "/");
    let text = normalized.trim_matches('/');
    if text.is_empty() {
        return Ok(String::new());
    }
    let mut parts = Vec::new();
    for part in text.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            bail!("remote path escapes its scope");
        }
        if part.contains('\0') {
            bail!("remote path contains NUL");
        }
        parts.push(part);
    }
    Ok(parts.join("/"))
}

fn normalize_rule(value: &str) -> Result<String> {
    let v = value.replace('\\', "/").trim().trim_matches('/').to_owned();
    if v.is_empty() || v.len() > 512 || v.contains('\0') {
        bail!("invalid sync rule")
    }
    Ok(v)
}
fn valid_env_name(value: &str) -> bool {
    let b = value.as_bytes();
    if b.is_empty() || b.len() > 128 || !(b[0].is_ascii_alphabetic() || b[0] == b'_') {
        return false;
    }
    b[1..]
        .iter()
        .all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}
fn required_secret_env(name: &str, label: &str) -> Result<String> {
    match env::var(name) {
        Ok(v) if !v.is_empty() => Ok(v),
        Ok(_) => bail!("{label} environment variable is empty"),
        Err(env::VarError::NotPresent) => bail!("{label} environment variable is not set"),
        Err(env::VarError::NotUnicode(_)) => {
            bail!("{label} environment variable is not valid Unicode")
        }
    }
}
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let mut prev = vec![false; t.len() + 1];
    prev[0] = true;
    for &pc in p {
        let mut next = vec![false; t.len() + 1];
        if pc == b'*' {
            next[0] = prev[0];
            for j in 1..=t.len() {
                next[j] = prev[j] || next[j - 1]
            }
        } else {
            for j in 1..=t.len() {
                next[j] = prev[j - 1] && (pc == b'?' || pc == t[j - 1])
            }
        }
        prev = next
    }
    prev[t.len()]
}
fn rule_matches(rule: &str, path: &str) -> bool {
    if rule.contains('*') || rule.contains('?') {
        return wildcard_match(rule, path);
    }
    if !rule.contains('/') {
        return path.split('/').any(|part| part == rule);
    }
    path == rule || path.starts_with(&(rule.to_owned() + "/"))
}
fn selected_path(path: &str, includes: &[String], ignores: &[String]) -> bool {
    let included = includes.is_empty() || includes.iter().any(|r| rule_matches(r, path));
    included && !ignores.iter().any(|r| rule_matches(r, path))
}
fn client_state_path_collision(path: &str) -> bool {
    path.split('/').next().is_some_and(|v| v == STATE_DIR_NAME)
}
fn windows_component_compatible(component: &str) -> bool {
    if component.is_empty()
        || component.ends_with(' ')
        || component.ends_with('.')
        || component.encode_utf16().count() > 255
    {
        return false;
    }
    if component.chars().any(|c| {
        (c as u32) < 32 || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
    }) {
        return false;
    }
    let base = component
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(|c| c == ' ' || c == '.')
        .to_ascii_uppercase();
    if matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return false;
    }
    if base.len() == 4
        && (base.starts_with("COM") || base.starts_with("LPT"))
        && base.as_bytes()[3].is_ascii_digit()
        && base.as_bytes()[3] != b'0'
    {
        return false;
    }
    true
}
fn validate_windows_path_set<'a, I>(paths: I) -> Result<()>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut seen = BTreeMap::<String, String>::new();
    for path in paths {
        if path.encode_utf16().count() > 32767 {
            bail!("sync-windows-path-incompatible")
        }
        for component in path.split('/') {
            if !windows_component_compatible(component) {
                bail!("sync-windows-path-incompatible")
            }
        }
        let key = path.to_lowercase();
        if let Some(previous) = seen.insert(key, path.to_owned()) {
            if previous != path {
                bail!("sync-windows-case-collision")
            }
        }
    }
    Ok(())
}
fn validate_remote_paths_for_client(remote: &BTreeMap<String, RemoteInfo>) -> Result<()> {
    if remote.keys().any(|path| client_state_path_collision(path)) {
        bail!("sync-client-state-path-collision")
    }
    #[cfg(windows)]
    validate_windows_path_set(remote.keys().map(String::as_str))?;
    Ok(())
}
fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn clean_error(error: &anyhow::Error) -> String {
    let mut s = error.to_string();
    s.retain(|c| !c.is_control());
    s.truncate(256);
    if s.is_empty() {
        s = "sync-error".into()
    }
    s
}
fn retryable_error(error: &anyhow::Error) -> bool {
    if let Some(api) = error.downcast_ref::<ApiError>() {
        return matches!(
            api.status,
            408 | 425 | 429 | 499 | 500 | 502 | 503 | 504 | 520..=524
        );
    }
    let s = error.to_string().to_ascii_lowercase();
    s.contains("network error")
        || s.contains("timed out")
        || s.contains("connection")
        || s.contains("temporarily unavailable")
        || s.contains("sync-download-incomplete")
}
fn bandwidth_bytes_per_second(kbps: u64) -> u64 {
    if kbps == 0 {
        0
    } else {
        kbps.saturating_mul(1000).saturating_div(8).max(1)
    }
}
async fn throttle_transfer(limit: u64, start: Instant, bytes: u64) {
    if limit == 0 {
        return;
    }
    let target = Duration::from_secs_f64(bytes as f64 / limit as f64);
    if let Some(delay) = target.checked_sub(start.elapsed()) {
        tokio::time::sleep(delay).await
    }
}
fn sync_state_dir(root: &Path) -> PathBuf {
    root.join(STATE_DIR_NAME)
}
fn validate_state_dir(dir: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(dir).context("invalid sync state directory")?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        bail!("invalid sync state directory")
    }
    #[cfg(unix)]
    {
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o777 != 0o700 {
            bail!("invalid sync state directory")
        }
    }
    Ok(())
}
fn ensure_state_dir(root: &Path) -> Result<PathBuf> {
    let dir = sync_state_dir(root);
    match fs::symlink_metadata(&dir) {
        Ok(_) => validate_state_dir(&dir)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(&dir)?;
            #[cfg(unix)]
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
            validate_state_dir(&dir)?
        }
        Err(e) => return Err(e.into()),
    }
    Ok(dir)
}
fn validate_state_file_meta(meta: &fs::Metadata, max: u64) -> Result<()> {
    if !meta.is_file() || meta.len() > max {
        bail!("invalid sync state file")
    }
    #[cfg(unix)]
    {
        if meta.nlink() != 1
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o777 != 0o600
        {
            bail!("invalid sync state file")
        }
    }
    Ok(())
}
fn state_path_meta(path: &Path, max: u64) -> Result<Option<fs::Metadata>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(v) => v,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if meta.file_type().is_symlink() {
        bail!("invalid sync state file")
    }
    validate_state_file_meta(&meta, max)?;
    Ok(Some(meta))
}
fn read_state(path: &Path, max: u64) -> Result<Option<Vec<u8>>> {
    let Some(before) = state_path_meta(path, max)? else {
        return Ok(None);
    };
    let mut opts = File::options();
    opts.read(true);
    #[cfg(unix)]
    opts.custom_flags(libc::O_NOFOLLOW);
    let mut file = opts.open(path).context("invalid sync state file")?;
    let after = file.metadata()?;
    validate_state_file_meta(&after, max)?;
    #[cfg(unix)]
    if before.dev() != after.dev() || before.ino() != after.ino() {
        bail!("invalid sync state file")
    };
    let mut bytes = Vec::new();
    (&mut file)
        .take(max.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        bail!("invalid sync state file")
    }
    Ok(Some(bytes))
}
fn fsync_state_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}
fn write_state(path: &Path, bytes: &[u8], max: u64, prefix: &str) -> Result<()> {
    if bytes.len() as u64 > max {
        bail!("invalid sync state file")
    }
    let parent = path.parent().context("invalid sync state file")?;
    validate_state_dir(parent)?;
    let _ = state_path_meta(path, max)?;
    let mut t = tempfile::Builder::new()
        .prefix(prefix)
        .tempfile_in(parent)?;
    #[cfg(unix)]
    fs::set_permissions(t.path(), fs::Permissions::from_mode(0o600))?;
    t.write_all(bytes)?;
    t.flush()?;
    t.as_file().sync_all()?;
    validate_state_file_meta(&t.as_file().metadata()?, max)?;
    t.persist(path).map_err(|e| e.error)?;
    let _ = state_path_meta(path, max)?.context("invalid sync state file")?;
    fsync_state_dir(parent)?;
    Ok(())
}
fn pair_server(server: &str) -> Result<String> {
    let value = server.trim_end_matches('/').to_owned();
    let parsed = Url::parse(&value).map_err(|_| anyhow!("--server must be an http(s) URL"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        bail!("--server must be an http(s) URL")
    }
    Ok(value)
}
fn valid_device_id(value: &str) -> bool {
    (20..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn save_pair_identity(path: &Path, identity: &PairIdentity) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(identity)?;
    bytes.push(b'\n');
    write_state(path, &bytes, MAX_IDENTITY_BYTES, ".identity.")
}
fn ensure_pair_identity(
    path: &Path,
    server: &str,
    scope: &str,
    remote_root: &str,
) -> Result<PairIdentity> {
    let server = pair_server(server)?;
    if let Some(bytes) = read_state(path, MAX_IDENTITY_BYTES)? {
        let identity: PairIdentity =
            serde_json::from_slice(&bytes).context("invalid sync folder identity")?;
        if identity.kind != IDENTITY_KIND
            || identity.version != IDENTITY_VERSION
            || Uuid::parse_str(&identity.pair_id).is_err()
            || identity
                .device_id
                .as_deref()
                .is_some_and(|v| !valid_device_id(v))
        {
            bail!("invalid sync folder identity")
        }
        if identity.server != server
            || identity.scope != scope
            || identity.remote_root != remote_root
        {
            bail!("sync-folder-pair-mismatch")
        }
        return Ok(identity);
    }
    let identity = PairIdentity {
        kind: IDENTITY_KIND.into(),
        version: IDENTITY_VERSION,
        pair_id: Uuid::new_v4().to_string(),
        server,
        scope: scope.into(),
        remote_root: remote_root.into(),
        device_id: None,
    };
    save_pair_identity(path, &identity)?;
    Ok(identity)
}

pub fn credential_target(local:&Path,server:&str,scope:&str,remote_root:&str)->Result<CredentialTarget>{
    let local_root=local.canonicalize().with_context(||format!("local folder does not exist: {}",local.display()))?;if !local_root.is_dir(){bail!("local folder does not exist: {}",local.display())}
    let scope=if scope.starts_with("team:"){scope.to_owned()}else{normalize_remote_path(scope)?};let remote_root=normalize_remote_path(remote_root)?;let state_dir=ensure_state_dir(&local_root)?;let identity=ensure_pair_identity(&state_dir.join(IDENTITY_NAME),server,&scope,&remote_root)?;let mut material=b"shnas-sync-keyring-account/v1\0".to_vec();material.extend_from_slice(identity.pair_id.as_bytes());let account=B64URL.encode(Sha256::digest(&material));Ok(CredentialTarget{account,server:identity.server,local_root})
}
fn load_retry(
    path: &Path,
    server: &str,
    scope: &str,
    remote_root: &str,
) -> Result<Option<RetryState>> {
    let Some(bytes) = read_state(path, MAX_QUEUE_BYTES)? else {
        return Ok(None);
    };
    let state: RetryState = serde_json::from_slice(&bytes).context("invalid sync retry queue")?;
    if state.version != 1
        || state.server != server
        || state.scope != scope
        || state.remote_root != remote_root
    {
        return Ok(None);
    }
    Ok(Some(state))
}
fn save_retry(path: &Path, state: &RetryState) -> Result<()> {
    let mut bytes = serde_json::to_vec(state)?;
    bytes.push(b'\n');
    write_state(path, &bytes, MAX_QUEUE_BYTES, ".queue.")
}
fn clear_retry(path: &Path) -> Result<()> {
    if state_path_meta(path, MAX_QUEUE_BYTES)?.is_none() {
        return Ok(());
    }
    fs::remove_file(path)?;
    if let Some(parent) = path.parent() {
        validate_state_dir(parent)?;
        fsync_state_dir(parent)?
    }
    Ok(())
}
fn load_upload_state(path: &Path) -> Result<Option<UploadResumeState>> {
    let Some(bytes) = read_state(path, MAX_UPLOAD_STATE_BYTES)? else {
        return Ok(None);
    };
    let state: UploadResumeState =
        serde_json::from_slice(&bytes).context("invalid sync upload state")?;
    if state.version != 1
        || state.upload_id.is_empty()
        || state.upload_id.len() > 128
        || state.idempotency_key.is_empty()
        || state.idempotency_key.len() > 128
    {
        bail!("invalid sync upload state")
    }
    Ok(Some(state))
}
fn save_upload_state(path: &Path, state: &UploadResumeState) -> Result<()> {
    let mut bytes = serde_json::to_vec(state)?;
    bytes.push(b'\n');
    write_state(path, &bytes, MAX_UPLOAD_STATE_BYTES, ".upload.")
}
fn clear_upload_state(path: &Path) -> Result<()> {
    if state_path_meta(path, MAX_UPLOAD_STATE_BYTES)?.is_none() {
        return Ok(());
    }
    fs::remove_file(path)?;
    if let Some(parent) = path.parent() {
        validate_state_dir(parent)?;
        fsync_state_dir(parent)?
    }
    Ok(())
}
fn upload_idempotency_key(
    pair_id: &str,
    server: &str,
    remote_name: &str,
    local: LocalInfo,
) -> String {
    let mut h = Sha256::new();
    for value in [
        pair_id,
        server,
        "home",
        remote_name,
        &local.size.to_string(),
        &local.mtime_ns.to_string(),
    ] {
        h.update((value.len() as u64).to_be_bytes());
        h.update(value.as_bytes());
    }
    format!("sync-{}", B64URL.encode(h.finalize()))
}
fn load_paused(path: &Path) -> Result<bool> {
    let Some(bytes) = read_state(path, MAX_PAUSE_BYTES)? else {
        return Ok(false);
    };
    let value: Value = serde_json::from_slice(&bytes).context("invalid sync pause state")?;
    if value.get("version").and_then(Value::as_i64) != Some(1)
        || value.get("paused").and_then(Value::as_bool) != Some(true)
    {
        bail!("invalid sync pause state")
    }
    Ok(true)
}
fn set_paused(path: &Path) -> Result<()> {
    let mut bytes = serde_json::to_vec(&json!({"version":1,"paused":true,"updated":now_epoch()}))?;
    bytes.push(b'\n');
    write_state(path, &bytes, MAX_PAUSE_BYTES, ".pause.")
}
fn clear_paused(path: &Path) -> Result<()> {
    if state_path_meta(path, MAX_PAUSE_BYTES)?.is_none() {
        return Ok(());
    }
    fs::remove_file(path)?;
    if let Some(parent) = path.parent() {
        validate_state_dir(parent)?;
        fsync_state_dir(parent)?
    }
    Ok(())
}
fn sync_status_value(root: &Path, state_dir: &Path) -> Result<Value> {
    let pause_path = state_dir.join(PAUSE_NAME);
    let identity = match read_state(&state_dir.join(IDENTITY_NAME), MAX_IDENTITY_BYTES)? {
        Some(bytes) => Some(
            serde_json::from_slice::<PairIdentity>(&bytes)
                .context("invalid sync folder identity")?,
        ),
        None => None,
    };
    let retry = match read_state(&state_dir.join(QUEUE_NAME), MAX_QUEUE_BYTES)? {
        Some(bytes) => {
            Some(serde_json::from_slice::<RetryState>(&bytes).context("invalid sync retry queue")?)
        }
        None => None,
    };
    let mut conflicts = Vec::new();
    for entry in WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| !(entry.depth() == 1 && entry.file_name() == STATE_DIR_NAME))
    {
        let entry = entry?;
        if entry.file_type().is_file() && entry.file_name().to_string_lossy().contains(".conflict-")
        {
            if conflicts.len() < 20 {
                conflicts.push(local_relative(root, entry.path())?);
            }
        }
    }
    Ok(
        json!({"v":1,"paused":load_paused(&pause_path)?,"pair_id":identity.as_ref().map(|v|v.pair_id.as_str()),"server":identity.as_ref().map(|v|v.server.as_str()),"scope":identity.as_ref().map(|v|v.scope.as_str()),"remote_root":identity.as_ref().map(|v|v.remote_root.as_str()),"device_bound":identity.as_ref().and_then(|v|v.device_id.as_ref()).is_some(),"retry":retry.as_ref().map(|v|json!({"attempts":v.attempts,"retryable":v.retryable,"next_retry":v.next_retry,"last_error":v.last_error})),"conflicts":conflicts}),
    )
}

fn local_relative(root: &Path, path: &Path) -> Result<String> {
    let relative = path.strip_prefix(root).context("invalid local path")?;
    let mut parts = Vec::new();
    for part in relative.components() {
        let text = part.as_os_str().to_string_lossy();
        if text.is_empty() || text == "." || text == ".." {
            bail!("invalid local path");
        }
        parts.push(text.into_owned());
    }
    Ok(parts.join("/"))
}

fn conflict_path(path: &Path, stamp: Option<&str>) -> PathBuf {
    let stamp = stamp
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| Local::now().format("%Y%m%d-%H%M%S").to_string());
    let stem = path
        .file_stem()
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_default();
    let suffix = path
        .extension()
        .map(|v| format!(".{}", v.to_string_lossy()))
        .unwrap_or_default();
    let mut index = 1usize;
    loop {
        let marker = if index == 1 {
            format!("{stem}.conflict-{stamp}{suffix}")
        } else {
            format!("{stem}.conflict-{stamp}-{index}{suffix}")
        };
        let candidate = path.with_file_name(marker);
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
        index += 1;
    }
}

fn load_manifest(path: &Path) -> Result<BTreeMap<String, FileRecord>> {
    let Some(bytes) = read_state(path, MAX_MANIFEST_BYTES)? else {
        return Ok(BTreeMap::new());
    };
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|error| anyhow!("cannot read {}: {error}", path.display()))?;
    if value.get("version").and_then(Value::as_i64) != Some(MANIFEST_VERSION) {
        bail!("unsupported sync manifest: {}", path.display());
    }
    let files = value
        .get("files")
        .and_then(Value::as_object)
        .with_context(|| format!("invalid sync manifest: {}", path.display()))?;
    let mut out = BTreeMap::new();
    for (name, record) in files {
        let parsed: FileRecord = serde_json::from_value(record.clone())
            .with_context(|| format!("invalid sync manifest: {}", path.display()))?;
        out.insert(name.clone(), parsed);
    }
    Ok(out)
}

fn save_manifest(path: &Path, files: &BTreeMap<String, FileRecord>) -> Result<()> {
    let value = json!({"version":MANIFEST_VERSION,"files":files});
    let mut bytes = serde_json::to_vec_pretty(&value)?;
    bytes.push(b'\n');
    write_state(path, &bytes, MAX_MANIFEST_BYTES, ".manifest.")
}

fn load_cursor(path: &Path, server: &str, scope: &str, remote_root: &str) -> Result<i64> {
    let Some(bytes) = read_state(path, MAX_CURSOR_BYTES)? else {
        return Ok(0);
    };
    let v: Value = serde_json::from_slice(&bytes).context("invalid sync cursor")?;
    if v.get("version").and_then(Value::as_i64) != Some(CURSOR_VERSION) {
        return Ok(0);
    }
    if v.get("server").and_then(Value::as_str) != Some(server)
        || v.get("scope").and_then(Value::as_str) != Some(scope)
        || v.get("remote_root").and_then(Value::as_str) != Some(remote_root)
    {
        return Ok(0);
    }
    Ok(v.get("cursor").and_then(Value::as_i64).unwrap_or(0).max(0))
}
fn save_cursor(
    path: &Path,
    server: &str,
    scope: &str,
    remote_root: &str,
    cursor: i64,
) -> Result<()> {
    let mut bytes = serde_json::to_vec(
        &json!({"version":CURSOR_VERSION,"server":server,"scope":scope,"remote_root":remote_root,"cursor":cursor.max(0)}),
    )?;
    bytes.push(b'\n');
    write_state(path, &bytes, MAX_CURSOR_BYTES, ".cursor.")
}

fn local_files(root: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let root = root
        .canonicalize()
        .with_context(|| format!("local folder does not exist: {}", root.display()))?;
    if !root.is_dir() {
        bail!("local folder does not exist: {}", root.display());
    }
    let mut result = BTreeMap::new();
    for entry in WalkDir::new(&root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| !(entry.depth() == 1 && entry.file_name() == STATE_DIR_NAME))
    {
        let entry = entry?;
        if entry.depth() == 0 || entry.file_type().is_symlink() || !entry.file_type().is_file() {
            continue;
        }
        result.insert(
            local_relative(&root, entry.path())?,
            entry.path().to_path_buf(),
        );
    }
    Ok(result)
}

fn local_state(path: &Path) -> Result<LocalInfo> {
    let stat = fs::metadata(path)?;
    let modified = stat.modified()?;
    let ns = modified
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| anyhow!("invalid local mtime"))?
        .as_nanos();
    let mtime_ns = i64::try_from(ns).map_err(|_| anyhow!("invalid local mtime"))?;
    let size = i64::try_from(stat.len()).map_err(|_| anyhow!("local file too large"))?;
    Ok(LocalInfo { size, mtime_ns })
}

fn file_changed(previous: Option<&FileRecord>, current: LocalInfo) -> bool {
    let Some(previous) = previous else {
        return true;
    };
    previous.local_size != Some(current.size) || previous.local_mtime_ns != Some(current.mtime_ns)
}

fn remote_changed(previous: Option<&FileRecord>, current: &RemoteInfo) -> bool {
    let Some(previous) = previous else {
        return true;
    };
    if let (Some(old), Some(now)) = (previous.remote_revision, current.revision) {
        if old != now {
            return true;
        }
    }
    previous.remote_size != Some(current.size) || previous.remote_modified != Some(current.modified)
}
fn upload_precondition<'a>(
    scope: &str,
    old: Option<&'a FileRecord>,
    remote_exists: bool,
) -> Result<(Option<&'a str>, bool)> {
    if scope != "home" {
        return Ok((None, false));
    }
    if !remote_exists {
        return Ok((None, true));
    }
    let etag = old
        .and_then(|r| r.remote_etag.as_deref())
        .context("sync-baseline-required")?;
    Ok((Some(etag), false))
}
fn delete_precondition<'a>(
    scope: &str,
    old: Option<&'a FileRecord>,
) -> Result<Option<(&'a str, i64)>> {
    if scope != "home" {
        return Ok(None);
    }
    let old = old.context("sync-baseline-required")?;
    let id = old
        .remote_file_id
        .as_deref()
        .context("sync-baseline-required")?;
    let rev = old.remote_revision.context("sync-baseline-required")?;
    Ok(Some((id, rev)))
}

fn copy_conflict(path: &Path) -> Result<PathBuf> {
    let destination = conflict_path(path, None);
    let metadata = fs::metadata(path)?;
    fs::copy(path, &destination)?;
    fs::set_permissions(&destination, metadata.permissions())?;
    let times = FileTimes::new()
        .set_accessed(metadata.accessed()?)
        .set_modified(metadata.modified()?);
    File::options()
        .write(true)
        .open(&destination)?
        .set_times(times)?;
    Ok(destination)
}

fn append_url_path(base: &str, path: &str) -> Result<Url> {
    let mut url = Url::parse(base).map_err(|_| anyhow!("--server must be an http(s) URL"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        bail!("--server must be an http(s) URL");
    }
    url.set_query(None);
    url.set_fragment(None);
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| anyhow!("--server must be an http(s) URL"))?;
        segments.pop_if_empty();
        for part in path.split('/').filter(|part| !part.is_empty()) {
            segments.push(part);
        }
    }
    Ok(url)
}

struct ShnasClient {
    base: String,
    username: String,
    password: String,
    bearer_token: Option<String>,
    csrf: String,
    cookies: BTreeMap<String, String>,
    client: Client,
    dav_auth: String,
    bandwidth_bps: u64,
    upload_state_path: Option<PathBuf>,
    pair_id: String,
}

impl ShnasClient {
    fn new(
        base: &str,
        username: String,
        password: String,
        bearer_token: Option<String>,
        insecure: bool,
        bandwidth_kbps: u64,
    ) -> Result<Self> {
        let base = base.trim_end_matches('/').to_owned();
        let parsed = Url::parse(&base).map_err(|_| anyhow!("--server must be an http(s) URL"))?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            bail!("--server must be an http(s) URL");
        }
        let user_agent = if cfg!(target_os = "windows") {
            "shNAS Sync/1 Windows"
        } else if cfg!(target_os = "macos") {
            "shNAS Sync/1 macOS"
        } else {
            "shNAS Sync/1 Linux"
        };
        let client = Client::builder()
            .user_agent(user_agent)
            .danger_accept_invalid_certs(insecure && parsed.scheme() == "https")
            .build()?;
        let token = B64.encode(format!("{username}:{password}"));
        Ok(Self {
            base,
            username,
            password,
            bearer_token,
            csrf: String::new(),
            cookies: BTreeMap::new(),
            client,
            dav_auth: format!("Basic {token}"),
            bandwidth_bps: bandwidth_bytes_per_second(bandwidth_kbps),
            upload_state_path: None,
            pair_id: String::new(),
        })
    }

    fn bind_persisted_device(&mut self, device: Option<&str>) {
        if let Some(value) = device.filter(|v| valid_device_id(v)) {
            self.cookies
                .insert("nas_device_id".into(), value.to_owned());
        }
    }
    fn bind_pair_upload_state(&mut self, pair_id: &str, path: PathBuf) {
        self.pair_id = pair_id.to_owned();
        self.upload_state_path = Some(path);
    }
    fn learned_device_id(&self) -> Option<String> {
        self.cookies
            .iter()
            .find(|(name, value)| {
                name.as_str() != "nas_device_id"
                    && name.starts_with("nas_device_")
                    && valid_device_id(value)
            })
            .map(|(_, value)| value.clone())
    }

    fn api_url(&self, path: &str, query: &[(&str, &str)]) -> Result<Url> {
        let mut url = Url::parse(&(self.base.clone() + path))?;
        if !query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in query {
                pairs.append_pair(key, value);
            }
        }
        Ok(url)
    }

    fn cookie_header(&self) -> Option<String> {
        (!self.cookies.is_empty()).then(|| {
            self.cookies
                .iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect::<Vec<_>>()
                .join("; ")
        })
    }

    fn absorb_cookies(&mut self, response: &Response) {
        let values = response
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .filter_map(|value| value.split(';').next())
            .filter_map(|pair| pair.split_once('='))
            .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
            .collect::<Vec<_>>();
        for (name, value) in values {
            if value.is_empty() {
                self.cookies.remove(&name);
            } else {
                self.cookies.insert(name, value);
            }
        }
    }

    async fn api_response(
        &mut self,
        method: Method,
        path: &str,
        payload: Option<&Value>,
        query: &[(&str, &str)],
    ) -> Result<Response> {
        let mut request = self
            .client
            .request(method.clone(), self.api_url(path, query)?)
            .header(ACCEPT, "application/json")
            .timeout(Duration::from_secs(120));
        if let Some(token) = self.bearer_token.as_deref() {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(cookie) = self.cookie_header() {
            request = request.header(COOKIE, cookie);
        }
        if matches!(
            method,
            Method::POST | Method::PUT | Method::PATCH | Method::DELETE
        ) && path.starts_with("/api/")
        {
            request = request.header("X-CSRF-Token", &self.csrf);
        }
        if let Some(payload) = payload {
            request = request
                .header(CONTENT_TYPE, "application/json")
                .json(payload);
        }
        let response = request
            .send()
            .await
            .map_err(|error| anyhow!("network error: {error}"))?;
        self.absorb_cookies(&response);
        if !response.status().is_success() {
            return Err(Self::decode_error(response).await.into());
        }
        Ok(response)
    }

    async fn decode_error(response: Response) -> ApiError {
        let status = response.status().as_u16();
        let mut payload = response.bytes().await.unwrap_or_default().to_vec();
        payload.truncate(4096);
        let body: Value = match serde_json::from_slice(&payload) {
            Ok(value) => value,
            Err(_) => {
                let message =
                    String::from_utf8_lossy(&payload[..payload.len().min(200)]).into_owned();
                return ApiError {
                    status,
                    code: "http-error".into(),
                    message,
                };
            }
        };
        let error = body.get("error").unwrap_or(&body);
        if let Some(object) = error.as_object() {
            let code = object
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("http-error")
                .to_owned();
            let message = object
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| object.get("code").and_then(Value::as_str))
                .unwrap_or("http-error")
                .to_owned();
            ApiError {
                status,
                code,
                message,
            }
        } else {
            ApiError {
                status,
                code: "http-error".into(),
                message: error
                    .as_str()
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| error.to_string()),
            }
        }
    }

    async fn api_json(
        &mut self,
        method: Method,
        path: &str,
        payload: Option<&Value>,
        query: &[(&str, &str)],
    ) -> Result<Value> {
        let body = self
            .api_response(method, path, payload, query)
            .await?
            .bytes()
            .await?;
        if body.is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_slice(&body)
            .map_err(|_| anyhow!("server returned invalid JSON for {path}"))
    }

    async fn login(&mut self, totp: &str) -> Result<()> {
        let mut body = json!({"username": self.username, "password": self.password});
        if !totp.is_empty() {
            body["totp_code"] = Value::String(totp.to_owned());
        }
        let value = self
            .api_json(Method::POST, "/api/v2/login", Some(&body), &[])
            .await?;
        self.csrf = value
            .get("csrf")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if self.csrf.is_empty() {
            bail!("login response did not contain a CSRF token");
        }
        Ok(())
    }

    async fn list_folder(&mut self, scope: &str, path: &str) -> Result<Vec<Value>> {
        let value = self
            .api_json(
                Method::GET,
                "/api/v2/files/list",
                None,
                &[("scope", scope), ("path", path)],
            )
            .await?;
        Ok(value
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    async fn remote_files(
        &mut self,
        scope: &str,
        path: &str,
    ) -> Result<BTreeMap<String, RemoteInfo>> {
        let mut files = BTreeMap::new();
        let mut pending = vec![normalize_remote_path(path)?];
        let mut visited = HashSet::new();
        while let Some(folder) = pending.pop() {
            if !visited.insert(folder.clone()) {
                continue;
            }
            for item in self.list_folder(scope, &folder).await? {
                let name = item.get("name").and_then(Value::as_str).unwrap_or("");
                let child_raw = if folder.is_empty() {
                    name.to_owned()
                } else {
                    format!("{folder}/{name}")
                };
                let child = normalize_remote_path(&child_raw)?;
                if item
                    .get("directory")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    pending.push(child);
                } else {
                    files.insert(
                        child,
                        RemoteInfo {
                            size: item.get("size").and_then(Value::as_i64).unwrap_or(0),
                            modified: item.get("modified").and_then(Value::as_i64).unwrap_or(0),
                            file_id: None,
                            revision: None,
                            etag: None,
                        },
                    );
                }
            }
        }
        Ok(files)
    }

    async fn sync_changes(
        &mut self,
        cursor: i64,
        remote_root: &str,
        bootstrap: bool,
    ) -> Result<(Vec<SyncChange>, i64)> {
        let mut cursor = cursor.max(0);
        let mut out = Vec::new();
        let bootstrap_text = if bootstrap { "1" } else { "0" };
        loop {
            let cursor_text = cursor.to_string();
            let mut query = vec![
                ("scope", "home"),
                ("cursor", cursor_text.as_str()),
                ("limit", "1000"),
                ("bootstrap", bootstrap_text),
            ];
            if !remote_root.is_empty() {
                query.push(("path", remote_root));
            }
            let value = self
                .api_json(Method::GET, "/api/v2/sync/changes", None, &query)
                .await?;
            let items = value
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for item in items {
                out.push(serde_json::from_value(item).context("invalid sync change response")?)
            }
            let next = value
                .get("cursor")
                .and_then(Value::as_i64)
                .unwrap_or(cursor)
                .max(cursor);
            let more = value
                .get("has_more")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if next == cursor && more {
                bail!("sync cursor did not advance")
            }
            cursor = next;
            if !more {
                break;
            }
        }
        Ok((out, cursor))
    }

    async fn sync_rename(
        &mut self,
        file_id: &str,
        expected_revision: i64,
        new_path: &str,
    ) -> Result<Value> {
        self.api_json(Method::POST,"/api/v2/sync/rename",Some(&json!({"v":1,"file_id":file_id,"expected_revision":expected_revision,"new_path":new_path})),&[]).await
    }
    async fn sync_delete(&mut self, file_id: &str, expected_revision: i64) -> Result<Value> {
        self.api_json(
            Method::POST,
            "/api/v2/sync/delete",
            Some(&json!({"v":1,"file_id":file_id,"expected_revision":expected_revision})),
            &[],
        )
        .await
    }

    async fn sync_download(&mut self, info: &RemoteInfo, destination: &Path) -> Result<()> {
        let file_id = info.file_id.as_deref().context("sync-baseline-required")?;
        let revision = info.revision.context("sync-baseline-required")?;
        let etag = info.etag.as_deref().context("sync-baseline-required")?;
        if !file_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || file_id.len() > 64
        {
            bail!("invalid sync file id")
        }
        if revision < 1 || info.size < 0 {
            bail!("invalid sync revision")
        }
        let name = destination
            .file_name()
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_else(|| "download".into());
        let temporary =
            destination.with_file_name(format!(".{name}.shnas-download-{file_id}-{revision}.part"));
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?
        }
        let mut offset = match fs::symlink_metadata(&temporary) {
            Ok(m) => {
                if m.file_type().is_symlink() || !m.is_file() {
                    bail!("invalid sync partial")
                };
                if m.len() > info.size as u64 {
                    fs::remove_file(&temporary)?;
                    0
                } else {
                    m.len()
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e.into()),
        };
        let revision_text = revision.to_string();
        let path = format!("/api/v2/sync/download/{file_id}");
        let query = [("expected_revision", revision_text.as_str())];
        if offset == info.size as u64 && offset > 0 {
            let mut request = self
                .client
                .request(Method::HEAD, self.api_url(&path, &query)?)
                .header(ACCEPT, "application/octet-stream")
                .header(IF_MATCH, etag)
                .timeout(Duration::from_secs(120));
            // A token-only session has no cookie jar, so omitting the bearer header
            // here made every sync-token download fail with 401.
            if let Some(token) = self.bearer_token.as_deref() {
                request = request.header(AUTHORIZATION, format!("Bearer {token}"));
            }
            if let Some(cookie) = self.cookie_header() {
                request = request.header(COOKIE, cookie)
            }
            let response = request
                .send()
                .await
                .map_err(|e| anyhow!("network error: {e}"))?;
            self.absorb_cookies(&response);
            if !response.status().is_success() {
                return Err(Self::decode_error(response).await.into());
            }
            tokio::fs::rename(&temporary, destination).await?;
            return Ok(());
        }
        let mut request = self
            .client
            .request(Method::GET, self.api_url(&path, &query)?)
            .header(ACCEPT, "application/octet-stream")
            .header(IF_MATCH, etag)
            .timeout(Duration::from_secs(300));
        if let Some(token) = self.bearer_token.as_deref() {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(cookie) = self.cookie_header() {
            request = request.header(COOKIE, cookie)
        }
        if offset > 0 {
            request = request
                .header("range", format!("bytes={offset}-"))
                .header("if-range", etag)
        }
        let response = request
            .send()
            .await
            .map_err(|e| anyhow!("network error: {e}"))?;
        self.absorb_cookies(&response);
        if !response.status().is_success() {
            return Err(Self::decode_error(response).await.into());
        }
        let returned_etag = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .context("sync download missing etag")?;
        if returned_etag != etag {
            bail!("sync-revision-conflict")
        }
        let status = response.status();
        if offset > 0 && status == reqwest::StatusCode::OK {
            offset = 0
        } else if offset > 0 && status != reqwest::StatusCode::PARTIAL_CONTENT {
            bail!("invalid sync range response")
        }
        if status == reqwest::StatusCode::PARTIAL_CONTENT {
            let expected = format!("bytes {offset}-");
            let raw = response
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .context("invalid sync range response")?;
            if !raw.starts_with(&expected) {
                bail!("invalid sync range response")
            }
        }
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create(true);
        let mut output = options.open(&temporary).await?;
        if offset == 0 {
            output.set_len(0).await?;
        }
        output.seek(std::io::SeekFrom::Start(offset)).await?;
        let mut stream = response.bytes_stream();
        let started = Instant::now();
        let mut transferred = 0u64;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            output.write_all(&chunk).await?;
            transferred = transferred.saturating_add(chunk.len() as u64);
            throttle_transfer(self.bandwidth_bps, started, transferred).await
        }
        output.flush().await?;
        output.sync_all().await?;
        drop(output);
        let final_len = fs::metadata(&temporary)?.len();
        if final_len != info.size as u64 {
            bail!("sync-download-incomplete")
        }
        tokio::fs::rename(&temporary, destination).await?;
        Ok(())
    }

    async fn download(&mut self, scope: &str, path: &str, destination: &Path) -> Result<()> {
        let response = self
            .api_response(
                Method::GET,
                "/api/v2/files/download",
                None,
                &[("scope", scope), ("path", path)],
            )
            .await?;
        let name = destination
            .file_name()
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_else(|| "download".into());
        let temporary = destination.with_file_name(format!(
            ".{name}.shnas-download-{}.part",
            Uuid::new_v4().simple()
        ));
        let result = async {
            let mut output = tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .await?;
            let mut stream = response.bytes_stream();
            let started = Instant::now();
            let mut transferred = 0u64;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk?;
                output.write_all(&chunk).await?;
                transferred = transferred.saturating_add(chunk.len() as u64);
                throttle_transfer(self.bandwidth_bps, started, transferred).await;
            }
            output.flush().await?;
            output.sync_all().await?;
            drop(output);
            tokio::fs::rename(&temporary, destination).await?;
            Ok::<(), anyhow::Error>(())
        }
        .await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&temporary).await;
        }
        result
    }

    fn dav_resource(scope: &str, path: &str) -> Result<String> {
        let prefix = if scope == "home" {
            "dav/home".to_owned()
        } else if scope == "shared" {
            "dav/shared".to_owned()
        } else if let Some(team) = scope.strip_prefix("team:") {
            format!("dav/team/{team}")
        } else {
            bail!("unsupported sync scope: {scope}");
        };
        let path = normalize_remote_path(path)?;
        Ok(if path.is_empty() {
            prefix
        } else {
            format!("{prefix}/{path}")
        })
    }

    async fn dav_request(&self, method: Method, path: &str, source: Option<&Path>) -> Result<u16> {
        self.dav_request_precondition(method, path, source, None, false)
            .await
    }

    async fn dav_request_precondition(
        &self,
        method: Method,
        path: &str,
        source: Option<&Path>,
        expected_etag: Option<&str>,
        create_only: bool,
    ) -> Result<u16> {
        if expected_etag.is_some() && create_only {
            bail!("invalid sync precondition")
        }
        let url = append_url_path(&self.base, path)?;
        let length = match source {
            Some(path) => fs::metadata(path)?.len(),
            None => 0,
        };
        let mut request = self
            .client
            .request(method, url)
            .header(AUTHORIZATION, &self.dav_auth)
            .header(CONTENT_LENGTH, length)
            .header(CONNECTION, "close")
            .timeout(Duration::from_secs(300));
        if let Some(etag) = expected_etag {
            request = request.header(IF_MATCH, etag)
        } else if create_only {
            request = request.header(IF_NONE_MATCH, "*")
        }
        if let Some(source) = source {
            let file = tokio::fs::File::open(source).await?;
            if self.bandwidth_bps > 0 {
                let limit = self.bandwidth_bps;
                let mut source_stream = ReaderStream::new(file);
                let throttled = async_stream::stream! {let started=Instant::now();let mut transferred=0u64;while let Some(item)=source_stream.next().await{match item{Ok(chunk)=>{transferred=transferred.saturating_add(chunk.len() as u64);throttle_transfer(limit,started,transferred).await;yield Result::<_,std::io::Error>::Ok(chunk)},Err(error)=>{yield Result::<_,std::io::Error>::Err(error);break}}}};
                request = request.body(reqwest::Body::wrap_stream(throttled));
            } else {
                request = request.body(reqwest::Body::wrap_stream(ReaderStream::new(file)));
            }
        } else {
            request = request.body(Vec::new());
        }
        let response = request
            .send()
            .await
            .map_err(|error| anyhow!("WebDAV network error: {error}"))?;
        let status = response.status().as_u16();
        if status >= 400 {
            let mut body = response.bytes().await.unwrap_or_default().to_vec();
            body.truncate(4096);
            return Err(ApiError {
                status,
                code: "webdav-error".into(),
                message: if body.is_empty() {
                    "WebDAV request failed".into()
                } else {
                    String::from_utf8_lossy(&body[..body.len().min(200)]).into_owned()
                },
            }
            .into());
        }
        Ok(status)
    }

    async fn ensure_dav_folder(
        &self,
        scope: &str,
        folder: &str,
        created: &mut HashSet<(String, String)>,
    ) -> Result<()> {
        let folder = normalize_remote_path(folder)?;
        if folder.is_empty() || created.contains(&(scope.to_owned(), folder.clone())) {
            return Ok(());
        }
        let mut current = Vec::new();
        for part in folder.split('/') {
            current.push(part);
            let current_path = current.join("/");
            let marker = (scope.to_owned(), current_path.clone());
            if created.contains(&marker) {
                continue;
            }
            let resource = Self::dav_resource(scope, &current_path)?;
            if let Err(error) = self
                .dav_request(Method::from_bytes(b"MKCOL")?, &resource, None)
                .await
            {
                let status = error.downcast_ref::<ApiError>().map(|e| e.status);
                if !matches!(status, Some(405 | 409)) {
                    return Err(error);
                }
            }
            created.insert(marker);
        }
        Ok(())
    }

    async fn sync_upload_chunk(
        &mut self,
        id: &str,
        source: &Path,
        start: u64,
        total: u64,
        count: u64,
    ) -> Result<Value> {
        if count == 0 || start >= total || start.saturating_add(count) > total {
            bail!("invalid sync upload chunk")
        }
        let path = format!("/api/v2/uploads/resumable/{id}");
        let url = self.api_url(&path, &[])?;
        let mut file = tokio::fs::File::open(source).await?;
        file.seek(std::io::SeekFrom::Start(start)).await?;
        let reader = file.take(count);
        let mut request = self
            .client
            .request(Method::PUT, url)
            .header(ACCEPT, "application/json")
            .header(CONTENT_TYPE, "application/octet-stream")
            .header(CONTENT_LENGTH, count.to_string())
            .header(
                "Content-Range",
                format!("bytes {start}-{}/{total}", start + count - 1),
            )
            .header("X-CSRF-Token", &self.csrf)
            .timeout(Duration::from_secs(900));
        if let Some(token) = self.bearer_token.as_deref() {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(cookie) = self.cookie_header() {
            request = request.header(COOKIE, cookie)
        }
        if self.bandwidth_bps > 0 {
            let limit = self.bandwidth_bps;
            let mut stream = ReaderStream::new(reader);
            let body = async_stream::stream! {let started=Instant::now();let mut transferred=0u64;while let Some(item)=stream.next().await{match item{Ok(chunk)=>{transferred=transferred.saturating_add(chunk.len() as u64);throttle_transfer(limit,started,transferred).await;yield Result::<_,std::io::Error>::Ok(chunk)},Err(error)=>{yield Result::<_,std::io::Error>::Err(error);break}}}};
            request = request.body(reqwest::Body::wrap_stream(body));
        } else {
            request = request.body(reqwest::Body::wrap_stream(ReaderStream::new(reader)));
        }
        let response = request
            .send()
            .await
            .map_err(|error| anyhow!("network error: {error}"))?;
        self.absorb_cookies(&response);
        if !response.status().is_success() {
            return Err(Self::decode_error(response).await.into());
        }
        let bytes = response.bytes().await?;
        serde_json::from_slice(&bytes)
            .map_err(|_| anyhow!("server returned invalid JSON for resumable upload"))
    }

    async fn cancel_sync_upload(&mut self, id: &str, state_path: &Path) -> Result<()> {
        let path = format!("/api/v2/uploads/resumable/{id}");
        match self.api_response(Method::DELETE, &path, None, &[]).await {
            Ok(_) => {
                clear_upload_state(state_path)?;
                Ok(())
            }
            Err(error) if api_status(&error) == Some(404) => {
                clear_upload_state(state_path)?;
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    async fn resumable_sync_upload(
        &mut self,
        relative: &str,
        source: &Path,
        old: Option<&FileRecord>,
        remote_exists: bool,
    ) -> Result<()> {
        let state_path = self
            .upload_state_path
            .clone()
            .context("sync upload state not bound")?;
        if self.pair_id.is_empty() {
            bail!("sync upload pair not bound")
        }
        let relative = normalize_remote_path(relative)?;
        if relative.is_empty() {
            bail!("invalid sync upload path")
        }
        let local = local_state(source)?;
        if local.size < 0 {
            bail!("invalid sync upload size")
        }
        let total = local.size as u64;
        let key = upload_idempotency_key(&self.pair_id, &self.base, &relative, local);
        let mut state = load_upload_state(&state_path)?;
        if let Some(current) = state.as_ref() {
            let matches = current.server == self.base
                && current.scope == "home"
                && current.remote_name == relative
                && current.local_size == local.size
                && current.local_mtime_ns == local.mtime_ns
                && current.idempotency_key == key;
            if !matches {
                let id = current.upload_id.clone();
                self.cancel_sync_upload(&id, &state_path).await?;
                state = None;
            }
        }
        if state.is_none() {
            let (parent, name) = relative
                .rsplit_once('/')
                .map(|v| (v.0, v.1))
                .unwrap_or(("", relative.as_str()));
            if name.is_empty() {
                bail!("invalid sync upload path")
            }
            let value=self.api_json(Method::POST,"/api/v2/uploads/resumable",Some(&json!({"v":1,"scope":"home","path":parent,"name":name,"total_bytes":total,"idempotency_key":key})),&[]).await?;
            let id = value
                .get("id")
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty() && v.len() <= 128)
                .context("invalid resumable create response")?
                .to_owned();
            let created = UploadResumeState {
                version: 1,
                server: self.base.clone(),
                scope: "home".into(),
                remote_name: relative.clone(),
                local_size: local.size,
                local_mtime_ns: local.mtime_ns,
                idempotency_key: key.clone(),
                upload_id: id,
            };
            save_upload_state(&state_path, &created)?;
            state = Some(created);
        }
        let state = state.context("sync upload state missing")?;
        let status_path = format!("/api/v2/uploads/resumable/{}", state.upload_id);
        let status = self.api_json(Method::GET, &status_path, None, &[]).await?;
        let state_name = status.get("state").and_then(Value::as_str).unwrap_or("");
        let mut offset = status
            .get("received_bytes")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let server_total = status
            .get("total_bytes")
            .and_then(Value::as_u64)
            .unwrap_or(total);
        if server_total != total || offset > total {
            bail!("invalid resumable status response")
        }
        if !matches!(state_name, "created" | "uploading" | "complete") {
            bail!("upload-session-not-ready")
        }
        if state_name != "complete" {
            while offset < total {
                if local_state(source)? != local {
                    let _ = self.cancel_sync_upload(&state.upload_id, &state_path).await;
                    let _ = clear_upload_state(&state_path);
                    bail!("sync-local-file-changed")
                }
                let count = RESUMABLE_CHUNK_BYTES.min(total - offset);
                let value = self
                    .sync_upload_chunk(&state.upload_id, source, offset, total, count)
                    .await?;
                let next = value
                    .get("received_bytes")
                    .and_then(Value::as_u64)
                    .context("invalid resumable upload response")?;
                if next <= offset || next > total {
                    bail!("sync upload offset did not advance")
                }
                offset = next;
            }
        }
        if local_state(source)? != local {
            let _ = self.cancel_sync_upload(&state.upload_id, &state_path).await;
            let _ = clear_upload_state(&state_path);
            bail!("sync-local-file-changed")
        }
        let (expected_file_id, expected_revision) = if remote_exists {
            let old = old.context("sync-baseline-required")?;
            let file_id = old
                .remote_file_id
                .as_deref()
                .context("sync-baseline-required")?;
            let revision = old.remote_revision.context("sync-baseline-required")?;
            (Value::String(file_id.to_owned()), revision)
        } else {
            (Value::Null, 0)
        };
        let payload = json!({"v":1,"id":state.upload_id,"expected_file_id":expected_file_id,"expected_revision":expected_revision});
        match self
            .api_json(
                Method::POST,
                "/api/v2/sync/upload/complete",
                Some(&payload),
                &[],
            )
            .await
        {
            Ok(value) => {
                if value.get("object").and_then(Value::as_object).is_none() {
                    bail!("invalid sync upload complete response")
                }
                clear_upload_state(&state_path)?;
                Ok(())
            }
            Err(error) if api_code(&error) == Some("sync-revision-conflict") => {
                let _ = self.cancel_sync_upload(&state.upload_id, &state_path).await;
                let _ = clear_upload_state(&state_path);
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    async fn upload(
        &mut self,
        scope: &str,
        relative: &str,
        source: &Path,
        created: &mut HashSet<(String, String)>,
        old: Option<&FileRecord>,
        remote_exists: bool,
    ) -> Result<()> {
        if scope == "home" {
            return self
                .resumable_sync_upload(relative, source, old, remote_exists)
                .await;
        }
        let (expected_etag, create_only) = upload_precondition(scope, old, remote_exists)?;
        let parent = relative.rsplit_once('/').map(|v| v.0).unwrap_or("");
        self.ensure_dav_folder(scope, parent, created).await?;
        let resource = Self::dav_resource(scope, relative)?;
        match self
            .dav_request_precondition(
                Method::PUT,
                &resource,
                Some(source),
                expected_etag,
                create_only,
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(error) if api_status(&error) == Some(412) => bail!("sync-revision-conflict"),
            Err(error) => Err(error),
        }
    }

    async fn delete_remote(&self, scope: &str, relative: &str) -> Result<()> {
        let resource = Self::dav_resource(scope, relative)?;
        self.dav_request(Method::DELETE, &resource, None).await?;
        Ok(())
    }
}

fn api_status(error: &anyhow::Error) -> Option<u16> {
    error.downcast_ref::<ApiError>().map(|error| error.status)
}
fn api_code(error: &anyhow::Error) -> Option<&str> {
    error
        .downcast_ref::<ApiError>()
        .map(|error| error.code.as_str())
}

fn remote_from_manifest(previous: &BTreeMap<String, FileRecord>) -> BTreeMap<String, RemoteInfo> {
    previous
        .iter()
        .filter_map(|(path, r)| {
            Some((
                path.clone(),
                RemoteInfo {
                    size: r.remote_size?,
                    modified: r.remote_modified?,
                    file_id: r.remote_file_id.clone(),
                    revision: r.remote_revision,
                    etag: r.remote_etag.clone(),
                },
            ))
        })
        .collect()
}
fn relative_change_path(path: &str, remote_root: &str) -> Option<String> {
    if remote_root.is_empty() {
        return Some(path.to_owned());
    }
    if path == remote_root {
        return None;
    }
    let prefix = format!("{remote_root}/");
    path.strip_prefix(&prefix).map(ToOwned::to_owned)
}
fn apply_sync_changes(
    remote: &mut BTreeMap<String, RemoteInfo>,
    changes: &[SyncChange],
    remote_root: &str,
) {
    for c in changes {
        let old_rel = c
            .old_path
            .as_deref()
            .and_then(|p| relative_change_path(p, remote_root));
        let new_rel = relative_change_path(&c.path, remote_root);
        if c.kind == "rename" {
            if let Some(old) = old_rel.as_deref() {
                remote.remove(old);
            }
        }
        if c.kind == "delete" {
            if let Some(path) = new_rel.as_deref() {
                remote.remove(path);
            }
            continue;
        }
        if let Some(path) = new_rel {
            remote.insert(
                path,
                RemoteInfo {
                    size: c.size,
                    modified: c.mtime_ns,
                    file_id: Some(c.file_id.clone()),
                    revision: Some(c.revision),
                    etag: Some(c.etag.clone()),
                },
            );
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LocalRename {
    old_path: String,
    new_path: String,
    file_id: String,
    revision: i64,
}
fn detect_local_renames(
    previous: &BTreeMap<String, FileRecord>,
    local: &BTreeMap<String, PathBuf>,
    remote: &BTreeMap<String, RemoteInfo>,
) -> Result<Vec<LocalRename>> {
    let mut used = HashSet::new();
    let mut out = Vec::new();
    for (new_path, local_path) in local.iter().filter(|(p, _)| !previous.contains_key(*p)) {
        let state = local_state(local_path)?;
        let candidates = previous
            .iter()
            .filter_map(|(old_path, record)| {
                if local.contains_key(old_path) || used.contains(old_path) {
                    return None;
                }
                let file_id = record.remote_file_id.as_ref()?;
                let revision = record.remote_revision?;
                let current = remote.get(old_path)?;
                if record.local_size != Some(state.size)
                    || record.local_mtime_ns != Some(state.mtime_ns)
                    || current.file_id.as_ref() != Some(file_id)
                    || current.revision != Some(revision)
                {
                    return None;
                }
                Some(LocalRename {
                    old_path: old_path.clone(),
                    new_path: new_path.clone(),
                    file_id: file_id.clone(),
                    revision,
                })
            })
            .collect::<Vec<_>>();
        if candidates.len() == 1 {
            let rename = candidates.into_iter().next().unwrap();
            used.insert(rename.old_path.clone());
            out.push(rename)
        }
    }
    Ok(out)
}
fn remote_info_from_object(value: &Value) -> Result<RemoteInfo> {
    Ok(RemoteInfo {
        size: value
            .get("size")
            .and_then(Value::as_i64)
            .context("invalid sync object")?,
        modified: value
            .get("mtime_ns")
            .and_then(Value::as_i64)
            .context("invalid sync object")?,
        file_id: value
            .get("file_id")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        revision: value.get("revision").and_then(Value::as_i64),
        etag: value
            .get("etag")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
    })
}

fn relative_remote(
    files: BTreeMap<String, RemoteInfo>,
    remote_root: &str,
) -> BTreeMap<String, RemoteInfo> {
    if remote_root.is_empty() {
        return files;
    }
    let prefix = format!("{remote_root}/");
    files
        .into_iter()
        .filter_map(|(mut name, metadata)| {
            if name == remote_root || !name.starts_with(&prefix) {
                return None;
            }
            name = name[prefix.len()..].to_owned();
            Some((name, metadata))
        })
        .collect()
}

async fn run_sync(
    client: &mut ShnasClient,
    root: &Path,
    scope: &str,
    direction: &str,
    delete: bool,
    dry_run: bool,
    remote_root: &str,
    includes: &[String],
    ignores: &[String],
) -> Result<()> {
    let root = root
        .canonicalize()
        .with_context(|| format!("local folder does not exist: {}", root.display()))?;
    if !root.is_dir() {
        bail!("local folder does not exist: {}", root.display());
    }
    let remote_root = normalize_remote_path(remote_root)?;
    let state_dir = ensure_state_dir(&root)?;
    let manifest_path = state_dir.join(MANIFEST_NAME);
    let cursor_path = state_dir.join(CURSOR_NAME);
    let previous = load_manifest(&manifest_path)?;
    let mut local = local_files(&root)?;
    local.retain(|path, _| selected_path(path, includes, ignores));
    let prefix = if remote_root.is_empty() {
        String::new()
    } else {
        format!("{remote_root}/")
    };
    let remote_name = |relative: &str| -> String {
        if relative.is_empty() {
            remote_root.clone()
        } else {
            format!("{prefix}{relative}")
        }
    };

    // Home scope uploads go through the resumable API, which creates the destination
    // path server-side. Pre-creating it over WebDAV would also break sync tokens,
    // which deliberately carry no WebDAV access.
    if !remote_root.is_empty()
        && scope != "home"
        && matches!(direction, "push" | "two-way")
        && !dry_run
    {
        client
            .ensure_dav_folder(scope, &remote_root, &mut HashSet::new())
            .await?;
    }
    let (mut remote, mut next_cursor) = if scope == "home" {
        let cursor = load_cursor(&cursor_path, &client.base, scope, &remote_root)?;
        let mut state = remote_from_manifest(&previous);
        if cursor == 0 {
            state.clear()
        }
        let fetched = client.sync_changes(cursor, &remote_root, cursor == 0).await;
        let (changes, next) = match fetched {
            Ok(v) => v,
            Err(error) if api_code(&error) == Some("sync-resync-required") => {
                state.clear();
                client.sync_changes(0, &remote_root, true).await?
            }
            Err(error) => return Err(error),
        };
        apply_sync_changes(&mut state, &changes, &remote_root);
        (state, next)
    } else {
        let state = match client.remote_files(scope, &remote_root).await {
            Ok(files) => relative_remote(files, &remote_root),
            Err(error) if api_status(&error) == Some(404) && direction != "pull" => BTreeMap::new(),
            Err(error) => return Err(error),
        };
        (state, 0)
    };
    remote.retain(|path, _| selected_path(path, includes, ignores));
    validate_remote_paths_for_client(&remote)?;
    let mut created_folders = HashSet::new();
    let local_renames = if scope == "home" && matches!(direction, "push" | "two-way") {
        detect_local_renames(&previous, &local, &remote)?
    } else {
        Vec::new()
    };
    for rename in local_renames {
        println!("{:>8} {} -> {}", "RENAME", rename.old_path, rename.new_path);
        if !dry_run {
            let target = remote_name(&rename.new_path);
            let parent = target.rsplit_once('/').map(|v| v.0).unwrap_or("");
            if scope != "home" {
                client
                    .ensure_dav_folder(scope, parent, &mut created_folders)
                    .await?;
            }
            let value = client
                .sync_rename(&rename.file_id, rename.revision, &target)
                .await?;
            remote.remove(&rename.old_path);
            remote.insert(rename.new_path, remote_info_from_object(&value)?);
        }
    }
    let all_paths: BTreeSet<String> = local.keys().chain(remote.keys()).cloned().collect();

    let announce = |action: &str, relative: &str| {
        println!("{action:>8} {relative}");
    };

    for relative in all_paths {
        let local_path = local.get(&relative);
        let remote_info = remote.get(&relative).cloned();
        let old = previous.get(&relative);
        let old_truthy = old.is_some_and(FileRecord::truthy);
        let local_info = local_path.map(|path| local_state(path)).transpose()?;

        match (local_path, remote_info) {
            (Some(local_path), Some(remote_info)) => {
                let local_changed_now =
                    file_changed(old, local_info.context("missing local state")?);
                let remote_changed_now = remote_changed(old, &remote_info);
                if direction == "pull" {
                    if local_changed_now && old_truthy && remote_changed_now {
                        let conflict = if dry_run {
                            local_path.to_path_buf()
                        } else {
                            copy_conflict(local_path)?
                        };
                        let name = local_relative(&root, &conflict)?;
                        announce("CONFLICT", &name);
                    }
                    if !old_truthy || local_changed_now || remote_changed_now {
                        announce("DOWNLOAD", &relative);
                        if !dry_run {
                            if let Some(parent) = local_path.parent() {
                                fs::create_dir_all(parent)?;
                            }
                            if scope == "home" {
                                client.sync_download(&remote_info, local_path).await?;
                            } else {
                                client
                                    .download(scope, &remote_name(&relative), local_path)
                                    .await?;
                            }
                        }
                    }
                } else if direction == "push" {
                    if !old_truthy || local_changed_now || remote_changed_now {
                        announce("UPLOAD", &relative);
                        if !dry_run {
                            client
                                .upload(
                                    scope,
                                    &remote_name(&relative),
                                    local_path,
                                    &mut created_folders,
                                    old,
                                    true,
                                )
                                .await?;
                        }
                    }
                } else if old_truthy && local_changed_now && remote_changed_now {
                    let conflict = if dry_run {
                        local_path.to_path_buf()
                    } else {
                        copy_conflict(local_path)?
                    };
                    let name = local_relative(&root, &conflict)?;
                    announce("CONFLICT", &name);
                    announce("DOWNLOAD", &relative);
                    if !dry_run {
                        if scope == "home" {
                            client.sync_download(&remote_info, local_path).await?;
                        } else {
                            client
                                .download(scope, &remote_name(&relative), local_path)
                                .await?;
                        }
                    }
                } else if old_truthy && local_changed_now {
                    announce("UPLOAD", &relative);
                    if !dry_run {
                        client
                            .upload(
                                scope,
                                &remote_name(&relative),
                                local_path,
                                &mut created_folders,
                                old,
                                true,
                            )
                            .await?;
                    }
                } else if old_truthy && remote_changed_now {
                    announce("DOWNLOAD", &relative);
                    if !dry_run {
                        if scope == "home" {
                            client.sync_download(&remote_info, local_path).await?;
                        } else {
                            client
                                .download(scope, &remote_name(&relative), local_path)
                                .await?;
                        }
                    }
                } else if !old_truthy
                    && local_info.context("missing local state")?.size != remote_info.size
                {
                    let conflict = if dry_run {
                        local_path.to_path_buf()
                    } else {
                        copy_conflict(local_path)?
                    };
                    let name = local_relative(&root, &conflict)?;
                    announce("CONFLICT", &name);
                    announce("DOWNLOAD", &relative);
                    if !dry_run {
                        if scope == "home" {
                            client.sync_download(&remote_info, local_path).await?;
                        } else {
                            client
                                .download(scope, &remote_name(&relative), local_path)
                                .await?;
                        }
                    }
                }
            }
            (Some(local_path), None) => {
                if direction == "push" {
                    announce("UPLOAD", &relative);
                    if !dry_run {
                        client
                            .upload(
                                scope,
                                &remote_name(&relative),
                                local_path,
                                &mut created_folders,
                                old,
                                false,
                            )
                            .await?;
                    }
                } else if direction == "two-way" {
                    let unchanged = old_truthy
                        && !file_changed(old, local_info.context("missing local state")?);
                    if delete && unchanged {
                        announce("DELETE", &relative);
                        if !dry_run {
                            fs::remove_file(local_path)?;
                        }
                    } else {
                        announce("UPLOAD", &relative);
                        if !dry_run {
                            client
                                .upload(
                                    scope,
                                    &remote_name(&relative),
                                    local_path,
                                    &mut created_folders,
                                    old,
                                    false,
                                )
                                .await?;
                        }
                    }
                } else if delete && old_truthy {
                    announce("DELETE", &relative);
                    if !dry_run {
                        fs::remove_file(local_path)?;
                    }
                }
            }
            (None, Some(remote_info)) => {
                if direction == "two-way"
                    && delete
                    && old_truthy
                    && !remote_changed(old, &remote_info)
                {
                    announce("DELETE", &relative);
                    if !dry_run {
                        if let Some((file_id, revision)) = delete_precondition(scope, old)? {
                            client.sync_delete(file_id, revision).await?;
                        } else {
                            client.delete_remote(scope, &remote_name(&relative)).await?;
                        }
                    }
                } else if matches!(direction, "pull" | "two-way") {
                    let destination = remote_path_to_local(&root, &relative)?;
                    announce("DOWNLOAD", &relative);
                    if !dry_run {
                        if let Some(parent) = destination.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        if scope == "home" {
                            client.sync_download(&remote_info, &destination).await?;
                        } else {
                            client
                                .download(scope, &remote_name(&relative), &destination)
                                .await?;
                        }
                    }
                } else if delete && old_truthy {
                    announce("DELETE", &relative);
                    if !dry_run {
                        if let Some((file_id, revision)) = delete_precondition(scope, old)? {
                            client.sync_delete(file_id, revision).await?;
                        } else {
                            client.delete_remote(scope, &remote_name(&relative)).await?;
                        }
                    }
                }
            }
            (None, None) => {}
        }
    }

    if dry_run {
        return Ok(());
    }

    let mut final_local = local_files(&root)?;
    final_local.retain(|path, _| selected_path(path, includes, ignores));
    if scope == "home" {
        match client.sync_changes(next_cursor, &remote_root, false).await {
            Ok((changes, cursor)) => {
                apply_sync_changes(&mut remote, &changes, &remote_root);
                next_cursor = cursor
            }
            Err(error) if api_code(&error) == Some("sync-resync-required") => {
                remote.clear();
                let (changes, cursor) = client.sync_changes(0, &remote_root, true).await?;
                apply_sync_changes(&mut remote, &changes, &remote_root);
                next_cursor = cursor
            }
            Err(error) => return Err(error),
        }
    } else {
        remote = relative_remote(
            client.remote_files(scope, &remote_root).await?,
            &remote_root,
        );
    }
    remote.retain(|path, _| selected_path(path, includes, ignores));
    validate_remote_paths_for_client(&remote)?;
    let final_remote = remote;
    let all: BTreeSet<String> = final_local
        .keys()
        .chain(final_remote.keys())
        .cloned()
        .collect();
    let mut files = BTreeMap::new();
    for relative in all {
        let local_info = final_local
            .get(&relative)
            .map(|p| local_state(p))
            .transpose()?;
        let remote_info = final_remote.get(&relative);
        if local_info.is_none() && remote_info.is_none() {
            continue;
        }
        files.insert(
            relative,
            FileRecord {
                local_size: local_info.map(|v| v.size),
                local_mtime_ns: local_info.map(|v| v.mtime_ns),
                remote_size: remote_info.map(|v| v.size),
                remote_modified: remote_info.map(|v| v.modified),
                remote_file_id: remote_info.and_then(|v| v.file_id.clone()),
                remote_revision: remote_info.and_then(|v| v.revision),
                remote_etag: remote_info.and_then(|v| v.etag.clone()),
            },
        );
    }
    save_manifest(&manifest_path, &files)?;
    if scope == "home" {
        save_cursor(&cursor_path, &client.base, scope, &remote_root, next_cursor)?
    }
    Ok(())
}

fn remote_path_to_local(root: &Path, relative: &str) -> Result<PathBuf> {
    let relative = normalize_remote_path(relative)?;
    let mut path = root.to_path_buf();
    for part in relative.split('/').filter(|part| !part.is_empty()) {
        path.push(part);
    }
    Ok(path)
}

fn option_value(
    args: &[String],
    index: &mut usize,
    raw: &str,
    name: &str,
) -> Result<Option<String>> {
    if raw == name {
        *index += 1;
        return args
            .get(*index)
            .cloned()
            .map(Some)
            .ok_or_else(|| anyhow!("argument {name}: expected one argument"));
    }
    if let Some(value) = raw.strip_prefix(&format!("{name}=")) {
        return Ok(Some(value.to_owned()));
    }
    Ok(None)
}

fn print_help() {
    println!("Synchronize one local folder with shNAS");
    println!("usage: shnas sync --local FOLDER [--server URL] [--username USER]");
    println!("                  [--token-env NAME]");
    println!("                  [--password-env NAME] [--totp-env NAME]");
    println!("                  [--scope SCOPE] [--remote-path PATH]");
    println!("                  [--direction pull|push|two-way] [--delete] [--dry-run]");
    println!("                  [--include RULE]... [--ignore RULE]...");
    println!("                  [--insecure] [--once] [--interval SECONDS]");
    println!("                  [--bandwidth-kbps KILOBITS_PER_SECOND]");
    println!("                  [--pause | --resume | --status]");
    println!(
        "credentials: prefer SHNAS_SYNC_TOKEN or --token-env; password/TOTP environment variables remain a fallback"
    );
    println!("plaintext --token, --password and --totp arguments are rejected");
}

fn parse_args(args: Vec<String>) -> Result<Option<SyncArgs>> {
    let mut parsed = SyncArgs {
        server: env::var("SHNAS_SERVER").unwrap_or_default(),
        username: env::var("SHNAS_USERNAME").unwrap_or_default(),
        password_env: env::var("SHNAS_PASSWORD_ENV")
            .ok()
            .filter(|v| !v.is_empty()),
        totp_env: env::var("SHNAS_TOTP_ENV").ok().filter(|v| !v.is_empty()),
        token_env: env::var("SHNAS_SYNC_TOKEN_ENV")
            .ok()
            .filter(|v| !v.is_empty()),
        scope: "home".into(),
        remote_path: String::new(),
        local: PathBuf::new(),
        direction: "two-way".into(),
        delete: false,
        dry_run: false,
        insecure: false,
        once: false,
        interval: 0,
        bandwidth_kbps: 0,
        pause: false,
        resume: false,
        status: false,
        includes: Vec::new(),
        ignores: Vec::new(),
    };
    let mut index = 0usize;
    while index < args.len() {
        let raw = &args[index];
        if raw == "-h" || raw == "--help" {
            print_help();
            return Ok(None);
        }
        if let Some(value) = option_value(&args, &mut index, raw, "--server")? {
            parsed.server = value;
        } else if let Some(value) = option_value(&args, &mut index, raw, "--username")? {
            parsed.username = value;
        } else if raw == "--password" || raw.starts_with("--password=") {
            bail!("--password is forbidden; use SHNAS_PASSWORD or --password-env NAME");
        } else if let Some(value) = option_value(&args, &mut index, raw, "--password-env")? {
            if !valid_env_name(&value) {
                bail!("invalid --password-env")
            };
            parsed.password_env = Some(value);
        } else if raw == "--totp" || raw.starts_with("--totp=") {
            bail!("--totp is forbidden; use SHNAS_TOTP or --totp-env NAME");
        } else if let Some(value) = option_value(&args, &mut index, raw, "--totp-env")? {
            if !valid_env_name(&value) {
                bail!("invalid --totp-env")
            };
            parsed.totp_env = Some(value);
        } else if raw == "--token" || raw.starts_with("--token=") {
            bail!("--token is forbidden; use SHNAS_SYNC_TOKEN or --token-env NAME");
        } else if let Some(value) = option_value(&args, &mut index, raw, "--token-env")? {
            if !valid_env_name(&value) {
                bail!("invalid --token-env")
            };
            parsed.token_env = Some(value);
        } else if let Some(value) = option_value(&args, &mut index, raw, "--scope")? {
            parsed.scope = value;
        } else if let Some(value) = option_value(&args, &mut index, raw, "--remote-path")? {
            parsed.remote_path = value;
        } else if let Some(value) = option_value(&args, &mut index, raw, "--local")? {
            parsed.local = PathBuf::from(value);
        } else if let Some(value) = option_value(&args, &mut index, raw, "--direction")? {
            if !matches!(value.as_str(), "pull" | "push" | "two-way") {
                bail!("invalid --direction: {value}");
            }
            parsed.direction = value;
        } else if let Some(value) = option_value(&args, &mut index, raw, "--include")? {
            parsed.includes.push(normalize_rule(&value)?);
        } else if let Some(value) = option_value(&args, &mut index, raw, "--ignore")? {
            parsed.ignores.push(normalize_rule(&value)?);
        } else if let Some(value) = option_value(&args, &mut index, raw, "--interval")? {
            parsed.interval = value.parse().map_err(|_| anyhow!("invalid --interval"))?;
        } else if let Some(value) = option_value(&args, &mut index, raw, "--bandwidth-kbps")? {
            parsed.bandwidth_kbps = value
                .parse()
                .map_err(|_| anyhow!("invalid --bandwidth-kbps"))?;
        } else {
            match raw.as_str() {
                "--delete" => parsed.delete = true,
                "--dry-run" => parsed.dry_run = true,
                "--insecure" => parsed.insecure = true,
                "--once" => parsed.once = true,
                "--pause" => parsed.pause = true,
                "--resume" => parsed.resume = true,
                "--status" => parsed.status = true,
                _ => bail!("unrecognized argument: {raw}"),
            }
        }
        index += 1;
    }
    let control_count = parsed.pause as u8 + parsed.resume as u8 + parsed.status as u8;
    if control_count > 1 {
        bail!("only one of --pause, --resume, --status may be used")
    }
    if parsed.local.as_os_str().is_empty() {
        bail!("the following arguments are required: --local");
    }
    if control_count == 0 && parsed.server.is_empty() {
        bail!("--server or SHNAS_SERVER is required");
    }
    if parsed.interval > 0 && parsed.interval < 10 {
        bail!("--interval must be at least 10 seconds");
    }
    if parsed.includes.len() > 64 || parsed.ignores.len() > 64 {
        bail!("too many sync rules")
    }
    for (label, name) in [
        ("--password-env", parsed.password_env.as_deref()),
        ("--totp-env", parsed.totp_env.as_deref()),
        ("--token-env", parsed.token_env.as_deref()),
    ] {
        if let Some(name) = name {
            if !valid_env_name(name) {
                bail!("invalid {label}")
            }
        }
    }
    Ok(Some(parsed))
}

fn prompt(label: &str) -> Result<String> {
    eprint!("{label}");
    io::stderr().flush()?;
    let mut value = String::new();
    io::stdin().read_line(&mut value)?;
    Ok(value.trim().to_owned())
}

async fn run_inner(args: Vec<String>,injected_token:Option<String>) -> Result<()> {
    let Some(mut args) = parse_args(args)? else {
        return Ok(());
    };
    let local_root = args
        .local
        .canonicalize()
        .with_context(|| format!("local folder does not exist: {}", args.local.display()))?;
    if !local_root.is_dir() {
        bail!("local folder does not exist: {}", args.local.display())
    }
    let state_dir = ensure_state_dir(&local_root)?;
    let pause_path = state_dir.join(PAUSE_NAME);
    if args.pause {
        set_paused(&pause_path)?;
        println!("sync paused");
        return Ok(());
    }
    if args.resume {
        clear_paused(&pause_path)?;
        println!("sync resumed");
        return Ok(());
    }
    if args.status {
        println!(
            "{}",
            serde_json::to_string_pretty(&sync_status_value(&local_root, &state_dir)?)?
        );
        return Ok(());
    }
    while load_paused(&pause_path)? {
        if args.interval == 0 || args.once {
            println!("sync paused");
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(args.interval.min(5).max(1))).await;
    }
    let bearer_token = if let Some(token)=injected_token{Some(token)}else if let Some(name) = args.token_env.as_deref() {
        Some(required_secret_env(name, "sync token")?)
    } else {
        match env::var("SHNAS_SYNC_TOKEN") {
            Ok(v) if !v.is_empty() => Some(v),
            Ok(_) => bail!("SHNAS_SYNC_TOKEN is empty"),
            Err(env::VarError::NotPresent) => None,
            Err(env::VarError::NotUnicode(_)) => bail!("SHNAS_SYNC_TOKEN is not valid Unicode"),
        }
    };
    if bearer_token.as_ref().is_some_and(|v| {
        !v.starts_with("st1.") || v.len() > 256 || v.chars().any(char::is_whitespace)
    }) {
        bail!("invalid sync token")
    }
    if bearer_token.is_none() && args.username.is_empty() {
        args.username = prompt("shNAS username: ")?;
    }
    let password = if bearer_token.is_some() {
        String::new()
    } else if let Some(name) = args.password_env.as_deref() {
        required_secret_env(name, "password")?
    } else {
        required_secret_env("SHNAS_PASSWORD", "password").context(
            "set SHNAS_SYNC_TOKEN, SHNAS_PASSWORD, or use a secret environment reference",
        )?
    };
    let totp = if bearer_token.is_some() {
        String::new()
    } else if let Some(name) = args.totp_env.as_deref() {
        required_secret_env(name, "TOTP")?
    } else {
        match env::var("SHNAS_TOTP") {
            Ok(v) => v,
            Err(env::VarError::NotPresent) => String::new(),
            Err(env::VarError::NotUnicode(_)) => bail!("SHNAS_TOTP is not valid Unicode"),
        }
    };
    let scope = if args.scope.starts_with("team:") {
        args.scope.clone()
    } else {
        normalize_remote_path(&args.scope)?
    };
    if bearer_token.is_some() && scope != "home" {
        bail!("sync tokens are limited to --scope home")
    }
    let remote_root = normalize_remote_path(&args.remote_path)?;
    let identity_path = state_dir.join(IDENTITY_NAME);
    let mut identity = ensure_pair_identity(&identity_path, &args.server, &scope, &remote_root)?;
    let queue_path = state_dir.join(QUEUE_NAME);
    let mut attempts = load_retry(&queue_path, &args.server, &scope, &remote_root)?
        .map(|v| v.attempts)
        .unwrap_or(0);
    loop {
        if load_paused(&pause_path)? {
            if args.interval == 0 || args.once {
                println!("sync paused");
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(args.interval.min(5).max(1))).await;
            continue;
        }
        if let Some(state) = load_retry(&queue_path, &args.server, &scope, &remote_root)? {
            if state.retryable && state.next_retry > now_epoch() {
                let delay = (state.next_retry - now_epoch()) as u64;
                if args.interval == 0 || args.once {
                    return Err(anyhow!("sync retry queued for {delay}s"));
                }
                tokio::time::sleep(Duration::from_secs(delay.min(300))).await;
            }
        }
        let mut client = ShnasClient::new(
            &args.server,
            args.username.clone(),
            password.clone(),
            bearer_token.clone(),
            args.insecure,
            args.bandwidth_kbps,
        )?;
        client.bind_persisted_device(identity.device_id.as_deref());
        client.bind_pair_upload_state(&identity.pair_id, state_dir.join(UPLOAD_STATE_NAME));
        let result = async {
            if bearer_token.is_none() {
                client.login(&totp).await?;
                if let Some(device) = client.learned_device_id() {
                    if identity.device_id.as_deref() != Some(device.as_str()) {
                        identity.device_id = Some(device);
                        save_pair_identity(&identity_path, &identity)?;
                    }
                }
            }
            run_sync(
                &mut client,
                &local_root,
                &scope,
                &args.direction,
                args.delete,
                args.dry_run,
                &remote_root,
                &args.includes,
                &args.ignores,
            )
            .await
        }
        .await;
        match result {
            Ok(()) => {
                attempts = 0;
                clear_retry(&queue_path)?;
            }
            Err(error) => {
                attempts = attempts.saturating_add(1).min(1000);
                let retryable = retryable_error(&error);
                let shift = attempts.min(6);
                let delay = if retryable {
                    (5u64.saturating_mul(1u64 << shift)).min(300)
                } else {
                    0
                };
                let state = RetryState {
                    version: 1,
                    server: args.server.clone(),
                    scope: scope.clone(),
                    remote_root: remote_root.clone(),
                    attempts,
                    next_retry: now_epoch() + delay as i64,
                    retryable,
                    last_error: clean_error(&error),
                };
                save_retry(&queue_path, &state)?;
                if !retryable || args.interval == 0 || args.once {
                    return Err(error);
                }
                tokio::time::sleep(Duration::from_secs(delay)).await;
                continue;
            }
        }
        if args.interval == 0 || args.once {
            break;
        }
        tokio::time::sleep(Duration::from_secs(args.interval)).await;
    }
    Ok(())
}

pub async fn run(args: Vec<String>) -> Result<()> {
    run_inner(args,None).await
}

pub async fn run_with_token(args:Vec<String>,token:Option<String>)->Result<()>{run_inner(args,token).await}

pub fn credential_target_from_args(args:Vec<String>)->Result<Option<CredentialTarget>>{
    let Some(parsed)=parse_args(args)? else{return Ok(None)};if parsed.pause||parsed.resume||parsed.status||parsed.server.is_empty(){return Ok(None)};credential_target(&parsed.local,&parsed.server,&parsed.scope,&parsed.remote_path).map(Some)
}

#[cfg(test)]
mod state_file_tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    #[test]
    fn private_state_files_reject_symlink_and_hardlink_substitution() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let dir = ensure_state_dir(root).unwrap();
        let cursor = dir.join(CURSOR_NAME);
        let queue = dir.join(QUEUE_NAME);
        let manifest = dir.join(MANIFEST_NAME);
        save_cursor(&cursor, "https://nas.example", "home", "", 7).unwrap();
        save_retry(
            &queue,
            &RetryState {
                version: 1,
                server: "https://nas.example".into(),
                scope: "home".into(),
                remote_root: String::new(),
                attempts: 1,
                next_retry: 1,
                retryable: true,
                last_error: "x".into(),
            },
        )
        .unwrap();
        save_manifest(&manifest, &BTreeMap::new()).unwrap();
        #[cfg(unix)]
        {
            let dm = fs::symlink_metadata(&dir).unwrap();
            assert_eq!(dm.mode() & 0o777, 0o700);
            for p in [&cursor, &queue, &manifest] {
                let m = fs::symlink_metadata(p).unwrap();
                assert_eq!(m.mode() & 0o777, 0o600);
                assert_eq!(m.nlink(), 1);
                assert_eq!(m.uid(), unsafe { libc::geteuid() });
            }
        }
        let victim = root.join("victim");
        fs::write(&victim, b"do-not-follow").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&victim, fs::Permissions::from_mode(0o600)).unwrap();
        fs::remove_file(&cursor).unwrap();
        #[cfg(unix)]
        symlink(&victim, &cursor).unwrap();
        #[cfg(unix)]
        {
            assert!(load_cursor(&cursor, "https://nas.example", "home", "").is_err());
            assert!(save_cursor(&cursor, "https://nas.example", "home", "", 8).is_err());
            assert_eq!(fs::read(&victim).unwrap(), b"do-not-follow");
            fs::remove_file(&cursor).unwrap();
            fs::hard_link(&victim, &cursor).unwrap();
            assert!(load_cursor(&cursor, "https://nas.example", "home", "").is_err());
            assert!(save_cursor(&cursor, "https://nas.example", "home", "", 8).is_err());
            assert_eq!(fs::read(&victim).unwrap(), b"do-not-follow");
        }
    }

    #[test]
    fn state_directory_and_size_bounds_fail_closed() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let external = t.path().join("external");
        fs::create_dir(&external).unwrap();
        let dir = sync_state_dir(root);
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(&external, &dir).unwrap();
            assert!(ensure_state_dir(root).is_err());
            fs::remove_file(&dir).unwrap();
        }
        let dir = ensure_state_dir(root).unwrap();
        let queue = dir.join(QUEUE_NAME);
        let mut f = File::options()
            .write(true)
            .create_new(true)
            .open(&queue)
            .unwrap();
        f.write_all(&vec![b'x'; MAX_QUEUE_BYTES as usize + 1])
            .unwrap();
        drop(f);
        #[cfg(unix)]
        fs::set_permissions(&queue, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(load_retry(&queue, "x", "home", "").is_err());
    }

    #[test]
    fn pause_state_is_private_durable_and_reported_by_status() {
        let t = tempfile::tempdir().unwrap();
        let dir = ensure_state_dir(t.path()).unwrap();
        let path = dir.join(PAUSE_NAME);
        assert!(!load_paused(&path).unwrap());
        set_paused(&path).unwrap();
        assert!(load_paused(&path).unwrap());
        let status = sync_status_value(t.path(), &dir).unwrap();
        assert_eq!(status["paused"], true);
        #[cfg(unix)]
        {
            let m = fs::symlink_metadata(&path).unwrap();
            assert_eq!(m.mode() & 0o777, 0o600);
            assert_eq!(m.nlink(), 1);
        }
        clear_paused(&path).unwrap();
        assert!(!load_paused(&path).unwrap());
        assert!(!path.exists());
    }

    #[test]
    fn resumable_upload_state_is_private_and_idempotency_key_is_stable() {
        let t = tempfile::tempdir().unwrap();
        let dir = ensure_state_dir(t.path()).unwrap();
        let path = dir.join(UPLOAD_STATE_NAME);
        let local = LocalInfo {
            size: 8 * 1024 * 1024,
            mtime_ns: 123456789,
        };
        let key = upload_idempotency_key("pair-1", "https://nas.example", "docs/a.bin", local);
        assert_eq!(
            key,
            upload_idempotency_key("pair-1", "https://nas.example", "docs/a.bin", local)
        );
        assert_ne!(
            key,
            upload_idempotency_key("pair-1", "https://nas.example", "docs/b.bin", local)
        );
        let state = UploadResumeState {
            version: 1,
            server: "https://nas.example".into(),
            scope: "home".into(),
            remote_name: "docs/a.bin".into(),
            local_size: local.size,
            local_mtime_ns: local.mtime_ns,
            idempotency_key: key,
            upload_id: "upload-session-1".into(),
        };
        save_upload_state(&path, &state).unwrap();
        assert_eq!(load_upload_state(&path).unwrap(), Some(state));
        #[cfg(unix)]
        {
            let m = fs::symlink_metadata(&path).unwrap();
            assert_eq!(m.mode() & 0o777, 0o600);
            assert_eq!(m.nlink(), 1);
        }
        clear_upload_state(&path).unwrap();
        assert!(load_upload_state(&path).unwrap().is_none());
    }

    #[test]
    fn folder_pair_identity_is_stable_private_and_rejects_rebind() {
        let t = tempfile::tempdir().unwrap();
        let dir = ensure_state_dir(t.path()).unwrap();
        let path = dir.join(IDENTITY_NAME);
        let first = ensure_pair_identity(&path, "https://nas.example/", "home", "docs").unwrap();
        let mut second =
            ensure_pair_identity(&path, "https://nas.example", "home", "docs").unwrap();
        assert_eq!(first, second);
        assert_eq!(first.kind, IDENTITY_KIND);
        assert!(Uuid::parse_str(&first.pair_id).is_ok());
        assert!(first.device_id.is_none());
        let device = "device-trust-id-1234567890".to_owned();
        second.device_id = Some(device.clone());
        save_pair_identity(&path, &second).unwrap();
        let persisted = ensure_pair_identity(&path, "https://nas.example", "home", "docs").unwrap();
        assert_eq!(persisted.device_id.as_deref(), Some(device.as_str()));
        assert_eq!(persisted.pair_id, first.pair_id);
        assert_eq!(
            ensure_pair_identity(&path, "https://other.example", "home", "docs")
                .unwrap_err()
                .to_string(),
            "sync-folder-pair-mismatch"
        );
        assert_eq!(
            ensure_pair_identity(&path, "https://nas.example", "home", "other")
                .unwrap_err()
                .to_string(),
            "sync-folder-pair-mismatch"
        );
        assert_eq!(
            ensure_pair_identity(&path, "https://nas.example", "team:1", "docs")
                .unwrap_err()
                .to_string(),
            "sync-folder-pair-mismatch"
        );
        #[cfg(unix)]
        {
            let m = fs::symlink_metadata(&path).unwrap();
            assert_eq!(m.mode() & 0o777, 0o600);
            assert_eq!(m.nlink(), 1);
            assert_eq!(m.uid(), unsafe { libc::geteuid() });
        }
        let bad = tempfile::tempdir().unwrap();
        let bad_dir = ensure_state_dir(bad.path()).unwrap();
        let bad_path = bad_dir.join(IDENTITY_NAME);
        let mut bad_identity =
            ensure_pair_identity(&bad_path, "https://nas.example", "home", "").unwrap();
        bad_identity.device_id = Some("bad device id".into());
        save_pair_identity(&bad_path, &bad_identity).unwrap();
        assert_eq!(
            ensure_pair_identity(&bad_path, "https://nas.example", "home", "")
                .unwrap_err()
                .to_string(),
            "invalid sync folder identity"
        );
    }

    #[test]
    fn persisted_device_cookie_is_reused_and_server_device_is_learned() {
        let device = "device-trust-id-1234567890";
        let mut client = ShnasClient::new(
            "https://nas.example",
            "user".into(),
            "password".into(),
            None,
            false,
            0,
        )
        .unwrap();
        client.bind_persisted_device(Some(device));
        assert_eq!(
            client.cookies.get("nas_device_id").map(String::as_str),
            Some(device)
        );
        client.cookies.insert(
            "nas_device_0123456789abcdef0123456789abcdef".into(),
            "server-device-id-0987654321".into(),
        );
        assert_eq!(
            client.learned_device_id().as_deref(),
            Some("server-device-id-0987654321")
        );
        client.bind_persisted_device(Some("bad device id"));
        assert_eq!(
            client.cookies.get("nas_device_id").map(String::as_str),
            Some(device)
        );
    }
}

#[cfg(test)]
mod credential_args_tests {
    use super::*;
    fn base(extra: &[&str]) -> Vec<String> {
        let mut v = vec![
            "--server".into(),
            "https://nas.example".into(),
            "--local".into(),
            "/tmp".into(),
        ];
        v.extend(extra.iter().map(|s| s.to_string()));
        v
    }
    #[test]
    fn plaintext_secret_argv_is_rejected() {
        assert!(
            parse_args(base(&["--password", "secret"]))
                .unwrap_err()
                .to_string()
                .contains("--password is forbidden")
        );
        assert!(
            parse_args(base(&["--password=secret"]))
                .unwrap_err()
                .to_string()
                .contains("--password is forbidden")
        );
        assert!(
            parse_args(base(&["--totp", "123456"]))
                .unwrap_err()
                .to_string()
                .contains("--totp is forbidden")
        );
        assert!(
            parse_args(base(&["--token", "st1.secret"]))
                .unwrap_err()
                .to_string()
                .contains("--token is forbidden")
        );
        assert!(
            parse_args(base(&["--token=st1.secret"]))
                .unwrap_err()
                .to_string()
                .contains("--token is forbidden")
        );
    }
    #[test]
    fn secret_env_references_are_validated() {
        let parsed = parse_args(base(&[
            "--password-env",
            "SHNAS_TEST_PASSWORD",
            "--totp-env",
            "SHNAS_TEST_TOTP",
            "--token-env",
            "SHNAS_TEST_TOKEN",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(parsed.password_env.as_deref(), Some("SHNAS_TEST_PASSWORD"));
        assert_eq!(parsed.totp_env.as_deref(), Some("SHNAS_TEST_TOTP"));
        assert_eq!(parsed.token_env.as_deref(), Some("SHNAS_TEST_TOKEN"));
        assert!(parse_args(base(&["--password-env", "BAD-NAME"])).is_err());
        assert!(parse_args(base(&["--totp-env", "9BAD"])).is_err());
        assert!(parse_args(base(&["--token-env", "BAD-NAME"])).is_err());
    }
    #[test]
    fn bandwidth_limit_argument_uses_kilobits_per_second() {
        let parsed = parse_args(base(&["--bandwidth-kbps", "800"]))
            .unwrap()
            .unwrap();
        assert_eq!(parsed.bandwidth_kbps, 800);
        assert_eq!(bandwidth_bytes_per_second(parsed.bandwidth_kbps), 100_000);
        assert_eq!(bandwidth_bytes_per_second(0), 0);
        assert!(parse_args(base(&["--bandwidth-kbps", "nope"])).is_err());
    }
    #[test]
    fn local_control_flags_do_not_require_server_or_credentials() {
        let paused = parse_args(vec!["--local".into(), "/tmp".into(), "--pause".into()])
            .unwrap()
            .unwrap();
        assert!(paused.pause);
        assert!(paused.server.is_empty());
        let resumed = parse_args(vec!["--local".into(), "/tmp".into(), "--resume".into()])
            .unwrap()
            .unwrap();
        assert!(resumed.resume);
        let status = parse_args(vec!["--local".into(), "/tmp".into(), "--status".into()])
            .unwrap()
            .unwrap();
        assert!(status.status);
        assert!(
            parse_args(vec![
                "--local".into(),
                "/tmp".into(),
                "--pause".into(),
                "--resume".into()
            ])
            .is_err()
        );
    }
}

#[cfg(test)]
mod path_compatibility_tests {
    use super::*;
    #[test]
    fn windows_name_rules_are_fail_closed() {
        for path in [
            "CON",
            "con.txt",
            "dir/NUL.log",
            "LPT9.doc",
            "bad:name.txt",
            "trailing.",
            "trailing ",
            "bad?.txt",
        ] {
            assert!(
                validate_windows_path_set([path]).is_err(),
                "must reject {path}"
            );
        }
        assert!(
            validate_windows_path_set([".env", "normal.txt", "dir/COM10.txt", "auxiliary.txt"])
                .is_ok()
        );
        assert_eq!(
            validate_windows_path_set(["A/file.txt", "a/FILE.txt"])
                .unwrap_err()
                .to_string(),
            "sync-windows-case-collision"
        );
    }
    #[test]
    fn client_state_directory_is_reserved_from_remote_content() {
        assert!(client_state_path_collision(
            ".shnas-sync-state/manifest.json"
        ));
        assert!(!client_state_path_collision(
            "folder/.shnas-sync-state/user.txt"
        ));
    }
}

#[cfg(test)]
mod retry_and_rename_tests {
    use super::*;

    #[test]
    fn retry_queue_is_bound_to_server_scope_root_and_classifies_transient_failures() {
        let t = tempfile::tempdir().unwrap();
        let dir = ensure_state_dir(t.path()).unwrap();
        let queue = dir.join(QUEUE_NAME);
        let state = RetryState {
            version: 1,
            server: "https://nas.example".into(),
            scope: "home".into(),
            remote_root: "docs".into(),
            attempts: 3,
            next_retry: 123,
            retryable: true,
            last_error: "network error: offline".into(),
        };
        save_retry(&queue, &state).unwrap();
        let loaded = load_retry(&queue, "https://nas.example", "home", "docs")
            .unwrap()
            .unwrap();
        assert_eq!(loaded.attempts, 3);
        assert!(loaded.retryable);
        assert!(
            load_retry(&queue, "https://other.example", "home", "docs")
                .unwrap()
                .is_none()
        );
        assert!(
            load_retry(&queue, "https://nas.example", "home", "other")
                .unwrap()
                .is_none()
        );
        assert!(retryable_error(&anyhow!("network error: connection reset")));
        assert!(!retryable_error(&anyhow!("sync-revision-conflict")));
        clear_retry(&queue).unwrap();
        assert!(
            load_retry(&queue, "https://nas.example", "home", "docs")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn local_rename_detection_preserves_stable_remote_identity_and_fails_ambiguous_match_closed() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let new_path = root.join("renamed.txt");
        fs::write(&new_path, b"payload").unwrap();
        let state = local_state(&new_path).unwrap();
        let mut local = BTreeMap::new();
        local.insert("renamed.txt".into(), new_path);
        let record = FileRecord {
            local_size: Some(state.size),
            local_mtime_ns: Some(state.mtime_ns),
            remote_size: Some(state.size),
            remote_modified: Some(10),
            remote_file_id: Some("stable-id".into()),
            remote_revision: Some(7),
            remote_etag: Some("etag".into()),
        };
        let mut previous = BTreeMap::new();
        previous.insert("old.txt".into(), record.clone());
        let mut remote = BTreeMap::new();
        remote.insert(
            "old.txt".into(),
            RemoteInfo {
                size: state.size,
                modified: 10,
                file_id: Some("stable-id".into()),
                revision: Some(7),
                etag: Some("etag".into()),
            },
        );
        let renames = detect_local_renames(&previous, &local, &remote).unwrap();
        assert_eq!(
            renames,
            vec![LocalRename {
                old_path: "old.txt".into(),
                new_path: "renamed.txt".into(),
                file_id: "stable-id".into(),
                revision: 7
            }]
        );

        previous.insert(
            "other.txt".into(),
            FileRecord {
                remote_file_id: Some("other-id".into()),
                remote_revision: Some(9),
                ..record
            },
        );
        remote.insert(
            "other.txt".into(),
            RemoteInfo {
                size: state.size,
                modified: 10,
                file_id: Some("other-id".into()),
                revision: Some(9),
                etag: Some("etag2".into()),
            },
        );
        assert!(
            detect_local_renames(&previous, &local, &remote)
                .unwrap()
                .is_empty()
        );
    }
}
