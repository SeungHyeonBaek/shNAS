use crate::perf;
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use hmac::{Hmac, Mac};
use once_cell::sync::Lazy;
use rusqlite::{Connection, OpenFlags, backup::Backup};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{CString, OsStr},
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        io::{AsRawFd, FromRawFd},
    },
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use walkdir::WalkDir;

pub const FORMAT_VERSION: i64 = 3;
pub const CHUNK_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_CHUNK_BYTES: usize = 32 * 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackupProgress {
    pub phase: &'static str,
    pub files_done: u64,
    pub files_total: Option<u64>,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
}
const MAX_CHUNK_OBJECT_BYTES: usize = ((MAX_CHUNK_BYTES + 2) / 3) * 4 + 4096;
const MAX_MANIFEST_OBJECT_BYTES: usize = 32 * 1024 * 1024;
const MAX_MANIFEST_PLAINTEXT_BYTES: usize = ((MAX_MANIFEST_OBJECT_BYTES - 4096) / 4) * 3;
const MAX_SPARSE_EXTENTS: usize = 65_536;
const TAG_BYTES: usize = 16;
const RCLONE_BATCH_MAX_BYTES: usize = 512 * 1024 * 1024;
const RCLONE_BATCH_MAX_FILES: usize = 32;
static RCLONE_PROCESS_GATE: Lazy<tokio::sync::Mutex<Option<Instant>>> = Lazy::new(|| tokio::sync::Mutex::new(None));
fn parse_rclone_min_interval(raw: Option<&str>) -> Result<Duration> {
    let value = raw.unwrap_or("2000");
    let ms = value.parse::<u64>().map_err(|_| anyhow::anyhow!("invalid-rclone-min-interval"))?;
    if !(250..=30_000).contains(&ms) {
        bail!("invalid-rclone-min-interval")
    }
    Ok(Duration::from_millis(ms))
}
fn rclone_min_interval() -> Result<Duration> {
    match std::env::var("NAS_RCLONE_MIN_INTERVAL_MS") {
        Ok(value) => parse_rclone_min_interval(Some(&value)),
        Err(std::env::VarError::NotPresent) => parse_rclone_min_interval(None),
        Err(_) => bail!("invalid-rclone-min-interval"),
    }
}

fn ascii_string(value: &str, out: &mut String) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if (c as u32) <= 0x7f => out.push(c),
            c if (c as u32) <= 0xffff => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => {
                let n = (c as u32) - 0x10000;
                let hi = 0xd800 + (n >> 10);
                let lo = 0xdc00 + (n & 0x3ff);
                out.push_str(&format!("\\u{hi:04x}\\u{lo:04x}"));
            }
        }
    }
    out.push('"')
}
fn canonical_into(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
        Value::Number(v) => out.push_str(&v.to_string()),
        Value::String(v) => ascii_string(v, out),
        Value::Array(values) => {
            out.push('[');
            for (i, v) in values.iter().enumerate() {
                if i > 0 {
                    out.push(',')
                }
                canonical_into(v, out)
            }
            out.push(']')
        }
        Value::Object(map) => {
            out.push('{');
            let mut keys = map.keys().collect::<Vec<_>>();
            keys.sort();
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',')
                }
                ascii_string(k, out);
                out.push(':');
                canonical_into(&map[k], out)
            }
            out.push('}')
        }
    }
}
pub fn canonical(value: &Value) -> Vec<u8> {
    let mut out = String::new();
    canonical_into(value, &mut out);
    out.into_bytes()
}
fn consume_manifest_budget(budget: &mut usize, value: &Value) -> Result<()> {
    *budget = budget.checked_add(canonical(value).len() + 1).context("backup-manifest-too-large")?;
    if *budget > MAX_MANIFEST_PLAINTEXT_BYTES {
        bail!("backup-manifest-too-large")
    }
    Ok(())
}
fn b64(bytes: &[u8]) -> String {
    B64.encode(bytes)
}
fn unb64(value: &Value) -> Result<Vec<u8>> {
    let s = value.as_str().context("invalid-backup-encoding")?;
    B64.decode(s).map_err(|_| anyhow::anyhow!("invalid-backup-encoding"))
}
fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn hmac_key(key: &[u8], digest: &str) -> Result<[u8; 32]> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key)?;
    mac.update(b"shnas-backup-v1\0");
    mac.update(digest.as_bytes());
    Ok(mac.finalize().into_bytes().into())
}
fn key(keyring: &BTreeMap<i64, Vec<u8>>, version: i64) -> Result<[u8; 32]> {
    let value = keyring.get(&version).context("unknown-or-invalid-backup-key")?;
    if value.len() != 32 {
        bail!("unknown-or-invalid-backup-key")
    };
    let mut out = [0u8; 32];
    out.copy_from_slice(value);
    Ok(out)
}
fn encrypt(key: &[u8; 32], plain: &[u8], aad: &[u8]) -> Result<([u8; 12], Vec<u8>, [u8; 16])> {
    let nonce = rand::random::<[u8; 12]>();
    let cipher = Aes256Gcm::new_from_slice(key)?;
    let mut combined = cipher
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: plain, aad })
        .map_err(|_| anyhow::anyhow!("backup-encryption-failed"))?;
    if combined.len() < TAG_BYTES {
        bail!("backup-encryption-failed")
    };
    let tag_bytes = combined.split_off(combined.len() - TAG_BYTES);
    let mut tag = [0u8; 16];
    tag.copy_from_slice(&tag_bytes);
    Ok((nonce, combined, tag))
}
fn decrypt(key: &[u8; 32], nonce: &[u8], ciphertext: &[u8], tag: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    if nonce.len() != 12 || tag.len() != 16 {
        bail!("backup-authentication-failed")
    };
    let cipher = Aes256Gcm::new_from_slice(key)?;
    let mut combined = ciphertext.to_vec();
    combined.extend_from_slice(tag);
    cipher
        .decrypt(Nonce::from_slice(nonce), Payload { msg: &combined, aad })
        .map_err(|_| anyhow::anyhow!("backup-authentication-failed"))
}
fn manifest_aad(format: i64, snapshot: &str, repository: Option<&str>) -> Vec<u8> {
    if format >= 3 {
        canonical(&json!({"v":format,"snapshot":snapshot,"type":"manifest","repository":repository}))
    } else {
        canonical(&json!({"v":format,"snapshot":snapshot,"type":"manifest"}))
    }
}
fn chunk_aad(format: i64, generation: Option<&str>, digest: &str, repository: Option<&str>) -> Vec<u8> {
    if format >= 3 {
        canonical(
            &json!({"v":format,"type":"chunk","generation":generation.unwrap_or_default(),"hash":digest,"repository":repository}),
        )
    } else if format >= 2 {
        canonical(&json!({"v":format,"type":"chunk","generation":generation.unwrap_or_default(),"hash":digest}))
    } else {
        canonical(&json!({"v":format,"type":"chunk","hash":digest}))
    }
}
async fn verify_chunk_object(
    target: &BackupTarget,
    name: &str,
    format: i64,
    generation: Option<&str>,
    digest: &str,
    repository: Option<&str>,
    kek: &[u8],
    expected_size: usize,
) -> Result<()> {
    let raw = match target.get(name, MAX_CHUNK_OBJECT_BYTES).await {
        Ok(raw) => raw,
        Err(error) if error.to_string() == "backup-object-missing" => bail!("backup-chunk-missing"),
        Err(error) => return Err(error),
    };
    let envelope: Value = serde_json::from_slice(&raw).map_err(|_| anyhow::anyhow!("backup-chunk-corrupt"))?;
    let chunk_key = hmac_key(kek, digest)?;
    let aad = chunk_aad(format, generation, digest, repository);
    let plain = decrypt(&chunk_key, &unb64(&envelope["n"])?, &unb64(&envelope["c"])?, &unb64(&envelope["t"])?, &aad)?;
    if plain.len() != expected_size || sha(&plain) != digest {
        bail!("backup-content-hash-mismatch")
    }
    Ok(())
}

#[derive(Clone)]
enum TargetKind {
    Local { root: PathBuf, dir: Arc<File> },
    Https(url::Url),
    Rclone { remote: String, root: String, config: PathBuf, bin: PathBuf },
}
#[derive(Clone)]
pub struct BackupTarget {
    kind: TargetKind,
    client: reqwest::Client,
}
impl BackupTarget {
    fn valid_secret_env(reference: &str) -> bool {
        let mut bytes = reference.bytes();
        matches!(bytes.next(), Some(b'A'..=b'Z') | Some(b'_'))
            && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
            && reference.len() <= 128
    }
    fn optional_env(name: &str, error: &str) -> Result<Option<String>> {
        match std::env::var(name) {
            Ok(value) => Ok(Some(value)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            Err(_) => bail!("{error}"),
        }
    }
    fn http_timeouts(connect: Option<&str>, overall: Option<&str>) -> Result<(u64, u64)> {
        let connect = connect
            .map(|value| value.parse::<u64>().map_err(|_| anyhow::anyhow!("invalid-backup-http-timeout")))
            .transpose()?
            .unwrap_or(10);
        let overall = overall
            .map(|value| value.parse::<u64>().map_err(|_| anyhow::anyhow!("invalid-backup-http-timeout")))
            .transpose()?
            .unwrap_or(120);
        if !(1..=30).contains(&connect) || !(10..=240).contains(&overall) || connect > overall {
            bail!("invalid-backup-http-timeout")
        }
        Ok((connect, overall))
    }
    fn http_client_with_options(bearer: Option<&str>, connect: u64, overall: u64) -> Result<reqwest::Client> {
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(connect))
            .timeout(Duration::from_secs(overall));
        if let Some(secret) = bearer {
            if secret.is_empty() || secret.len() > 4096 || secret.bytes().any(|byte| byte <= 0x20 || byte >= 0x7f) {
                bail!("invalid-backup-http-secret")
            }
            let mut value = reqwest::header::HeaderValue::from_str(&format!("Bearer {secret}"))
                .map_err(|_| anyhow::anyhow!("invalid-backup-http-secret"))?;
            value.set_sensitive(true);
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(reqwest::header::AUTHORIZATION, value);
            builder = builder.default_headers(headers);
        }
        Ok(builder.build()?)
    }
    fn http_client_with_bearer(bearer: Option<&str>) -> Result<reqwest::Client> {
        Self::http_client_with_options(bearer, 10, 120)
    }
    fn validate_bearer_origin(target: &url::Url, origin: &str) -> Result<()> {
        let expected = url::Url::parse(origin).map_err(|_| anyhow::anyhow!("invalid-backup-http-auth-origin"))?;
        if !expected.username().is_empty()
            || expected.password().is_some()
            || expected.query().is_some()
            || expected.fragment().is_some()
            || expected.path() != "/"
            || expected.scheme() != target.scheme()
            || expected.host_str() != target.host_str()
            || expected.port_or_known_default() != target.port_or_known_default()
        {
            bail!("backup-http-auth-origin-mismatch")
        }
        Ok(())
    }
    fn http_client_for(target: &url::Url) -> Result<reqwest::Client> {
        let reference = Self::optional_env("NAS_BACKUP_HTTP_BEARER_ENV", "invalid-backup-http-secret-ref")?;
        let bearer = match reference.as_deref() {
            Some(reference) if !reference.is_empty() => {
                if !Self::valid_secret_env(reference) {
                    bail!("invalid-backup-http-secret-ref")
                }
                let origin = Self::optional_env("NAS_BACKUP_HTTP_BEARER_ORIGIN", "invalid-backup-http-auth-origin")?
                    .filter(|value| !value.is_empty())
                    .context("backup-http-auth-origin-unavailable")?;
                Self::validate_bearer_origin(target, &origin)?;
                Some(std::env::var(reference).context("backup-http-secret-unavailable")?)
            }
            _ => None,
        };
        let connect = Self::optional_env("NAS_BACKUP_HTTP_CONNECT_TIMEOUT_SECONDS", "invalid-backup-http-timeout")?;
        let overall = Self::optional_env("NAS_BACKUP_HTTP_TIMEOUT_SECONDS", "invalid-backup-http-timeout")?;
        let (connect, overall) = Self::http_timeouts(connect.as_deref(), overall.as_deref())?;
        Self::http_client_with_options(bearer.as_deref(), connect, overall)
    }
    fn network_kind(u: url::Url) -> Result<TargetKind> {
        if u.host_str().is_none()
            || !u.username().is_empty()
            || u.password().is_some()
            || u.query().is_some()
            || u.fragment().is_some()
        {
            bail!("invalid-backup-target")
        }
        Ok(TargetKind::Https(u))
    }
    fn local_url_kind(u: url::Url) -> Result<TargetKind> {
        if u.host_str().is_some()
            || !u.username().is_empty()
            || u.password().is_some()
            || u.query().is_some()
            || u.fragment().is_some()
        {
            bail!("invalid-backup-target")
        }
        Self::local_kind(PathBuf::from(u.path()))
    }
    fn local_kind(root: PathBuf) -> Result<TargetKind> {
        if !root.is_absolute()
            || root
                .components()
                .any(|component| matches!(component, Component::CurDir | Component::ParentDir | Component::Prefix(_)))
        {
            bail!("backup-local-target-must-be-normalized-absolute")
        }
        crate::backup_connections::require_disk(&root)?;
        fs::create_dir_all(&root)?;
        let root = fs::canonicalize(&root)?;
        let raw = CString::new(root.as_os_str().as_bytes())?;
        let fd = unsafe {
            libc::open(raw.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        };
        if fd < 0 {
            bail!("unsafe-local-backup-target")
        }
        Ok(TargetKind::Local { root, dir: Arc::new(unsafe { File::from_raw_fd(fd) }) })
    }
    fn rclone_kind(location: &str) -> Result<TargetKind> {
        let raw = location.strip_prefix("rclone://").context("invalid-backup-target")?;
        let (remote, raw_root) = raw.split_once('/').unwrap_or((raw, ""));
        if remote.is_empty()
            || remote.len() > 64
            || !remote.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            bail!("invalid-backup-target")
        }
        let root = percent_encoding::percent_decode_str(raw_root.trim_matches('/'))
            .decode_utf8()
            .map_err(|_| anyhow::anyhow!("invalid-backup-target"))?
            .to_string();
        if root.len() > 512
            || Path::new(&root).components().any(|c| {
                matches!(c, Component::CurDir | Component::ParentDir | Component::Prefix(_) | Component::RootDir)
            })
        {
            bail!("invalid-backup-target")
        }
        let config = crate::backup_connections::config_for(remote).unwrap_or_else(|| {
            PathBuf::from(std::env::var("NAS_RCLONE_CONFIG").unwrap_or_else(|_| "/run/shnas-rclone/rclone.conf".into()))
        });
        let bin = PathBuf::from(std::env::var("NAS_RCLONE_BIN").unwrap_or_else(|_| "/usr/bin/rclone".into()));
        Ok(TargetKind::Rclone { remote: remote.to_owned(), root, config, bin })
    }
    pub fn new(location: &str) -> Result<Self> {
        let kind = if location.starts_with("rclone://") {
            Self::rclone_kind(location)?
        } else {
            let parsed = url::Url::parse(location);
            match parsed {
                Ok(u) if u.scheme() == "https" => Self::network_kind(u)?,
                Ok(u) if cfg!(test) && u.scheme() == "http" => Self::network_kind(u)?,
                Ok(u) if matches!(u.scheme(), "file" | "disk") => Self::local_url_kind(u)?,
                Ok(_) => bail!("backup-target-must-be-local-https-or-rclone"),
                Err(_) if location.contains("://") => bail!("invalid-backup-target"),
                Err(_) => Self::local_kind(PathBuf::from(location))?,
            }
        };
        let client = match &kind {
            TargetKind::Https(url) => Self::http_client_for(url)?,
            TargetKind::Local { .. } | TargetKind::Rclone { .. } => Self::http_client_with_bearer(None)?,
        };
        Ok(Self { kind, client })
    }
    fn local_root(&self) -> Option<&Path> {
        match &self.kind {
            TargetKind::Local { root, .. } => Some(root.as_path()),
            TargetKind::Https(_) | TargetKind::Rclone { .. } => None,
        }
    }
    fn rclone_object(remote: &str, root: &str, name: &str) -> Result<String> {
        let path = Path::new(name);
        if name.is_empty() || path.is_absolute() || path.components().any(|c| !matches!(c, Component::Normal(_))) {
            bail!("invalid-backup-object")
        }
        let mut joined = root.trim_matches('/').to_owned();
        if !joined.is_empty() {
            joined.push('/')
        }
        joined.push_str(name);
        Ok(format!("{remote}:{joined}"))
    }
    fn rclone_root(remote: &str, root: &str) -> String {
        let root = root.trim_matches('/');
        if root.is_empty() { format!("{remote}:") } else { format!("{remote}:{root}") }
    }
    fn is_rclone(&self) -> bool {
        matches!(self.kind, TargetKind::Rclone { .. })
    }
    async fn rclone_run(bin: &Path, config: &Path, args: &[String]) -> Result<std::process::Output> {
        Self::rclone_spawn(bin, config, args, true).await
    }
    /// One attempt without the provider-error shortcut, so a person waiting for a connection
    /// test gets the specific reason quickly.
    pub(crate) async fn rclone_run_once(bin: &Path, config: &Path, args: &[String]) -> Result<std::process::Output> {
        Self::rclone_spawn(bin, config, args, false).await
    }
    async fn rclone_spawn(bin: &Path, config: &Path, args: &[String], scheduled: bool) -> Result<std::process::Output> {
        rclone_preflight(bin, config)?;
        let interval = rclone_min_interval()?;
        let mut gate = RCLONE_PROCESS_GATE.lock().await;
        if let Some(last) = *gate {
            if let Some(wait) = interval.checked_sub(last.elapsed()) {
                tokio::time::sleep(wait).await
            }
        }
        perf::process_spawn();
        let seconds = std::env::var("NAS_RCLONE_PROCESS_TIMEOUT_SECONDS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(600)
            .clamp(30, 3600);
        let mut command = tokio::process::Command::new(bin);
        command
            .arg("--config")
            .arg(config)
            .arg("--retries")
            .arg(if scheduled { "2" } else { "1" })
            .arg("--low-level-retries")
            .arg(if scheduled { "3" } else { "1" })
            .arg("--contimeout")
            .arg("15s")
            .arg("--timeout")
            .arg("2m")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let result = tokio::time::timeout(Duration::from_secs(seconds), command.output()).await;
        *gate = Some(Instant::now());
        drop(gate);
        crate::backup_connections::keep_owner(config);
        let output = match result {
            Ok(Ok(output)) => output,
            Ok(Err(_)) => bail!("backup-target-unavailable"),
            Err(_) => {
                eprintln!("backup.rclone failure=timeout");
                bail!("backup-target-timeout")
            }
        };
        if scheduled && !output.status.success() {
            if let Some(code) = rclone_failure_code(&output.stderr) {
                // Never put remote URLs, tokens, file names or raw stderr in logs.
                eprintln!("backup.rclone failure={code} exit={:?}", output.status.code());
                bail!("{code}")
            }
        }
        Ok(output)
    }

    fn local_parent(root: &File, name: &str, create: bool) -> Result<Option<(File, CString)>> {
        let path = Path::new(name);
        if name.is_empty() || path.is_absolute() || path.components().any(|c| !matches!(c, Component::Normal(_))) {
            bail!("invalid-backup-object")
        }
        let mut parts = path
            .components()
            .map(|c| match c {
                Component::Normal(v) => Ok(v),
                _ => bail!("invalid-backup-object"),
            })
            .collect::<Result<Vec<_>>>()?;
        let leaf = parts.pop().context("invalid-backup-object")?;
        let mut dir = root.try_clone()?;
        for part in parts {
            let part = CString::new(part.as_bytes())?;
            let mut next = unsafe {
                libc::openat(
                    dir.as_raw_fd(),
                    part.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if next < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::NotFound && create {
                    let made = unsafe { libc::mkdirat(dir.as_raw_fd(), part.as_ptr(), 0o700) };
                    if made != 0 {
                        let mkdir_error = io::Error::last_os_error();
                        if mkdir_error.kind() != io::ErrorKind::AlreadyExists {
                            return Err(mkdir_error.into());
                        }
                    } else {
                        dir.sync_all()?
                    }
                    next = unsafe {
                        libc::openat(
                            dir.as_raw_fd(),
                            part.as_ptr(),
                            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                        )
                    };
                    if next < 0 {
                        bail!("unsafe-local-backup-target")
                    }
                } else if error.kind() == io::ErrorKind::NotFound {
                    return Ok(None);
                } else {
                    bail!("unsafe-local-backup-target")
                }
            }
            dir = unsafe { File::from_raw_fd(next) };
        }
        Ok(Some((dir, CString::new(leaf.as_bytes())?)))
    }
    fn local_regular(parent: &File, leaf: &CString) -> Result<bool> {
        let mut stat = unsafe { std::mem::zeroed::<libc::stat>() };
        let rc = unsafe { libc::fstatat(parent.as_raw_fd(), leaf.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW) };
        if rc != 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::NotFound {
                return Ok(false);
            }
            return Err(error.into());
        }
        if stat.st_mode & libc::S_IFMT != libc::S_IFREG || stat.st_nlink != 1 {
            bail!("unsafe-local-backup-target")
        }
        Ok(true)
    }
    fn remote_url(base: &url::Url, name: &str) -> Result<url::Url> {
        let mut u = base.clone();
        let mut path = u.path().trim_end_matches('/').to_owned();
        for part in name.split('/') {
            if part.is_empty() || matches!(part, "." | "..") {
                bail!("invalid-backup-object")
            };
            path.push('/');
            path.push_str(
                &percent_encoding::utf8_percent_encode(part, percent_encoding::NON_ALPHANUMERIC)
                    .to_string()
                    .replace("%2D", "-")
                    .replace("%2E", ".")
                    .replace("%5F", "_")
                    .replace("%7E", "~"),
            );
        }
        u.set_path(&path);
        Ok(u)
    }
    pub async fn exists(&self, name: &str) -> Result<bool> {
        match &self.kind {
            TargetKind::Local { dir, .. } => {
                let Some((parent, leaf)) = Self::local_parent(dir, name, false)? else { return Ok(false) };
                Self::local_regular(&parent, &leaf)
            }
            TargetKind::Https(base) => {
                let r = self
                    .client
                    .head(Self::remote_url(base, name)?)
                    .send()
                    .await
                    .map_err(|_| anyhow::anyhow!("backup-target-unavailable"))?;
                if r.status() == reqwest::StatusCode::NOT_FOUND {
                    Ok(false)
                } else if r.status().is_success() {
                    Ok(true)
                } else {
                    bail!("backup-target-unavailable")
                }
            }
            TargetKind::Rclone { remote, root, config, bin } => {
                let object = Self::rclone_object(remote, root, name)?;
                let out = Self::rclone_run(bin, config, &["size".into(), object, "--json".into()]).await?;
                if out.status.success() {
                    Ok(true)
                } else if out.status.code() == Some(3) {
                    Ok(false)
                } else {
                    bail!("backup-target-unavailable")
                }
            }
        }
    }
    pub async fn put_if_absent(&self, name: &str, payload: &[u8]) -> Result<bool> {
        match &self.kind {
            TargetKind::Local { dir, .. } => {
                let Some((parent, leaf)) = Self::local_parent(dir, name, true)? else {
                    bail!("unsafe-local-backup-target")
                };
                if Self::local_regular(&parent, &leaf)? {
                    return Ok(false);
                }
                let temp = CString::new(format!(".shnas-{}.new", uuid::Uuid::new_v4().simple()))?;
                let fd = unsafe {
                    libc::openat(
                        parent.as_raw_fd(),
                        temp.as_ptr(),
                        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                        0o600,
                    )
                };
                if fd < 0 {
                    return Err(io::Error::last_os_error().into());
                }
                let result = (|| -> Result<bool> {
                    let mut file = unsafe { File::from_raw_fd(fd) };
                    file.write_all(payload)?;
                    file.sync_all()?;
                    let renamed = unsafe {
                        libc::syscall(
                            libc::SYS_renameat2,
                            parent.as_raw_fd(),
                            temp.as_ptr(),
                            parent.as_raw_fd(),
                            leaf.as_ptr(),
                            libc::RENAME_NOREPLACE,
                        )
                    };
                    if renamed == 0 {
                        parent.sync_all()?;
                        return Ok(true);
                    }
                    let error = io::Error::last_os_error();
                    if error.kind() == io::ErrorKind::AlreadyExists {
                        let _ = Self::local_regular(&parent, &leaf)?;
                        Ok(false)
                    } else {
                        Err(error.into())
                    }
                })();
                let _ = unsafe { libc::unlinkat(parent.as_raw_fd(), temp.as_ptr(), 0) };
                result
            }
            TargetKind::Https(base) => {
                if self.exists(name).await? {
                    return Ok(false);
                }
                let r = self
                    .client
                    .put(Self::remote_url(base, name)?)
                    .header("if-none-match", "*")
                    .body(payload.to_vec())
                    .send()
                    .await
                    .map_err(|_| anyhow::anyhow!("backup-target-unavailable"))?;
                if r.status().is_success() {
                    Ok(true)
                } else if matches!(r.status().as_u16(), 409 | 412) {
                    Ok(false)
                } else {
                    bail!("backup-target-unavailable")
                }
            }
            TargetKind::Rclone { remote, root, config, bin } => {
                if self.exists(name).await? {
                    return Ok(false);
                }
                let object = Self::rclone_object(remote, root, name)?;
                let mut tmp = tempfile::NamedTempFile::new()?;
                tmp.write_all(payload)?;
                tmp.as_file().sync_all()?;
                let out = Self::rclone_run(
                    bin,
                    config,
                    &[
                        "copyto".into(),
                        tmp.path().to_string_lossy().into_owned(),
                        object,
                        "--immutable".into(),
                        "--no-traverse".into(),
                    ],
                )
                .await?;
                if out.status.success() {
                    Ok(true)
                } else if self.exists(name).await? {
                    Ok(false)
                } else {
                    bail!("backup-target-unavailable")
                }
            }
        }
    }
    async fn put_content_addressed(&self, name: &str, payload: &[u8]) -> Result<bool> {
        match &self.kind {
            TargetKind::Rclone { remote, root, config, bin } => {
                let object = Self::rclone_object(remote, root, name)?;
                let mut tmp = tempfile::NamedTempFile::new()?;
                tmp.write_all(payload)?;
                tmp.as_file().sync_all()?;
                let out = Self::rclone_run(
                    bin,
                    config,
                    &["copyto".into(), tmp.path().to_string_lossy().into_owned(), object, "--no-traverse".into()],
                )
                .await?;
                if !out.status.success() {
                    bail!("backup-target-unavailable")
                }
                Ok(true)
            }
            TargetKind::Local { .. } | TargetKind::Https(_) => self.put_if_absent(name, payload).await,
        }
    }
    async fn put_content_addressed_tree(&self, local_root: &Path) -> Result<()> {
        match &self.kind {
            TargetKind::Rclone { remote, root, config, bin } => {
                let out = Self::rclone_run(
                    bin,
                    config,
                    &[
                        "copy".into(),
                        local_root.to_string_lossy().into_owned(),
                        Self::rclone_root(remote, root),
                        "--no-traverse".into(),
                        "--no-check-dest".into(),
                        "--transfers".into(),
                        "4".into(),
                        "--checkers".into(),
                        "4".into(),
                    ],
                )
                .await?;
                if !out.status.success() {
                    bail!("backup-target-unavailable")
                }
                Ok(())
            }
            TargetKind::Local { .. } | TargetKind::Https(_) => bail!("backup-batch-target-unsupported"),
        }
    }
    /// Names and change times of what lies directly in one folder of the location; nothing if
    /// there is no such folder.
    pub async fn names(&self, folder: &str) -> Result<Vec<(String, i64)>> {
        match &self.kind {
            TargetKind::Local { root, .. } => {
                let path = root.join(safe_restore_path(folder)?);
                let entries = match fs::read_dir(&path) {
                    Ok(entries) => entries,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
                    Err(_) => bail!("backup-target-unavailable"),
                };
                let mut found = Vec::new();
                for entry in entries {
                    let entry = entry?;
                    let meta = fs::symlink_metadata(entry.path())?;
                    if meta.file_type().is_symlink() {
                        continue;
                    }
                    if let Some(name) = entry.file_name().to_str() {
                        found.push((name.to_owned(), meta.mtime()));
                    }
                }
                Ok(found)
            }
            TargetKind::Rclone { remote, root, config, bin } => {
                let out = Self::rclone_run(
                    bin,
                    config,
                    &["lsjson".into(), Self::rclone_object(remote, root, folder)?, "--no-mimetype".into()],
                )
                .await?;
                if !out.status.success() {
                    if String::from_utf8_lossy(&out.stderr).to_ascii_lowercase().contains("directory not found") {
                        return Ok(Vec::new());
                    }
                    bail!(rclone_failure_code(&out.stderr).unwrap_or("backup-target-unavailable"))
                }
                let rows: Vec<Value> =
                    serde_json::from_slice(&out.stdout).map_err(|_| anyhow::anyhow!("backup-target-unavailable"))?;
                Ok(rows
                    .iter()
                    .filter_map(|row| {
                        Some((
                            row["Name"].as_str()?.to_owned(),
                            chrono::DateTime::parse_from_rfc3339(row["ModTime"].as_str()?)
                                .map(|time| time.timestamp())
                                .unwrap_or(0),
                        ))
                    })
                    .collect())
            }
            TargetKind::Https(_) => bail!("backup-target-cannot-be-listed"),
        }
    }
    pub async fn get(&self, name: &str, limit: usize) -> Result<Vec<u8>> {
        let data = match &self.kind {
            TargetKind::Local { dir, .. } => {
                let Some((parent, leaf)) = Self::local_parent(dir, name, false)? else {
                    bail!("backup-object-missing")
                };
                let fd = unsafe {
                    libc::openat(parent.as_raw_fd(), leaf.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                };
                if fd < 0 {
                    let error = io::Error::last_os_error();
                    if error.kind() == io::ErrorKind::NotFound {
                        bail!("backup-object-missing")
                    }
                    if matches!(error.raw_os_error(), Some(libc::ELOOP) | Some(libc::ENOTDIR)) {
                        bail!("unsafe-local-backup-target")
                    }
                    bail!("backup-target-unavailable")
                }
                let f = unsafe { File::from_raw_fd(fd) };
                let meta = f.metadata()?;
                if !meta.is_file() || meta.nlink() != 1 {
                    bail!("unsafe-local-backup-target")
                }
                let mut buf = Vec::new();
                f.take((limit + 1) as u64).read_to_end(&mut buf)?;
                buf
            }
            TargetKind::Https(base) => {
                let mut r = self
                    .client
                    .get(Self::remote_url(base, name)?)
                    .send()
                    .await
                    .map_err(|_| anyhow::anyhow!("backup-target-unavailable"))?;
                if r.status() == reqwest::StatusCode::NOT_FOUND {
                    bail!("backup-object-missing")
                }
                if !r.status().is_success() {
                    bail!("backup-target-unavailable")
                };
                if r.content_length().is_some_and(|length| length > limit as u64) {
                    bail!("backup-object-too-large")
                }
                let mut buf = Vec::with_capacity(r.content_length().unwrap_or(0).min(limit as u64) as usize);
                while let Some(chunk) = r.chunk().await.map_err(|_| anyhow::anyhow!("backup-target-unavailable"))? {
                    if chunk.len() > limit.saturating_sub(buf.len()) {
                        bail!("backup-object-too-large")
                    }
                    buf.extend_from_slice(&chunk)
                }
                buf
            }
            TargetKind::Rclone { remote, root, config, bin } => {
                let object = Self::rclone_object(remote, root, name)?;
                let out = Self::rclone_run(
                    bin,
                    config,
                    &["cat".into(), object, "--count".into(), limit.saturating_add(1).to_string()],
                )
                .await?;
                if !out.status.success() {
                    if out.status.code() == Some(3) {
                        bail!("backup-object-missing")
                    }
                    bail!("backup-target-unavailable")
                }
                out.stdout
            }
        };
        if data.len() > limit {
            bail!("backup-object-too-large")
        };
        Ok(data)
    }
    pub async fn delete(&self, name: &str) -> Result<bool> {
        match &self.kind {
            TargetKind::Local { dir, .. } => {
                let Some((parent, leaf)) = Self::local_parent(dir, name, false)? else { return Ok(false) };
                if !Self::local_regular(&parent, &leaf)? {
                    return Ok(false);
                }
                let rc = unsafe { libc::unlinkat(parent.as_raw_fd(), leaf.as_ptr(), 0) };
                if rc == 0 {
                    parent.sync_all()?;
                    Ok(true)
                } else {
                    let error = io::Error::last_os_error();
                    if error.kind() == io::ErrorKind::NotFound { Ok(false) } else { Err(error.into()) }
                }
            }
            TargetKind::Https(base) => {
                let response = self
                    .client
                    .delete(Self::remote_url(base, name)?)
                    .send()
                    .await
                    .map_err(|_| anyhow::anyhow!("backup-target-unavailable"))?;
                if response.status() == reqwest::StatusCode::NOT_FOUND {
                    Ok(false)
                } else if response.status().is_success() {
                    Ok(true)
                } else {
                    bail!("backup-target-unavailable")
                }
            }
            TargetKind::Rclone { remote, root, config, bin } => {
                if !self.exists(name).await? {
                    return Ok(false);
                }
                let object = Self::rclone_object(remote, root, name)?;
                let out = Self::rclone_run(bin, config, &["deletefile".into(), object]).await?;
                if out.status.success() {
                    Ok(true)
                } else if out.status.code() == Some(3) {
                    Ok(false)
                } else {
                    bail!("backup-target-unavailable")
                }
            }
        }
    }
}
// A missing binary and a missing configuration are different operator problems: one is a
// packaging fault that only a new image fixes, the other needs credentials that only the
// owner can supply. Reporting both as `backup-rclone-unavailable` meant 96 consecutive
// failures in production said nothing about which half was wrong, so they are named
// separately now. The distinction lands in `backup_runs.detail`, which is where an
// operator actually looks.
pub(crate) fn rclone_failure_code(stderr: &[u8]) -> Option<&'static str> {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if text.contains("invalid_grant")
        || text.contains("couldn't fetch token")
        || text.contains("token has been expired")
        || text.contains("token expired")
    {
        Some("backup-target-authentication-required")
    } else if text.contains("storagequotaexceeded") || text.contains("quota exceeded") || text.contains("no space left")
    {
        Some("backup-target-quota-exceeded")
    } else if text.contains("permission denied")
        || text.contains("insufficientpermissions")
        || text.contains("access denied")
    {
        Some("backup-target-forbidden")
    } else if text.contains("i/o timeout")
        || text.contains("context deadline exceeded")
        || text.contains("connection timed out")
    {
        Some("backup-target-timeout")
    } else {
        None
    }
}

fn rclone_preflight(bin: &Path, config: &Path) -> Result<()> {
    if !bin.is_file() {
        bail!("backup-rclone-binary-missing")
    }
    if !config.is_file() {
        bail!("backup-rclone-config-missing")
    }
    Ok(())
}

fn rclone_runtime() -> (PathBuf, PathBuf) {
    (
        PathBuf::from(std::env::var("NAS_RCLONE_BIN").unwrap_or_else(|_| "/usr/bin/rclone".into())),
        PathBuf::from(std::env::var("NAS_RCLONE_CONFIG").unwrap_or_else(|_| "/run/shnas-rclone/rclone.conf".into())),
    )
}
fn rclone_name(value: &str) -> Result<&str> {
    if value.is_empty()
        || value.len() > 64
        || !value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        bail!("invalid-rclone-remote-name")
    }
    Ok(value)
}
async fn rclone_simple_at(bin: &Path, config: &Path, args: &[String]) -> Result<std::process::Output> {
    BackupTarget::rclone_run(bin, config, args).await
}
// `listremotes --long` exposes only name/type/description, and also works with
// distro rclone versions that predate `config redacted`. Never read or return
// the unredacted config to obtain a backend name.
async fn rclone_catalog_at(bin: &Path, config: &Path) -> Result<Vec<Value>> {
    let output = rclone_simple_at(bin, config, &["listremotes".into(), "--long".into()]).await?;
    if !output.status.success() {
        bail!("backup-rclone-unavailable")
    }
    let text = String::from_utf8(output.stdout).map_err(|_| anyhow::anyhow!("backup-rclone-invalid-output"))?;
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next().and_then(|v| v.strip_suffix(':')) else { continue };
        if rclone_name(name).is_err() || !seen.insert(name.to_owned()) {
            continue;
        }
        let kind = fields.next().unwrap_or("unknown");
        if !kind.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) {
            bail!("backup-rclone-invalid-output")
        }
        let category = match kind {
            "drive" => "google_drive",
            "sftp" | "smb" | "webdav" => "nas",
            "s3" => "object",
            "local" => "local",
            "alias" => "alias",
            _ => "other",
        };
        rows.push(json!({"name":name,"backend":kind,"category":category,"target":format!("rclone://{name}/shNAS-Backups"),"ready":true}));
    }
    rows.sort_by(|a, b| {
        let rank = |v: &Value| match v["category"].as_str().unwrap_or("") {
            "google_drive" => 0,
            "nas" => 1,
            "object" => 2,
            "local" => 3,
            "alias" => 4,
            _ => 5,
        };
        rank(a).cmp(&rank(b)).then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
    });
    Ok(rows)
}
pub async fn rclone_catalog() -> Result<Vec<Value>> {
    let (bin, config) = rclone_runtime();
    if !bin.is_file() || !config.is_file() {
        return Ok(Vec::new());
    }
    rclone_catalog_at(&bin, &config).await
}
pub async fn rclone_probe(location: &str) -> Result<Value> {
    if let Some(path) = crate::backup_connections::is_disk_target(location) {
        crate::backup_connections::require_disk(&path)?;
        return Ok(json!({"ok":true,"kind":"disk"}));
    }
    let target = BackupTarget::new(location)?;
    match &target.kind {
        TargetKind::Rclone { remote, root, config, bin } => {
            let requested = if root.is_empty() { format!("{remote}:") } else { format!("{remote}:{root}") };
            let mut out =
                BackupTarget::rclone_run(bin, config, &["lsf".into(), requested, "--max-depth".into(), "1".into()])
                    .await?;
            if !out.status.success() && out.status.code() == Some(3) {
                out = BackupTarget::rclone_run(
                    bin,
                    config,
                    &["lsf".into(), format!("{remote}:"), "--max-depth".into(), "1".into()],
                )
                .await?
            }
            if !out.status.success() {
                bail!("backup-target-unavailable")
            }
            Ok(json!({"ok":true,"kind":"rclone","remote":remote}))
        }
        TargetKind::Local { root, .. } => Ok(json!({"ok":true,"kind":"local","root":root})),
        TargetKind::Https(_) => Ok(json!({"ok":true,"kind":"https"})),
    }
}

fn fsync_dir(path: &Path) -> Result<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}
fn set_owner(path: &Path, uid: u32, gid: u32) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        bail!("invalid-restore-candidate")
    }
    if meta.uid() == uid && meta.gid() == gid {
        return Ok(());
    }
    let raw = CString::new(path.as_os_str().as_bytes())?;
    if unsafe { libc::chown(raw.as_ptr(), uid, gid) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
fn set_mtime(path: &Path, seconds: i64, nanos: i64) -> Result<()> {
    if !(0..1_000_000_000).contains(&nanos) {
        bail!("invalid-backup-manifest")
    }
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        bail!("invalid-restore-candidate")
    }
    let raw = CString::new(path.as_os_str().as_bytes())?;
    let times = [
        libc::timespec { tv_sec: 0, tv_nsec: libc::UTIME_OMIT as _ },
        libc::timespec { tv_sec: seconds as _, tv_nsec: nanos as _ },
    ];
    if unsafe { libc::utimensat(libc::AT_FDCWD, raw.as_ptr(), times.as_ptr(), libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
fn fsync_tree(root: &Path) -> Result<()> {
    let mut dirs = Vec::new();
    for e in WalkDir::new(root).follow_links(false) {
        let e = e?;
        if e.file_type().is_symlink() {
            bail!("invalid-restore-candidate")
        };
        if e.file_type().is_file() {
            File::open(e.path())?.sync_all()?
        } else if e.file_type().is_dir() {
            dirs.push(e.path().to_path_buf())
        }
    }
    dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for d in dirs {
        fsync_dir(&d)?
    }
    Ok(())
}
fn stable_file_metadata(before: &fs::Metadata, after: &fs::Metadata) -> bool {
    before.dev() == after.dev()
        && before.ino() == after.ino()
        && before.len() == after.len()
        && before.mode() == after.mode()
        && before.uid() == after.uid()
        && before.gid() == after.gid()
        && before.mtime() == after.mtime()
        && before.mtime_nsec() == after.mtime_nsec()
        && before.ctime() == after.ctime()
        && before.ctime_nsec() == after.ctime_nsec()
}
#[derive(Clone, Debug)]
struct SourceIdentity {
    dev: u64,
    ino: u64,
    len: u64,
    ctime_sec: i64,
    ctime_nsec: i64,
}
fn source_identity(meta: &fs::Metadata) -> SourceIdentity {
    SourceIdentity {
        dev: meta.dev(),
        ino: meta.ino(),
        len: meta.len(),
        ctime_sec: meta.ctime(),
        ctime_nsec: meta.ctime_nsec(),
    }
}
fn verify_source_snapshot(
    path: &Path,
    is_dir: bool,
    identity: &SourceIdentity,
    mode: u32,
    uid: u32,
    gid: u32,
    mtime_sec: i64,
    mtime_nsec: i64,
    xattrs: &[(Vec<u8>, Vec<u8>)],
) -> Result<()> {
    let meta = fs::symlink_metadata(path).map_err(|_| anyhow::anyhow!("backup-source-changed"))?;
    if meta.file_type().is_symlink()
        || meta.is_dir() != is_dir
        || meta.dev() != identity.dev
        || meta.ino() != identity.ino
        || meta.len() != identity.len
        || meta.ctime() != identity.ctime_sec
        || meta.ctime_nsec() != identity.ctime_nsec
        || (meta.mode() & 0o7777) != mode
        || meta.uid() != uid
        || meta.gid() != gid
        || meta.mtime() != mtime_sec
        || meta.mtime_nsec() != mtime_nsec
    {
        bail!("backup-source-changed")
    }
    if source_xattrs(path, &meta, is_dir)? != xattrs {
        bail!("backup-source-changed")
    }
    Ok(())
}
fn verify_system_root_snapshot(
    path: &Path,
    identity: &SourceIdentity,
    mode: u32,
    uid: u32,
    gid: u32,
    xattrs: &[(Vec<u8>, Vec<u8>)],
) -> Result<()> {
    let meta = fs::symlink_metadata(path).map_err(|_| anyhow::anyhow!("backup-source-changed"))?;
    if meta.file_type().is_symlink()
        || !meta.is_dir()
        || meta.dev() != identity.dev
        || meta.ino() != identity.ino
        || meta.len() != identity.len
        || (meta.mode() & 0o7777) != mode
        || meta.uid() != uid
        || meta.gid() != gid
    {
        bail!("backup-source-changed")
    }
    if source_xattrs(path, &meta, true)? != xattrs {
        bail!("backup-source-changed")
    }
    Ok(())
}
const MAX_MANAGED_XATTR_BYTES: usize = 64 * 1024;
const MAX_MANAGED_XATTR_COUNT: usize = 128;
fn managed_xattr_name(name: &[u8], is_dir: bool) -> bool {
    name.starts_with(b"user.") || name == b"system.posix_acl_access" || (is_dir && name == b"system.posix_acl_default")
}
fn read_managed_xattrs(file: &File, is_dir: bool) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let fd = file.as_raw_fd();
    let size = unsafe { libc::flistxattr(fd, std::ptr::null_mut(), 0) };
    if size < 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EOPNOTSUPP) {
            return Ok(Vec::new());
        }
        return Err(error.into());
    }
    let size = usize::try_from(size)?;
    if size > MAX_MANAGED_XATTR_BYTES {
        bail!("backup-xattr-too-large")
    }
    let mut names = vec![0u8; size];
    if size > 0 {
        let read = unsafe { libc::flistxattr(fd, names.as_mut_ptr().cast(), names.len()) };
        if read < 0 {
            return Err(io::Error::last_os_error().into());
        }
        names.truncate(usize::try_from(read)?)
    }
    let mut out = Vec::new();
    let mut total = 0usize;
    for name in names.split(|b| *b == 0).filter(|name| !name.is_empty()) {
        if !managed_xattr_name(name, is_dir) {
            continue;
        }
        if out.len() >= MAX_MANAGED_XATTR_COUNT {
            bail!("backup-xattr-too-large")
        }
        let cname = CString::new(name)?;
        let value_size = unsafe { libc::fgetxattr(fd, cname.as_ptr(), std::ptr::null_mut(), 0) };
        if value_size < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ENODATA) {
                bail!("backup-source-changed")
            }
            return Err(error.into());
        }
        let value_size = usize::try_from(value_size)?;
        total =
            total.checked_add(name.len()).and_then(|v| v.checked_add(value_size)).context("backup-xattr-too-large")?;
        if total > MAX_MANAGED_XATTR_BYTES {
            bail!("backup-xattr-too-large")
        }
        let mut value = vec![0u8; value_size];
        if value_size > 0 {
            let read = unsafe { libc::fgetxattr(fd, cname.as_ptr(), value.as_mut_ptr().cast(), value.len()) };
            if read < 0 {
                return Err(io::Error::last_os_error().into());
            }
            value.truncate(usize::try_from(read)?)
        }
        out.push((name.to_vec(), value));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}
fn source_xattrs(path: &Path, expected: &fs::Metadata, is_dir: bool) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | if is_dir { libc::O_DIRECTORY } else { 0 })
        .open(path)
        .map_err(|_| anyhow::anyhow!("backup-source-changed"))?;
    let before = file.metadata()?;
    if before.dev() != expected.dev() || before.ino() != expected.ino() || before.is_dir() != is_dir {
        bail!("backup-source-changed")
    }
    let xattrs = read_managed_xattrs(&file, is_dir)?;
    let after = file.metadata()?;
    if !stable_file_metadata(&before, &after) {
        bail!("backup-source-changed")
    }
    Ok(xattrs)
}
fn xattrs_value(xattrs: &[(Vec<u8>, Vec<u8>)]) -> Value {
    Value::Array(
        xattrs.iter().map(|(name, value)| json!({"name":B64.encode(name),"value":B64.encode(value)})).collect(),
    )
}
fn decode_xattrs(value: &Value, is_dir: bool) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let array = value.as_array().context("invalid-backup-manifest")?;
    if array.len() > MAX_MANAGED_XATTR_COUNT {
        bail!("invalid-backup-manifest")
    }
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut total = 0usize;
    for entry in array {
        let object = entry.as_object().context("invalid-backup-manifest")?;
        if object.len() != 2 {
            bail!("invalid-backup-manifest")
        }
        let name = B64
            .decode(object.get("name").and_then(Value::as_str).context("invalid-backup-manifest")?)
            .map_err(|_| anyhow::anyhow!("invalid-backup-manifest"))?;
        let data = B64
            .decode(object.get("value").and_then(Value::as_str).context("invalid-backup-manifest")?)
            .map_err(|_| anyhow::anyhow!("invalid-backup-manifest"))?;
        if name.is_empty() || name.contains(&0) || !managed_xattr_name(&name, is_dir) || !seen.insert(name.clone()) {
            bail!("invalid-backup-manifest")
        }
        total =
            total.checked_add(name.len()).and_then(|v| v.checked_add(data.len())).context("invalid-backup-manifest")?;
        if total > MAX_MANAGED_XATTR_BYTES {
            bail!("invalid-backup-manifest")
        }
        out.push((name, data));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}
fn apply_managed_xattrs(path: &Path, is_dir: bool, value: &Value) -> Result<()> {
    let desired = decode_xattrs(value, is_dir)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | if is_dir { libc::O_DIRECTORY } else { 0 })
        .open(path)
        .map_err(|_| anyhow::anyhow!("invalid-restore-candidate"))?;
    let existing = read_managed_xattrs(&file, is_dir)?;
    let desired_names = desired.iter().map(|(name, _)| name.clone()).collect::<BTreeSet<_>>();
    for (name, _) in existing {
        if desired_names.contains(&name) {
            continue;
        }
        let cname = CString::new(name)?;
        let rc = unsafe { libc::fremovexattr(file.as_raw_fd(), cname.as_ptr()) };
        if rc != 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ENODATA) {
                return Err(error.into());
            }
        }
    }
    for (name, data) in desired {
        let cname = CString::new(name)?;
        if unsafe { libc::fsetxattr(file.as_raw_fd(), cname.as_ptr(), data.as_ptr().cast(), data.len(), 0) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
    }
    Ok(())
}
fn push_sparse_extent(extents: &mut Vec<(u64, u64)>, start: u64, end: u64) -> Result<()> {
    if extents.len() >= MAX_SPARSE_EXTENTS {
        bail!("backup-sparse-too-fragmented")
    }
    extents.push((start, end));
    Ok(())
}
fn sparse_extents(file: &File, len: u64) -> Result<Option<Vec<(u64, u64)>>> {
    if len == 0 {
        return Ok(Some(Vec::new()));
    }
    let _ = i64::try_from(len).map_err(|_| anyhow::anyhow!("backup-file-too-large"))?;
    let fd = file.as_raw_fd();
    let mut offset = 0u64;
    let mut extents = Vec::new();
    while offset < len {
        let data = unsafe { libc::lseek(fd, offset as libc::off_t, libc::SEEK_DATA) };
        if data < 0 {
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::EINVAL) => return Ok(None),
                Some(libc::ENXIO) => break,
                _ => return Err(error.into()),
            }
        }
        let data = u64::try_from(data)?;
        if data >= len {
            break;
        }
        let hole = unsafe { libc::lseek(fd, data as libc::off_t, libc::SEEK_HOLE) };
        let hole = if hole < 0 {
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::EINVAL) => return Ok(None),
                Some(libc::ENXIO) => len,
                _ => return Err(error.into()),
            }
        } else {
            u64::try_from(hole)?.min(len)
        };
        if hole <= data {
            bail!("invalid-sparse-file-layout")
        }
        push_sparse_extent(&mut extents, data, hole)?;
        offset = hole;
    }
    Ok(Some(extents))
}
fn copy_sparse_content(input: &mut File, output: &mut File, len: u64) -> Result<()> {
    match sparse_extents(input, len)? {
        Some(extents) => {
            for (start, end) in extents {
                input.seek(SeekFrom::Start(start))?;
                output.seek(SeekFrom::Start(start))?;
                let expected = end - start;
                let copied = io::copy(&mut Read::by_ref(input).take(expected), &mut *output)?;
                if copied != expected {
                    bail!("backup-source-changed")
                }
            }
            output.set_len(len)?
        }
        None => {
            input.seek(SeekFrom::Start(0))?;
            output.seek(SeekFrom::Start(0))?;
            let copied = io::copy(input, output)?;
            if copied != len {
                bail!("backup-source-changed")
            }
        }
    }
    Ok(())
}
fn staged_chunks(file: &mut File, logical_size: u64, chunk_size: usize) -> Result<Vec<Value>> {
    let extents = sparse_extents(file, logical_size)?
        .unwrap_or_else(|| if logical_size == 0 { Vec::new() } else { vec![(0, logical_size)] });
    let mut chunks = Vec::new();
    let mut metadata_bytes = 2usize;
    let mut buffer = vec![0u8; chunk_size];
    for (start, end) in extents {
        let mut offset = start;
        while offset < end {
            let want = usize::try_from((end - offset).min(chunk_size as u64))?;
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(&mut buffer[..want])?;
            let plain = &buffer[..want];
            let chunk = json!({"offset":offset,"hash":sha(plain),"size":want});
            metadata_bytes =
                metadata_bytes.checked_add(canonical(&chunk).len() + 1).context("backup-manifest-too-large")?;
            if metadata_bytes > MAX_MANIFEST_PLAINTEXT_BYTES {
                bail!("backup-manifest-too-large")
            }
            chunks.push(chunk);
            offset = offset.checked_add(want as u64).context("backup-size-overflow")?;
        }
    }
    Ok(chunks)
}
fn copy_regular_file(
    source: &Path,
    target: &Path,
    expected: &fs::Metadata,
) -> Result<(u32, u32, u32, i64, i64, Vec<(Vec<u8>, Vec<u8>)>, SourceIdentity, u64)> {
    let mut input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(source)
        .map_err(|_| anyhow::anyhow!("backup-source-changed"))?;
    let before = input.metadata()?;
    if !before.is_file() || before.dev() != expected.dev() || before.ino() != expected.ino() {
        bail!("backup-source-changed")
    }
    let xattrs = read_managed_xattrs(&input, false)?;
    let mut output = OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(target)?;
    let copy_result = copy_sparse_content(&mut input, &mut output, before.len());
    if let Err(error) = copy_result {
        drop(output);
        let _ = fs::remove_file(target);
        return Err(error);
    }
    output.sync_all()?;
    let copied_size = output.metadata()?.len();
    let after_xattrs = read_managed_xattrs(&input, false)?;
    let after = input.metadata()?;
    if !stable_file_metadata(&before, &after) || xattrs != after_xattrs || copied_size != before.len() {
        drop(output);
        let _ = fs::remove_file(target);
        bail!("backup-source-changed")
    }
    Ok((
        before.mode() & 0o7777,
        before.uid(),
        before.gid(),
        before.mtime(),
        before.mtime_nsec(),
        xattrs,
        source_identity(&before),
        copied_size,
    ))
}
fn inspect_regular_file(
    source: &Path,
    expected: &fs::Metadata,
) -> Result<(u32, u32, u32, i64, i64, Vec<(Vec<u8>, Vec<u8>)>, SourceIdentity, u64)> {
    let input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(source)
        .map_err(|_| anyhow::anyhow!("backup-source-changed"))?;
    let before = input.metadata()?;
    if !before.is_file() || before.dev() != expected.dev() || before.ino() != expected.ino() {
        bail!("backup-source-changed")
    }
    let xattrs = read_managed_xattrs(&input, false)?;
    let after_xattrs = read_managed_xattrs(&input, false)?;
    let after = input.metadata()?;
    if !stable_file_metadata(&before, &after) || xattrs != after_xattrs {
        bail!("backup-source-changed")
    }
    Ok((
        before.mode() & 0o7777,
        before.uid(),
        before.gid(),
        before.mtime(),
        before.mtime_nsec(),
        xattrs,
        source_identity(&before),
        before.len(),
    ))
}
fn copy_sqlite(
    source: &Path,
    target: &Path,
    expected: &fs::Metadata,
) -> Result<(u32, u32, u32, i64, i64, Vec<(Vec<u8>, Vec<u8>)>, SourceIdentity, u64)> {
    let identity = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(source)
        .map_err(|_| anyhow::anyhow!("backup-source-changed"))?;
    let before = identity.metadata()?;
    if !before.is_file() || before.dev() != expected.dev() || before.ino() != expected.ino() {
        bail!("backup-source-changed")
    }
    let xattrs = read_managed_xattrs(&identity, false)?;
    let src = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW)
        .map_err(|_| anyhow::anyhow!("backup-source-changed"))?;
    let mut dst = Connection::open(target)?;
    let backup = Backup::new(&src, &mut dst)?;
    backup.run_to_completion(5, Duration::from_millis(20), None)?;
    drop(backup);
    drop(dst);
    let copied = File::open(target)?;
    copied.sync_all()?;
    let copied_size = copied.metadata()?.len();
    let after_xattrs = read_managed_xattrs(&identity, false)?;
    let after = identity.metadata()?;
    if !after.is_file()
        || before.dev() != after.dev()
        || before.ino() != after.ino()
        || (before.mode() & 0o7777) != (after.mode() & 0o7777)
        || before.uid() != after.uid()
        || before.gid() != after.gid()
        || xattrs != after_xattrs
    {
        let _ = fs::remove_file(target);
        bail!("backup-source-changed")
    }
    Ok((
        before.mode() & 0o7777,
        before.uid(),
        before.gid(),
        before.mtime(),
        before.mtime_nsec(),
        xattrs,
        source_identity(&before),
        copied_size,
    ))
}
#[derive(Clone, Debug)]
struct SnapshotFile {
    path: String,
    copied: PathBuf,
    mode: u32,
    uid: u32,
    gid: u32,
    mtime_sec: i64,
    mtime_nsec: i64,
    xattrs: Vec<(Vec<u8>, Vec<u8>)>,
    source_identity: SourceIdentity,
    logical_size: u64,
    hardlink_to: Option<String>,
    staged: bool,
}
#[derive(Clone, Debug)]
struct SnapshotDirectory {
    path: String,
    mode: u32,
    uid: u32,
    gid: u32,
    mtime_sec: i64,
    mtime_nsec: i64,
    xattrs: Vec<(Vec<u8>, Vec<u8>)>,
    source_identity: SourceIdentity,
}
#[derive(Clone, Debug)]
struct SnapshotTree {
    root_mode: u32,
    root_uid: u32,
    root_gid: u32,
    root_mtime_sec: i64,
    root_mtime_nsec: i64,
    root_xattrs: Vec<(Vec<u8>, Vec<u8>)>,
    root_source_identity: SourceIdentity,
    files: Vec<SnapshotFile>,
    directories: Vec<SnapshotDirectory>,
}
fn scope_internal_name(value: &OsStr) -> bool {
    matches!(value.to_str(), Some(".trash" | ".versions" | ".uploads" | ".thumbs" | ".previews"))
}
fn scope_internal_relative(path: &Path) -> bool {
    matches!(path.components().next(),Some(Component::Normal(value))if scope_internal_name(value))
}
// `.resource-limits` stays out: it only holds requests that last minutes and a state that is made
// anew, and a document opened during the backup would change it and stop the backup.
fn system_state_name(value: &OsStr) -> bool {
    matches!(value.to_str(), Some(".shnas.db" | ".smb-teams.conf" | ".provisioning" | ".recovery"))
}
fn vault_transient_entry(entry: &walkdir::DirEntry) -> bool {
    let name = entry.file_name().to_string_lossy();
    (entry.file_type().is_dir() && name == ".parts") || name.ends_with(".thumb.attempted") || name.ends_with(".tmp")
}
fn sqlite_primary(path: &Path) -> bool {
    matches!(suffix(path).as_str(), "db" | "sqlite" | "sqlite3")
}
fn sqlite_sidecar_primary(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    for sidecar in ["-wal", "-shm", "-journal"] {
        if let Some(primary_name) = name.strip_suffix(sidecar) {
            let primary = path.with_file_name(primary_name);
            let meta = fs::symlink_metadata(&primary).ok()?;
            if !meta.file_type().is_symlink() && meta.is_file() && sqlite_primary(&primary) {
                return Some(primary);
            }
        }
    }
    None
}
fn verify_sqlite_source_snapshot(
    path: &Path,
    identity: &SourceIdentity,
    mode: u32,
    uid: u32,
    gid: u32,
    xattrs: &[(Vec<u8>, Vec<u8>)],
) -> Result<()> {
    let meta = fs::symlink_metadata(path).map_err(|_| anyhow::anyhow!("backup-source-changed"))?;
    if meta.file_type().is_symlink()
        || !meta.is_file()
        || meta.dev() != identity.dev
        || meta.ino() != identity.ino
        || (meta.mode() & 0o7777) != mode
        || meta.uid() != uid
        || meta.gid() != gid
    {
        bail!("backup-source-changed")
    }
    if source_xattrs(path, &meta, false)? != xattrs {
        bail!("backup-source-changed")
    }
    Ok(())
}
fn snapshot_files(source: &Path, staging: &Path, scope: Option<&str>) -> Result<SnapshotTree> {
    let root_meta = fs::symlink_metadata(source)?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        bail!("backup-source-directory-required")
    }
    let root_xattrs = source_xattrs(source, &root_meta, true)?;
    let mut snapshot_budget = 4096usize;
    consume_manifest_budget(
        &mut snapshot_budget,
        &json!({"root_mode":root_meta.mode()&0o7777,"root_uid":root_meta.uid(),"root_gid":root_meta.gid(),"root_mtime_sec":root_meta.mtime(),"root_mtime_nsec":root_meta.mtime_nsec(),"root_xattrs":xattrs_value(&root_xattrs)}),
    )?;
    let mut files = Vec::new();
    let mut directories = Vec::new();
    let mut hardlinks = BTreeMap::<(u64, u64), String>::new();
    for entry in WalkDir::new(source).follow_links(false).sort_by_file_name().into_iter().filter_entry(|entry| {
        if scope == Some("vaults") && vault_transient_entry(entry) {
            return false;
        }
        if entry.depth() != 1 {
            return true;
        }
        match scope {
            Some("system") => system_state_name(entry.file_name()),
            Some(_) => !scope_internal_name(entry.file_name()),
            None => true,
        }
    }) {
        let entry = entry?;
        if entry.depth() == 0 {
            continue;
        }
        if scope == Some("vaults") && vault_transient_entry(&entry) {
            continue;
        }
        let file_type = entry.file_type();
        let relative_path = entry.path().strip_prefix(source)?;
        if scope.is_some_and(|s| s != "system" && s != "vaults") && scope_internal_relative(relative_path) {
            continue;
        }
        let relative = relative_path.to_str().context("backup-path-not-utf8")?.to_owned();
        let _ = safe_restore_path(&relative)?;
        let meta = fs::symlink_metadata(entry.path())?;
        if file_type.is_symlink() {
            bail!("backup-source-contains-unsafe-entry")
        }
        if file_type.is_file() && sqlite_sidecar_primary(entry.path()).is_some() {
            continue;
        }
        if files.len().checked_add(directories.len()).map_or(true, |count| count >= MAX_RESTORE_ENTRIES) {
            bail!("backup-manifest-too-many-entries")
        }
        if file_type.is_dir() {
            let xattrs = source_xattrs(entry.path(), &meta, true)?;
            consume_manifest_budget(
                &mut snapshot_budget,
                &json!({"path":relative,"mode":meta.mode()&0o7777,"uid":meta.uid(),"gid":meta.gid(),"mtime_sec":meta.mtime(),"mtime_nsec":meta.mtime_nsec(),"xattrs":xattrs_value(&xattrs)}),
            )?;
            directories.push(SnapshotDirectory {
                path: relative,
                mode: meta.mode() & 0o7777,
                uid: meta.uid(),
                gid: meta.gid(),
                mtime_sec: meta.mtime(),
                mtime_nsec: meta.mtime_nsec(),
                xattrs,
                source_identity: source_identity(&meta),
            });
            continue;
        }
        if !file_type.is_file() {
            bail!("backup-source-contains-unsafe-entry")
        }
        let hardlink_key = (meta.dev(), meta.ino());
        let hardlink_to = hardlinks.get(&hardlink_key).cloned();
        if hardlink_to.is_none() {
            hardlinks.insert(hardlink_key, relative.clone());
        }
        let staged = sqlite_primary(entry.path());
        let copied = if staged {
            let copied = staging.join(&relative);
            if let Some(parent) = copied.parent() {
                fs::create_dir_all(parent)?
            }
            copied
        } else {
            entry.path().to_path_buf()
        };
        let (mode, uid, gid, mtime_sec, mtime_nsec, xattrs, source_identity, logical_size) = if staged {
            copy_sqlite(entry.path(), &copied, &meta)?
        } else {
            inspect_regular_file(entry.path(), &meta)?
        };
        consume_manifest_budget(
            &mut snapshot_budget,
            &json!({"path":relative,"mode":mode,"uid":uid,"gid":gid,"mtime_sec":mtime_sec,"mtime_nsec":mtime_nsec,"xattrs":xattrs_value(&xattrs),"hardlink_to":hardlink_to,"size":logical_size,"chunks":[]}),
        )?;
        files.push(SnapshotFile {
            path: relative,
            copied,
            mode,
            uid,
            gid,
            mtime_sec,
            mtime_nsec,
            xattrs,
            source_identity,
            logical_size,
            hardlink_to,
            staged,
        });
    }
    let root_source_identity = source_identity(&root_meta);
    if scope == Some("system") {
        verify_system_root_snapshot(
            source,
            &root_source_identity,
            root_meta.mode() & 0o7777,
            root_meta.uid(),
            root_meta.gid(),
            &root_xattrs,
        )?
    } else {
        verify_source_snapshot(
            source,
            true,
            &root_source_identity,
            root_meta.mode() & 0o7777,
            root_meta.uid(),
            root_meta.gid(),
            root_meta.mtime(),
            root_meta.mtime_nsec(),
            &root_xattrs,
        )?
    }
    for entry in &directories {
        verify_source_snapshot(
            &source.join(&entry.path),
            true,
            &entry.source_identity,
            entry.mode,
            entry.uid,
            entry.gid,
            entry.mtime_sec,
            entry.mtime_nsec,
            &entry.xattrs,
        )?
    }
    for entry in &files {
        if entry.staged {
            verify_sqlite_source_snapshot(
                &source.join(&entry.path),
                &entry.source_identity,
                entry.mode,
                entry.uid,
                entry.gid,
                &entry.xattrs,
            )?
        } else {
            verify_source_snapshot(
                &source.join(&entry.path),
                false,
                &entry.source_identity,
                entry.mode,
                entry.uid,
                entry.gid,
                entry.mtime_sec,
                entry.mtime_nsec,
                &entry.xattrs,
            )?
        }
    }
    Ok(SnapshotTree {
        root_mode: root_meta.mode() & 0o7777,
        root_uid: root_meta.uid(),
        root_gid: root_meta.gid(),
        root_mtime_sec: root_meta.mtime(),
        root_mtime_nsec: root_meta.mtime_nsec(),
        root_xattrs,
        root_source_identity,
        files,
        directories,
    })
}
fn open_snapshot_content(file: &SnapshotFile) -> Result<File> {
    if file.staged {
        return File::open(&file.copied).map_err(Into::into);
    }
    let input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&file.copied)
        .map_err(|_| anyhow::anyhow!("backup-source-changed"))?;
    let meta = input.metadata()?;
    if !meta.is_file()
        || meta.dev() != file.source_identity.dev
        || meta.ino() != file.source_identity.ino
        || meta.len() != file.source_identity.len
        || meta.ctime() != file.source_identity.ctime_sec
        || meta.ctime_nsec() != file.source_identity.ctime_nsec
        || (meta.mode() & 0o7777) != file.mode
        || meta.uid() != file.uid
        || meta.gid() != file.gid
        || meta.mtime() != file.mtime_sec
        || meta.mtime_nsec() != file.mtime_nsec
    {
        bail!("backup-source-changed")
    }
    if read_managed_xattrs(&input, false)? != file.xattrs {
        bail!("backup-source-changed")
    }
    Ok(input)
}
fn verify_open_snapshot_content(file: &SnapshotFile, input: &File) -> Result<()> {
    if file.staged {
        return Ok(());
    }
    let meta = input.metadata()?;
    if !meta.is_file()
        || meta.dev() != file.source_identity.dev
        || meta.ino() != file.source_identity.ino
        || meta.len() != file.source_identity.len
        || meta.ctime() != file.source_identity.ctime_sec
        || meta.ctime_nsec() != file.source_identity.ctime_nsec
        || (meta.mode() & 0o7777) != file.mode
        || meta.uid() != file.uid
        || meta.gid() != file.gid
        || meta.mtime() != file.mtime_sec
        || meta.mtime_nsec() != file.mtime_nsec
    {
        bail!("backup-source-changed")
    }
    if read_managed_xattrs(input, false)? != file.xattrs {
        bail!("backup-source-changed")
    }
    verify_source_snapshot(
        &file.copied,
        false,
        &file.source_identity,
        file.mode,
        file.uid,
        file.gid,
        file.mtime_sec,
        file.mtime_nsec,
        &file.xattrs,
    )
}
fn snapshot_chunks(file: &SnapshotFile, chunk_size: usize) -> Result<Vec<Value>> {
    let mut input = open_snapshot_content(file)?;
    let chunks = staged_chunks(&mut input, file.logical_size, chunk_size)?;
    verify_open_snapshot_content(file, &input)?;
    Ok(chunks)
}
fn suffix(path: &Path) -> String {
    path.extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase()
}
fn valid_snapshot(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !matches!(id, "." | "..")
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
fn valid_repository(id: &str) -> bool {
    valid_snapshot(id)
}
fn backup_object(repository: Option<&str>, relative: &str) -> Result<String> {
    if relative.is_empty()
        || Path::new(relative).is_absolute()
        || Path::new(relative).components().any(|component| !matches!(component, Component::Normal(_)))
    {
        bail!("invalid-backup-object")
    }
    if let Some(repository) = repository {
        if !valid_repository(repository) {
            bail!("invalid-backup-repository")
        };
        Ok(format!("repositories/{repository}/{relative}"))
    } else {
        Ok(relative.to_owned())
    }
}

const MAX_KEYRING_ENCODED_BYTES: usize = 16 * 1024;
const MAX_KEYRING_PLAINTEXT_BYTES: usize = 12 * 1024;
const MAX_KEYRING_ENTRIES: usize = 64;
const MAX_KEY_B64_BYTES: usize = 128;
const MAX_KEK_B64_BYTES: usize = 128;
fn valid_secret_env_reference(reference: &str) -> bool {
    let mut bytes = reference.bytes();
    matches!(bytes.next(), Some(b'A'..=b'Z') | Some(b'_'))
        && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        && reference.len() <= 128
}
fn parse_active_key_version(raw: Option<&str>) -> Result<i64> {
    match raw {
        None => Ok(1),
        Some(value) => {
            if value.is_empty() || value.len() > 20 {
                bail!("invalid-backup-key-version")
            }
            let version = value.parse::<i64>().map_err(|_| anyhow::anyhow!("invalid-backup-key-version"))?;
            if version < 1 {
                bail!("invalid-backup-key-version")
            }
            Ok(version)
        }
    }
}
fn parse_keyring_material(
    keyring_encoded: &str,
    active_raw: Option<&str>,
    kek_encoded: &str,
) -> Result<(BTreeMap<i64, Vec<u8>>, i64, Vec<u8>)> {
    if keyring_encoded.is_empty() || keyring_encoded.len() > MAX_KEYRING_ENCODED_BYTES {
        bail!("invalid-backup-keyring")
    }
    let raw = B64.decode(keyring_encoded).map_err(|_| anyhow::anyhow!("invalid-backup-secret"))?;
    if raw.len() > MAX_KEYRING_PLAINTEXT_BYTES {
        bail!("invalid-backup-keyring")
    }
    let data: Value = serde_json::from_slice(&raw).map_err(|_| anyhow::anyhow!("invalid-backup-keyring"))?;
    let object = data.as_object().context("invalid-backup-keyring")?;
    if object.is_empty() || object.len() > MAX_KEYRING_ENTRIES {
        bail!("invalid-backup-keyring")
    }
    let mut keys = BTreeMap::new();
    for (k, v) in object {
        let version = k.parse::<i64>().map_err(|_| anyhow::anyhow!("invalid-backup-keyring"))?;
        if version < 1 || k != &version.to_string() {
            bail!("invalid-backup-keyring")
        }
        let enc = v.as_str().context("invalid-backup-keyring")?;
        if enc.is_empty() || enc.len() > MAX_KEY_B64_BYTES {
            bail!("invalid-backup-keyring")
        }
        let decoded = B64.decode(enc).map_err(|_| anyhow::anyhow!("invalid-backup-keyring"))?;
        if decoded.len() != 32 || keys.insert(version, decoded).is_some() {
            bail!("invalid-backup-keyring")
        }
    }
    let active = parse_active_key_version(active_raw)?;
    let _ = key(&keys, active)?;
    if kek_encoded.is_empty() || kek_encoded.len() > MAX_KEK_B64_BYTES {
        bail!("invalid-injected-kek")
    }
    let kek = B64.decode(kek_encoded).map_err(|_| anyhow::anyhow!("invalid-backup-secret"))?;
    if !(32..=64).contains(&kek.len()) {
        bail!("invalid-injected-kek")
    }
    Ok((keys, active, kek))
}
pub fn keyring_from_env() -> Result<(BTreeMap<i64, Vec<u8>>, i64, Vec<u8>)> {
    let kr_ref = match std::env::var("NAS_BACKUP_KEYRING_ENV") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => "NAS_BACKUP_KEYRING".into(),
        Err(_) => bail!("invalid-backup-secret-ref"),
    };
    let kek_ref = match std::env::var("NAS_BACKUP_KEK_ENV") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => "NAS_BACKUP_KEK".into(),
        Err(_) => bail!("invalid-backup-secret-ref"),
    };
    if !valid_secret_env_reference(&kr_ref) || !valid_secret_env_reference(&kek_ref) {
        bail!("invalid-backup-secret-ref")
    }
    let keyring_encoded = std::env::var(&kr_ref).context("backup-secret-unavailable")?;
    let kek_encoded = std::env::var(&kek_ref).context("backup-secret-unavailable")?;
    let active = match std::env::var("NAS_BACKUP_KEY_VERSION") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(_) => bail!("invalid-backup-key-version"),
    };
    parse_keyring_material(&keyring_encoded, active.as_deref(), &kek_encoded)
}

async fn read_manifest_at(
    target: &BackupTarget,
    repository: Option<&str>,
    id: &str,
    keyring: &BTreeMap<i64, Vec<u8>>,
) -> Result<Value> {
    if !valid_snapshot(id) {
        bail!("invalid-snapshot-id")
    }
    let raw = match target.get(&backup_object(repository, &format!("manifests/{id}"))?, MAX_MANIFEST_OBJECT_BYTES).await
    {
        Ok(raw) => raw,
        Err(error) if error.to_string() == "backup-object-missing" => bail!("backup-manifest-missing"),
        Err(error) => return Err(error),
    };
    let wrapped: Value = serde_json::from_slice(&raw).map_err(|_| anyhow::anyhow!("backup-manifest-corrupt"))?;
    let version = wrapped["key_version"].as_i64().context("backup-manifest-corrupt")?;
    let format = wrapped.get("format_version").and_then(Value::as_i64).unwrap_or(1);
    if !matches!(format, 1 | 2 | FORMAT_VERSION) {
        bail!("invalid-backup-manifest")
    };
    let k = key(keyring, version)?;
    let aad = manifest_aad(format, id, repository);
    let plain = decrypt(&k, &unb64(&wrapped["n"])?, &unb64(&wrapped["c"])?, &unb64(&wrapped["t"])?, &aad)?;
    let manifest: Value = serde_json::from_slice(&plain).map_err(|_| anyhow::anyhow!("invalid-backup-manifest"))?;
    if manifest["snapshot"].as_str() != Some(id) || manifest["version"].as_i64() != Some(format) {
        bail!("invalid-backup-manifest")
    };
    Ok(manifest)
}
pub async fn read_manifest(target: &BackupTarget, id: &str, keyring: &BTreeMap<i64, Vec<u8>>) -> Result<Value> {
    read_manifest_at(target, None, id, keyring).await
}
pub async fn read_repository_manifest(
    target: &BackupTarget,
    repository: &str,
    id: &str,
    keyring: &BTreeMap<i64, Vec<u8>>,
) -> Result<Value> {
    read_manifest_at(target, Some(repository), id, keyring).await
}

struct RcloneChunkBatch {
    dir: tempfile::TempDir,
    bytes: usize,
    files: usize,
}
impl RcloneChunkBatch {
    fn new(base: &Path) -> Result<Self> {
        // The base can be the shared system temp directory, so only a folder created here gets
        // private permissions. The batch itself is always a private directory of its own.
        create_private_dirs(base)?;
        let meta = fs::symlink_metadata(base)?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            bail!("invalid-backup-batch-dir")
        }
        Ok(Self {
            dir: tempfile::Builder::new()
                .prefix(CHUNK_BATCH_PREFIX)
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in(base)?,
            bytes: 0,
            files: 0,
        })
    }
    fn should_flush(&self, next: usize) -> bool {
        self.files > 0
            && (self.files >= RCLONE_BATCH_MAX_FILES
                || self.bytes.checked_add(next).is_none_or(|value| value > RCLONE_BATCH_MAX_BYTES))
    }
    fn push(&mut self, name: &str, payload: &[u8]) -> Result<()> {
        let relative = Path::new(name);
        if name.is_empty()
            || relative.is_absolute()
            || relative.components().any(|component| !matches!(component, Component::Normal(_)))
        {
            bail!("invalid-backup-object")
        }
        let path = self.dir.path().join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?
        }
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
        file.write_all(payload)?;
        self.bytes = self.bytes.checked_add(payload.len()).context("backup-batch-too-large")?;
        self.files = self.files.checked_add(1).context("backup-batch-too-large")?;
        Ok(())
    }
}
fn create_private_dirs(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    Ok(fs::DirBuilder::new().recursive(true).mode(0o700).create(path)?)
}
/// Private folder for plaintext database copies, encrypted chunks waiting to be sent and test restores.
/// It is on the data disk because /tmp is a small memory disk in the shipped containers, which
/// a growing database outgrows. A system backup reads only the state files it names, so the
/// folder may sit beside them; any other source must not contain it.
pub(crate) fn staging_base(source: &Path, scope: Option<&str>) -> Result<PathBuf> {
    staging_base_in(
        source,
        scope,
        std::env::var_os("NAS_BACKUP_BATCH_DIR").filter(|v| !v.is_empty()).map(PathBuf::from),
    )
}
fn staging_base_in(source: &Path, scope: Option<&str>, configured: Option<PathBuf>) -> Result<PathBuf> {
    let Some(raw) = configured else { return Ok(std::env::temp_dir()) };
    if !raw.is_absolute()
        || raw
            .components()
            .any(|component| matches!(component, Component::CurDir | Component::ParentDir | Component::Prefix(_)))
    {
        bail!("invalid-backup-batch-dir")
    }
    let canonical_source = source.canonicalize()?;
    create_private_dirs(&raw)?;
    let canonical = raw.canonicalize()?;
    if let Ok(inside) = canonical.strip_prefix(&canonical_source) {
        let read_by_backup = match (scope, inside.components().next()) {
            (Some("system"), Some(Component::Normal(name))) => system_state_name(name),
            _ => true,
        };
        if read_by_backup {
            bail!("backup-batch-dir-inside-source")
        }
    }
    remove_stale_staging(&canonical, std::time::Duration::from_secs(7 * 86400));
    Ok(canonical)
}
const SQLITE_STAGE_PREFIX: &str = "shnas-backup-sqlite-";
const CHUNK_BATCH_PREFIX: &str = ".shnas-chunk-batch-";
/// A worker that was killed cannot remove its own folder. No backup runs for a week.
fn remove_stale_staging(base: &Path, older_than: std::time::Duration) {
    let Ok(entries) = fs::read_dir(base) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if ![SQLITE_STAGE_PREFIX, CHUNK_BATCH_PREFIX, "shnas-backup-drill-"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else { continue };
        if meta.is_dir() && meta.modified().ok().and_then(|at| at.elapsed().ok()).is_some_and(|age| age >= older_than) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn canonical_backup_source(source: &Path) -> Result<PathBuf> {
    let requested = fs::symlink_metadata(source).map_err(|_| anyhow::anyhow!("backup-source-directory-required"))?;
    if requested.file_type().is_symlink() || !requested.is_dir() {
        bail!("backup-source-directory-required")
    }
    let canonical = source.canonicalize().map_err(|_| anyhow::anyhow!("backup-source-directory-required"))?;
    let pinned = fs::symlink_metadata(&canonical).map_err(|_| anyhow::anyhow!("backup-source-directory-required"))?;
    if pinned.file_type().is_symlink() || !pinned.is_dir() {
        bail!("backup-source-directory-required")
    }
    if requested.dev() != pinned.dev() || requested.ino() != pinned.ino() {
        bail!("backup-source-changed")
    }
    Ok(canonical)
}
fn ensure_target_outside_source(source: &Path, target: &BackupTarget) -> Result<()> {
    let Some(target_root) = target.local_root() else { return Ok(()) };
    let source = source.canonicalize()?;
    let target = target_root.canonicalize()?;
    if target == source || target.starts_with(&source) {
        bail!("backup-target-inside-source")
    }
    Ok(())
}
fn v3_inventory(
    root_mode: u32,
    root_uid: u32,
    root_gid: u32,
    root_mtime_sec: i64,
    root_mtime_nsec: i64,
    root_xattrs: &Value,
    directories: &[Value],
    files: &[Value],
    logical_metadata: &Value,
) -> Value {
    json!({"root_mode":root_mode,"root_uid":root_uid,"root_gid":root_gid,"root_mtime_sec":root_mtime_sec,"root_mtime_nsec":root_mtime_nsec,"root_xattrs":root_xattrs,"directories":directories,"files":files,"logical_metadata":logical_metadata})
}
fn normalize_logical_metadata(
    source_identity: Option<(&str, &str)>,
    raw: Option<&Value>,
    directories: &[Value],
    files: &[Value],
) -> Result<Value> {
    let Some((scope, _)) = source_identity else {
        if raw.is_some_and(|value| value.as_object().is_some_and(|object| !object.is_empty())) {
            bail!("backup-logical-metadata-without-scope")
        }
        return Ok(json!({}));
    };
    if scope != "shared" {
        return Ok(json!({}));
    }
    let empty = json!({"shared_owners":{}});
    let raw = raw.unwrap_or(&empty).as_object().context("invalid-backup-logical-metadata")?;
    if raw.keys().any(|key| key != "shared_owners") {
        bail!("invalid-backup-logical-metadata")
    };
    let owners = raw.get("shared_owners").and_then(Value::as_object).context("invalid-backup-logical-metadata")?;
    let mut allowed = BTreeSet::new();
    for entry in directories.iter().chain(files.iter()) {
        let path = entry.get("path").and_then(Value::as_str).context("invalid-backup-path")?;
        allowed.insert(path.to_owned());
    }
    let mut filtered = serde_json::Map::new();
    for (path, owner) in owners {
        let owner = owner.as_str().context("invalid-backup-logical-metadata")?;
        if owner.is_empty() {
            bail!("invalid-backup-logical-metadata")
        }
        let safe = safe_restore_path(path)?;
        if scope_internal_relative(&safe) {
            continue;
        }
        if allowed.contains(path) {
            filtered.insert(path.clone(), json!(owner));
        }
    }
    Ok(json!({"shared_owners":filtered,"shared_owners_complete":true}))
}

fn previous_manifest_for_reuse<'a>(
    previous: Option<&'a Value>,
    repository: Option<&str>,
    source_identity: Option<(&str, &str)>,
    generation: &str,
) -> Result<Option<&'a Value>> {
    let Some(manifest) = previous else { return Ok(None) };
    if manifest.get("version").and_then(Value::as_i64) != Some(FORMAT_VERSION) {
        return Ok(None);
    }
    let _ = manifest_chunk_objects(manifest)?;
    if manifest.get("kek_generation").and_then(Value::as_str) != Some(generation) {
        return Ok(None);
    }
    let expected_source = source_identity
        .map(|(scope, owner)| json!({"repository_id":repository.unwrap(),"scope":scope,"owner_id":owner}))
        .unwrap_or(Value::Null);
    if manifest.get("source").unwrap_or(&Value::Null) != &expected_source {
        bail!("backup-source-identity-mismatch")
    }
    Ok(Some(manifest))
}
fn previous_file_index<'a>(manifest: Option<&'a Value>) -> Result<BTreeMap<&'a str, &'a Value>> {
    let mut out = BTreeMap::new();
    let Some(manifest) = manifest else { return Ok(out) };
    for entry in manifest.get("files").and_then(Value::as_array).context("invalid-backup-manifest")? {
        let path = entry.get("path").and_then(Value::as_str).context("invalid-backup-path")?;
        if out.insert(path, entry).is_some() {
            bail!("invalid-backup-path-topology")
        }
    }
    Ok(out)
}
fn reusable_previous_chunks(entry: &Value, file: &SnapshotFile) -> Option<Vec<Value>> {
    if file.staged {
        return None;
    }
    if entry.get("path").and_then(Value::as_str) != Some(file.path.as_str())
        || entry.get("mode").and_then(Value::as_u64) != Some(file.mode as u64)
        || entry.get("uid").and_then(Value::as_u64) != Some(file.uid as u64)
        || entry.get("gid").and_then(Value::as_u64) != Some(file.gid as u64)
        || entry.get("mtime_sec").and_then(Value::as_i64) != Some(file.mtime_sec)
        || entry.get("mtime_nsec").and_then(Value::as_i64) != Some(file.mtime_nsec)
        || entry.get("size").and_then(Value::as_u64) != Some(file.logical_size)
    {
        return None;
    }
    if entry.get("source_dev").and_then(Value::as_u64) != Some(file.source_identity.dev)
        || entry.get("source_ino").and_then(Value::as_u64) != Some(file.source_identity.ino)
        || entry.get("source_len").and_then(Value::as_u64) != Some(file.source_identity.len)
        || entry.get("source_ctime_sec").and_then(Value::as_i64) != Some(file.source_identity.ctime_sec)
        || entry.get("source_ctime_nsec").and_then(Value::as_i64) != Some(file.source_identity.ctime_nsec)
    {
        return None;
    }
    if entry.get("xattrs") != Some(&xattrs_value(&file.xattrs))
        || entry.get("hardlink_to").and_then(Value::as_str) != file.hardlink_to.as_deref()
    {
        return None;
    }
    if validate_v3_file_layout(entry).is_err() {
        return None;
    }
    entry.get("chunks").and_then(Value::as_array).cloned()
}
async fn create_backup_at<F, P>(
    source: &Path,
    target_location: &str,
    repository: Option<&str>,
    source_identity: Option<(&str, &str)>,
    logical_metadata: Option<&Value>,
    previous_manifest: Option<&Value>,
    keyring: &BTreeMap<i64, Vec<u8>>,
    active: i64,
    kek: &[u8],
    snapshot_id: Option<&str>,
    chunk_size: usize,
    mut fenced: F,
    mut progress: P,
) -> Result<String>
where
    F: FnMut() -> Result<()>,
    P: FnMut(BackupProgress) -> Result<()>,
{
    progress(BackupProgress { phase: "scanning", files_done: 0, files_total: None, bytes_done: 0, bytes_total: None })?;
    if chunk_size == 0 || chunk_size > MAX_CHUNK_BYTES {
        bail!("invalid-backup-chunk-size")
    }
    if kek.len() < 32 {
        bail!("invalid-injected-kek")
    }
    if let Some(repository) = repository {
        if !valid_repository(repository) {
            bail!("invalid-backup-repository")
        }
    }
    if let Some((scope, owner)) = source_identity {
        if repository.is_none()
            || scope.is_empty()
            || scope.len() > 256
            || !scope.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'.' | b'_' | b'-'))
            || !valid_snapshot(owner)
        {
            bail!("invalid-backup-source-identity")
        }
    }
    let manifest_key = key(keyring, active)?;
    fenced()?;
    let source_path = canonical_backup_source(source)?;
    let target = BackupTarget::new(target_location)?;
    ensure_target_outside_source(&source_path, &target)?;
    fenced()?;
    let generation = sha(kek);
    let previous = previous_manifest_for_reuse(previous_manifest, repository, source_identity, &generation)?;
    let previous_files = previous_file_index(previous)?;
    let previous_chunks = previous.map(manifest_chunk_objects).transpose()?.unwrap_or_default();
    let staging = staging_base(&source_path, source_identity.map(|value| value.0))?;
    let temp = tempfile::Builder::new()
        .prefix(SQLITE_STAGE_PREFIX)
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(&staging)?;
    let tree = snapshot_files(&source_path, temp.path(), source_identity.map(|v| v.0))?;
    let files_total = tree.files.len() as u64;
    let logical_bytes_total = tree
        .files
        .iter()
        .try_fold(0u64, |sum, file| sum.checked_add(file.logical_size).context("backup-size-overflow"))?;
    progress(BackupProgress {
        phase: "preparing",
        files_done: 0,
        files_total: Some(files_total),
        bytes_done: 0,
        bytes_total: Some(logical_bytes_total),
    })?;
    let root_xattrs = xattrs_value(&tree.root_xattrs);
    let directories=tree.directories.iter().map(|entry|json!({"path":entry.path,"mode":entry.mode,"uid":entry.uid,"gid":entry.gid,"mtime_sec":entry.mtime_sec,"mtime_nsec":entry.mtime_nsec,"xattrs":xattrs_value(&entry.xattrs)})).collect::<Vec<_>>();
    let mut manifest_budget = 4096usize;
    for entry in &directories {
        manifest_budget =
            manifest_budget.checked_add(canonical(entry).len() + 1).context("backup-manifest-too-large")?;
        if manifest_budget > MAX_MANIFEST_PLAINTEXT_BYTES {
            bail!("backup-manifest-too-large")
        }
    }
    let mut inventory = Vec::new();
    let mut upload_required = Vec::new();
    let mut current_chunks = BTreeMap::<String, Vec<Value>>::new();
    let mut reused_files = 0usize;
    let mut hardlink_reused = 0usize;
    let mut hashed_files = 0usize;
    let mut prepared_bytes = 0u64;
    for (file_index, file) in tree.files.iter().enumerate() {
        fenced()?;
        let (chunks, needs_upload) = if let Some(primary) = file.hardlink_to.as_deref() {
            let chunks = current_chunks.get(primary).context("invalid-backup-hardlink")?.clone();
            hardlink_reused += 1;
            (chunks, false)
        } else if let Some(previous_entry) =
            previous_files.get(file.path.as_str()).and_then(|entry| reusable_previous_chunks(entry, file))
        {
            reused_files += 1;
            (previous_entry, false)
        } else {
            hashed_files += 1;
            (snapshot_chunks(file, chunk_size)?, true)
        };
        current_chunks.insert(file.path.clone(), chunks.clone());
        let entry = json!({"path":file.path,"mode":file.mode,"uid":file.uid,"gid":file.gid,"mtime_sec":file.mtime_sec,"mtime_nsec":file.mtime_nsec,"xattrs":xattrs_value(&file.xattrs),"hardlink_to":file.hardlink_to,"size":file.logical_size,"source_dev":file.source_identity.dev,"source_ino":file.source_identity.ino,"source_len":file.source_identity.len,"source_ctime_sec":file.source_identity.ctime_sec,"source_ctime_nsec":file.source_identity.ctime_nsec,"chunks":chunks});
        manifest_budget =
            manifest_budget.checked_add(canonical(&entry).len() + 1).context("backup-manifest-too-large")?;
        if manifest_budget > MAX_MANIFEST_PLAINTEXT_BYTES {
            bail!("backup-manifest-too-large")
        }
        inventory.push(entry);
        upload_required.push(needs_upload);
        prepared_bytes = prepared_bytes.checked_add(file.logical_size).context("backup-size-overflow")?;
        progress(BackupProgress {
            phase: "preparing",
            files_done: (file_index + 1) as u64,
            files_total: Some(files_total),
            bytes_done: prepared_bytes,
            bytes_total: Some(logical_bytes_total),
        })?;
    }
    if source_identity.is_some_and(|value| value.0 == "system") {
        verify_system_root_snapshot(
            &source_path,
            &tree.root_source_identity,
            tree.root_mode,
            tree.root_uid,
            tree.root_gid,
            &tree.root_xattrs,
        )?
    } else {
        verify_source_snapshot(
            &source_path,
            true,
            &tree.root_source_identity,
            tree.root_mode,
            tree.root_uid,
            tree.root_gid,
            tree.root_mtime_sec,
            tree.root_mtime_nsec,
            &tree.root_xattrs,
        )?
    }
    for entry in &tree.directories {
        verify_source_snapshot(
            &source_path.join(&entry.path),
            true,
            &entry.source_identity,
            entry.mode,
            entry.uid,
            entry.gid,
            entry.mtime_sec,
            entry.mtime_nsec,
            &entry.xattrs,
        )?
    }
    for file in &tree.files {
        if file.staged {
            verify_sqlite_source_snapshot(
                &source_path.join(&file.path),
                &file.source_identity,
                file.mode,
                file.uid,
                file.gid,
                &file.xattrs,
            )?
        } else {
            verify_source_snapshot(
                &source_path.join(&file.path),
                false,
                &file.source_identity,
                file.mode,
                file.uid,
                file.gid,
                file.mtime_sec,
                file.mtime_nsec,
                &file.xattrs,
            )?
        }
    }
    let mut upload_seen = BTreeSet::new();
    let mut upload_bytes_total = 0u64;
    let mut upload_files_total = 0u64;
    for (entry, needs_upload) in inventory.iter().zip(upload_required.iter()) {
        if !*needs_upload {
            continue;
        }
        upload_files_total += 1;
        for chunk in entry["chunks"].as_array().context("invalid-backup-chunk")? {
            let digest = chunk["hash"].as_str().context("invalid-backup-chunk")?;
            let size = chunk["size"].as_u64().context("invalid-backup-chunk")?;
            let relative_name = format!("chunks/{generation}/{digest}");
            if previous_chunks.contains(&relative_name) {
                continue;
            }
            if upload_seen.insert(relative_name) {
                upload_bytes_total = upload_bytes_total.checked_add(size).context("backup-size-overflow")?
            }
        }
    }
    progress(BackupProgress {
        phase: "uploading",
        files_done: 0,
        files_total: Some(upload_files_total),
        bytes_done: 0,
        bytes_total: Some(upload_bytes_total),
    })?;
    let logical_metadata = normalize_logical_metadata(source_identity, logical_metadata, &directories, &inventory)?;
    fenced()?;
    let inventory_value = v3_inventory(
        tree.root_mode,
        tree.root_uid,
        tree.root_gid,
        tree.root_mtime_sec,
        tree.root_mtime_nsec,
        &root_xattrs,
        &directories,
        &inventory,
        &logical_metadata,
    );
    let fingerprint = sha(&canonical(&inventory_value));
    let id = snapshot_id.unwrap_or(&fingerprint).to_owned();
    if !valid_snapshot(&id) {
        bail!("invalid-snapshot-id")
    }
    let source = source_identity
        .map(|(scope, owner)| json!({"repository_id":repository.unwrap(),"scope":scope,"owner_id":owner}));
    let base_snapshot = previous.and_then(|manifest| manifest.get("snapshot").and_then(Value::as_str));
    let manifest = json!({"version":FORMAT_VERSION,"algorithm":"AES-256-GCM","snapshot":id,"key_version":active,"kek_ref":generation,"kek_generation":generation,"inventory_hash":fingerprint,"source":source,"root_mode":tree.root_mode,"root_uid":tree.root_uid,"root_gid":tree.root_gid,"root_mtime_sec":tree.root_mtime_sec,"root_mtime_nsec":tree.root_mtime_nsec,"root_xattrs":root_xattrs,"directories":directories,"files":inventory,"logical_metadata":logical_metadata,"incremental":{"base_snapshot":base_snapshot,"reused_files":reused_files,"hardlink_reused_files":hardlink_reused,"hashed_files":hashed_files}});
    validate_restore_topology(&manifest, FORMAT_VERSION)?;
    let manifest_plain = canonical(&manifest);
    if manifest_plain.len() > MAX_MANIFEST_PLAINTEXT_BYTES {
        bail!("backup-manifest-too-large")
    }
    let aad = manifest_aad(FORMAT_VERSION, &id, repository);
    let (nonce, cipher, tag) = encrypt(&manifest_key, &manifest_plain, &aad)?;
    let wrapped = canonical(
        &json!({"v":1,"format_version":FORMAT_VERSION,"key_version":active,"n":b64(&nonce),"t":b64(&tag),"c":b64(&cipher)}),
    );
    if wrapped.len() > MAX_MANIFEST_OBJECT_BYTES {
        bail!("backup-manifest-too-large")
    }
    let name = backup_object(repository, &format!("manifests/{id}"))?;
    fenced()?;
    if !target.put_if_absent(&name, &wrapped).await? {
        let existing = read_manifest_at(&target, repository, &id, keyring).await?;
        if !bool::from(canonical(&existing).as_slice().ct_eq(&canonical(&manifest))) {
            bail!("snapshot-id-conflict")
        }
    }
    let mut verified_chunks = BTreeSet::new();
    let batch_base = target.is_rclone().then_some(staging);
    let mut rclone_batch = batch_base.as_deref().map(RcloneChunkBatch::new).transpose()?;
    let mut uploaded_bytes = 0u64;
    let mut pending_batch_plain = 0u64;
    let mut upload_files_done = 0u64;
    for ((entry, file), needs_upload) in inventory.iter().zip(tree.files.iter()).zip(upload_required.iter()) {
        if !*needs_upload {
            continue;
        }
        let mut reader = open_snapshot_content(file)?;
        for chunk in entry["chunks"].as_array().context("invalid-backup-chunk")? {
            fenced()?;
            let size = chunk["size"].as_u64().context("invalid-backup-chunk")? as usize;
            let offset = chunk["offset"].as_u64().context("invalid-backup-chunk")?;
            let digest = chunk["hash"].as_str().context("invalid-backup-chunk")?;
            let mut plain = vec![0u8; size];
            reader.seek(SeekFrom::Start(offset))?;
            reader.read_exact(&mut plain)?;
            if sha(&plain) != digest {
                bail!("backup-source-changed")
            }
            let relative_name = format!("chunks/{generation}/{digest}");
            let name = backup_object(repository, &relative_name)?;
            if previous_chunks.contains(&relative_name) {
                continue;
            }
            if verified_chunks.insert(name.clone()) {
                let aad = chunk_aad(FORMAT_VERSION, Some(&generation), digest, repository);
                let chunk_key = hmac_key(kek, digest)?;
                let (nonce, cipher, tag) = encrypt(&chunk_key, &plain, &aad)?;
                fenced()?;
                let envelope = canonical(&json!({"v":1,"n":b64(&nonce),"t":b64(&tag),"c":b64(&cipher)}));
                if envelope.len() > MAX_CHUNK_OBJECT_BYTES {
                    bail!("backup-chunk-envelope-too-large")
                }
                if let Some(batch) = rclone_batch.as_mut() {
                    if batch.should_flush(envelope.len()) {
                        target.put_content_addressed_tree(batch.dir.path()).await?;
                        uploaded_bytes =
                            uploaded_bytes.checked_add(pending_batch_plain).context("backup-size-overflow")?;
                        pending_batch_plain = 0;
                        progress(BackupProgress {
                            phase: "uploading",
                            files_done: upload_files_done,
                            files_total: Some(upload_files_total),
                            bytes_done: uploaded_bytes,
                            bytes_total: Some(upload_bytes_total),
                        })?;
                        rclone_batch =
                            Some(RcloneChunkBatch::new(batch_base.as_deref().context("backup-batch-dir-unavailable")?)?)
                    }
                    rclone_batch.as_mut().context("backup-batch-dir-unavailable")?.push(&name, &envelope)?;
                    pending_batch_plain =
                        pending_batch_plain.checked_add(size as u64).context("backup-size-overflow")?
                } else {
                    if !target.put_content_addressed(&name, &envelope).await? {
                        verify_chunk_object(
                            &target,
                            &name,
                            FORMAT_VERSION,
                            Some(&generation),
                            digest,
                            repository,
                            kek,
                            size,
                        )
                        .await?;
                    }
                    uploaded_bytes = uploaded_bytes.checked_add(size as u64).context("backup-size-overflow")?;
                    progress(BackupProgress {
                        phase: "uploading",
                        files_done: upload_files_done,
                        files_total: Some(upload_files_total),
                        bytes_done: uploaded_bytes,
                        bytes_total: Some(upload_bytes_total),
                    })?;
                }
            }
        }
        verify_open_snapshot_content(file, &reader)?;
        upload_files_done += 1;
        progress(BackupProgress {
            phase: "uploading",
            files_done: upload_files_done,
            files_total: Some(upload_files_total),
            bytes_done: uploaded_bytes,
            bytes_total: Some(upload_bytes_total),
        })?;
    }
    if let Some(batch) = rclone_batch.as_ref() {
        if batch.files > 0 {
            target.put_content_addressed_tree(batch.dir.path()).await?;
            uploaded_bytes = uploaded_bytes.checked_add(pending_batch_plain).context("backup-size-overflow")?;
            progress(BackupProgress {
                phase: "uploading",
                files_done: upload_files_total,
                files_total: Some(upload_files_total),
                bytes_done: uploaded_bytes,
                bytes_total: Some(upload_bytes_total),
            })?;
        }
    }
    progress(BackupProgress {
        phase: "verifying",
        files_done: upload_files_total,
        files_total: Some(upload_files_total),
        bytes_done: upload_bytes_total,
        bytes_total: Some(upload_bytes_total),
    })?;
    Ok(id)
}
pub async fn create_backup<F>(
    source: &Path,
    target_location: &str,
    keyring: &BTreeMap<i64, Vec<u8>>,
    active: i64,
    kek: &[u8],
    snapshot_id: Option<&str>,
    chunk_size: usize,
    fenced: F,
) -> Result<String>
where
    F: FnMut() -> Result<()>,
{
    create_backup_at(
        source,
        target_location,
        None,
        None,
        None,
        None,
        keyring,
        active,
        kek,
        snapshot_id,
        chunk_size,
        fenced,
        |_| Ok(()),
    )
    .await
}
pub async fn create_repository_backup<F>(
    source: &Path,
    target_location: &str,
    repository: &str,
    keyring: &BTreeMap<i64, Vec<u8>>,
    active: i64,
    kek: &[u8],
    snapshot_id: Option<&str>,
    chunk_size: usize,
    fenced: F,
) -> Result<String>
where
    F: FnMut() -> Result<()>,
{
    create_backup_at(
        source,
        target_location,
        Some(repository),
        None,
        None,
        None,
        keyring,
        active,
        kek,
        snapshot_id,
        chunk_size,
        fenced,
        |_| Ok(()),
    )
    .await
}
pub async fn create_scoped_repository_backup<F>(
    source: &Path,
    target_location: &str,
    repository: &str,
    scope: &str,
    source_owner: &str,
    keyring: &BTreeMap<i64, Vec<u8>>,
    active: i64,
    kek: &[u8],
    snapshot_id: Option<&str>,
    chunk_size: usize,
    fenced: F,
) -> Result<String>
where
    F: FnMut() -> Result<()>,
{
    create_backup_at(
        source,
        target_location,
        Some(repository),
        Some((scope, source_owner)),
        None,
        None,
        keyring,
        active,
        kek,
        snapshot_id,
        chunk_size,
        fenced,
        |_| Ok(()),
    )
    .await
}
pub async fn create_scoped_repository_backup_with_metadata<F>(
    source: &Path,
    target_location: &str,
    repository: &str,
    scope: &str,
    source_owner: &str,
    logical_metadata: &Value,
    keyring: &BTreeMap<i64, Vec<u8>>,
    active: i64,
    kek: &[u8],
    snapshot_id: Option<&str>,
    chunk_size: usize,
    fenced: F,
) -> Result<String>
where
    F: FnMut() -> Result<()>,
{
    create_backup_at(
        source,
        target_location,
        Some(repository),
        Some((scope, source_owner)),
        Some(logical_metadata),
        None,
        keyring,
        active,
        kek,
        snapshot_id,
        chunk_size,
        fenced,
        |_| Ok(()),
    )
    .await
}
pub async fn create_scoped_repository_incremental_backup_with_metadata<F>(
    source: &Path,
    target_location: &str,
    repository: &str,
    scope: &str,
    source_owner: &str,
    logical_metadata: &Value,
    previous_manifest: Option<&Value>,
    keyring: &BTreeMap<i64, Vec<u8>>,
    active: i64,
    kek: &[u8],
    snapshot_id: Option<&str>,
    chunk_size: usize,
    fenced: F,
) -> Result<String>
where
    F: FnMut() -> Result<()>,
{
    create_backup_at(
        source,
        target_location,
        Some(repository),
        Some((scope, source_owner)),
        Some(logical_metadata),
        previous_manifest,
        keyring,
        active,
        kek,
        snapshot_id,
        chunk_size,
        fenced,
        |_| Ok(()),
    )
    .await
}
pub async fn create_scoped_repository_incremental_backup_with_metadata_and_progress<F, P>(
    source: &Path,
    target_location: &str,
    repository: &str,
    scope: &str,
    source_owner: &str,
    logical_metadata: &Value,
    previous_manifest: Option<&Value>,
    keyring: &BTreeMap<i64, Vec<u8>>,
    active: i64,
    kek: &[u8],
    snapshot_id: Option<&str>,
    chunk_size: usize,
    fenced: F,
    progress: P,
) -> Result<String>
where
    F: FnMut() -> Result<()>,
    P: FnMut(BackupProgress) -> Result<()>,
{
    create_backup_at(
        source,
        target_location,
        Some(repository),
        Some((scope, source_owner)),
        Some(logical_metadata),
        previous_manifest,
        keyring,
        active,
        kek,
        snapshot_id,
        chunk_size,
        fenced,
        progress,
    )
    .await
}

fn restore_candidate(destination: &Path) -> PathBuf {
    destination
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".shnas-restore-candidate-{}", uuid::Uuid::new_v4().simple()))
}
const MAX_BACKUP_PATH_BYTES: usize = 4096;
const MAX_RESTORE_ENTRIES: usize = 1_000_000;
fn safe_restore_path(raw: &str) -> Result<PathBuf> {
    let p = Path::new(raw);
    if raw.is_empty()
        || raw.len() > MAX_BACKUP_PATH_BYTES
        || p.is_absolute()
        || p.components().any(|c| !matches!(c, Component::Normal(_)))
    {
        bail!("invalid-backup-path")
    };
    Ok(p.to_path_buf())
}
fn path_prefixes(path: &str) -> Result<Vec<String>> {
    let path = safe_restore_path(path)?;
    let mut prefixes = Vec::new();
    let mut current = PathBuf::new();
    let components = path.components().collect::<Vec<_>>();
    for component in components.iter().take(components.len().saturating_sub(1)) {
        if let Component::Normal(value) = component {
            current.push(value);
            prefixes.push(current.to_str().context("invalid-backup-path")?.to_owned());
        }
    }
    Ok(prefixes)
}
fn validate_v3_file_layout(entry: &Value) -> Result<()> {
    let logical_size = entry.get("size").and_then(Value::as_u64).context("invalid-backup-file-layout")?;
    let _ = i64::try_from(logical_size).map_err(|_| anyhow::anyhow!("invalid-backup-file-layout"))?;
    let chunks = entry.get("chunks").and_then(Value::as_array).context("invalid-backup-chunk")?;
    let mut previous_end = 0u64;
    for chunk in chunks {
        let digest = chunk.get("hash").and_then(Value::as_str).context("invalid-backup-chunk")?;
        let size = chunk.get("size").and_then(Value::as_u64).context("invalid-backup-chunk")?;
        let offset = chunk.get("offset").and_then(Value::as_u64).context("invalid-backup-chunk")?;
        let end = offset.checked_add(size).context("invalid-backup-file-layout")?;
        if digest.len() != 64
            || !digest.bytes().all(|b| b.is_ascii_hexdigit())
            || size == 0
            || size > MAX_CHUNK_BYTES as u64
            || offset < previous_end
            || end > logical_size
        {
            bail!("invalid-backup-file-layout")
        }
        previous_end = end;
    }
    Ok(())
}
fn validate_restore_topology(manifest: &Value, format: i64) -> Result<()> {
    let files = manifest["files"].as_array().context("invalid-backup-manifest")?;
    let directories: &[Value] = if format >= 3 {
        manifest["directories"].as_array().context("invalid-backup-manifest")?.as_slice()
    } else {
        &[]
    };
    if files.len().checked_add(directories.len()).map_or(true, |count| count > MAX_RESTORE_ENTRIES) {
        bail!("backup-manifest-too-many-entries")
    }
    let mut file_paths = BTreeSet::new();
    let mut directory_paths = BTreeSet::new();
    let mut seen_files = BTreeMap::<String, &Value>::new();
    for entry in directories {
        let path = entry["path"].as_str().context("invalid-backup-path")?;
        let _ = safe_restore_path(path)?;
        if !directory_paths.insert(path.to_owned()) {
            bail!("invalid-backup-path-topology")
        }
    }
    for entry in files {
        let path = entry["path"].as_str().context("invalid-backup-path")?;
        let _ = safe_restore_path(path)?;
        if !file_paths.insert(path.to_owned()) || directory_paths.contains(path) {
            bail!("invalid-backup-path-topology")
        }
        if format >= 3 {
            validate_v3_file_layout(entry)?;
            if let Some(link_value) = entry.get("hardlink_to") {
                if !link_value.is_null() {
                    let link = link_value.as_str().context("invalid-backup-hardlink")?;
                    let _ = safe_restore_path(link)?;
                    if link == path {
                        bail!("invalid-backup-hardlink")
                    }
                    let target = *seen_files.get(link).context("invalid-backup-hardlink")?;
                    if target.get("hardlink_to").is_some_and(|value| !value.is_null()) {
                        bail!("invalid-backup-hardlink")
                    }
                    for key in ["mode", "uid", "gid", "mtime_sec", "mtime_nsec", "xattrs", "size", "chunks"] {
                        if entry.get(key) != target.get(key) {
                            bail!("invalid-backup-hardlink")
                        }
                    }
                }
            }
        }
        seen_files.insert(path.to_owned(), entry);
    }
    for path in file_paths.iter().chain(directory_paths.iter()) {
        for prefix in path_prefixes(path)? {
            if file_paths.contains(&prefix) {
                bail!("invalid-backup-path-topology")
            }
        }
    }
    Ok(())
}
fn create_candidate(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    builder.create(path)?;
    Ok(())
}
fn restore_dir_signature(path: &Path, error: &'static str) -> Result<Option<(u64, u64, i64, i64)>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(anyhow::anyhow!(error));
            }
            Ok(Some((meta.dev(), meta.ino(), meta.mtime(), meta.mtime_nsec())))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn restore_dir_identity(path: &Path, error: &'static str) -> Result<Option<(u64, u64)>> {
    Ok(restore_dir_signature(path, error)?.map(|signature| (signature.0, signature.1)))
}
fn real_restore_dir(path: &Path, error: &'static str) -> Result<bool> {
    Ok(restore_dir_identity(path, error)?.is_some())
}
fn remove_candidate(path: &Path) -> Result<()> {
    if !real_restore_dir(path, "invalid-restore-candidate")? {
        return Ok(());
    }
    fs::remove_dir_all(path)?;
    Ok(())
}
fn clone_preserved_entry(source: &Path, target: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(source)?;
    if meta.file_type().is_symlink() {
        bail!("backup-internal-state-unsafe")
    }
    if meta.is_file() {
        let (mode, uid, gid, mtime_sec, mtime_nsec, xattrs, _, _) = copy_regular_file(source, target, &meta)?;
        set_owner(target, uid, gid)?;
        fs::set_permissions(target, fs::Permissions::from_mode(mode))?;
        apply_managed_xattrs(target, false, &xattrs_value(&xattrs))?;
        set_mtime(target, mtime_sec, mtime_nsec)?;
        return Ok(());
    }
    if !meta.is_dir() {
        bail!("backup-internal-state-unsafe")
    }
    let xattrs = source_xattrs(source, &meta, true)?;
    fs::create_dir(target)?;
    let mut entries = fs::read_dir(source)?.collect::<std::result::Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        clone_preserved_entry(&entry.path(), &target.join(entry.file_name()))?
    }
    set_owner(target, meta.uid(), meta.gid())?;
    fs::set_permissions(target, fs::Permissions::from_mode(meta.mode() & 0o7777))?;
    apply_managed_xattrs(target, true, &xattrs_value(&xattrs))?;
    set_mtime(target, meta.mtime(), meta.mtime_nsec())?;
    Ok(())
}
fn preserve_scope_internal(live: &Path, candidate: &Path) -> Result<()> {
    let mut entries = fs::read_dir(live)?.collect::<std::result::Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if !scope_internal_name(entry.file_name().as_os_str()) {
            continue;
        }
        let target = candidate.join(entry.file_name());
        match fs::symlink_metadata(&target) {
            Ok(_) => bail!("backup-manifest-includes-internal-scope-state"),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        clone_preserved_entry(&entry.path(), &target)?
    }
    Ok(())
}
fn restore_lock(root: &Path) -> Result<File> {
    let path = root
        .parent()
        .context("invalid-restore-root")?
        .join(format!(".{}.restore.lock", root.file_name().unwrap_or_default().to_string_lossy()));
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| anyhow::anyhow!("unsafe-restore-lock"))?;
    let meta = f.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        bail!("unsafe-restore-lock")
    }
    let rc = unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&f), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        bail!("restore-in-progress")
    };
    Ok(f)
}
fn unlock(file: &File) {
    unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(file), libc::LOCK_UN) };
}
fn journal_path(root: &Path) -> PathBuf {
    root.parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".shnas-restore-{}.json", root.file_name().unwrap_or_default().to_string_lossy()))
}
fn journal_entry_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}
fn write_journal(path: &Path, value: &Value) -> Result<()> {
    let parent = path.parent().context("invalid-restore-journal")?;
    let temp = parent.join(format!(
        ".{}.{}.new",
        path.file_name().unwrap_or_default().to_string_lossy(),
        uuid::Uuid::new_v4().simple()
    ));
    let result = (|| -> Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&temp)?;
        f.write_all(&canonical(value))?;
        f.sync_all()?;
        fs::rename(&temp, path)?;
        fsync_dir(parent)?;
        Ok(())
    })();
    let _ = fs::remove_file(&temp);
    result
}
fn read_journal(path: &Path, root: &Path) -> Result<Value> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| anyhow::anyhow!("invalid-restore-journal"))?;
    let meta = f.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        bail!("invalid-restore-journal")
    }
    let v: Value = serde_json::from_reader(f)?;
    let o = v.as_object().context("invalid-restore-journal")?;
    let version = v["version"].as_i64().context("invalid-restore-journal")?;
    if !matches!(v["state"].as_str(), Some("prepared" | "old_moved" | "committed")) {
        bail!("invalid-restore-journal")
    };
    match version {
        1 if o.len() == 5 => {}
        2 if o.len() == 13 => {
            for field in ["root_dev", "root_ino", "staged_dev", "staged_ino"] {
                if v[field].as_u64().is_none() {
                    bail!("invalid-restore-journal")
                }
            }
            for field in ["root_mtime_sec", "root_mtime_nsec", "staged_mtime_sec", "staged_mtime_nsec"] {
                if v[field].as_i64().is_none() {
                    bail!("invalid-restore-journal")
                }
            }
        }
        _ => bail!("invalid-restore-journal"),
    };
    let jr = PathBuf::from(v["root"].as_str().context("invalid-restore-journal")?);
    let staged = PathBuf::from(v["staged"].as_str().context("invalid-restore-journal")?);
    let old = PathBuf::from(v["old"].as_str().context("invalid-restore-journal")?);
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let parent = root.parent().context("invalid-restore-journal")?;
    if jr != root
        || staged.parent() != Some(parent)
        || old.parent() != Some(parent)
        || jr == staged
        || jr == old
        || staged == old
    {
        bail!("invalid-restore-journal")
    };
    let prefix = format!(".{}.restore-old-", root.file_name().unwrap_or_default().to_string_lossy());
    let name = old.file_name().and_then(|v| v.to_str()).unwrap_or("");
    if !name.starts_with(&prefix)
        || name.len() != prefix.len() + 32
        || !name[prefix.len()..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        bail!("invalid-restore-journal")
    };
    Ok(v)
}
fn journal_signatures(record: &Value) -> Result<Option<((u64, u64, i64, i64), (u64, u64, i64, i64))>> {
    if record["version"].as_i64() == Some(1) {
        return Ok(None);
    }
    if record["version"].as_i64() != Some(2) {
        bail!("invalid-restore-journal")
    }
    Ok(Some((
        (
            record["root_dev"].as_u64().context("invalid-restore-journal")?,
            record["root_ino"].as_u64().context("invalid-restore-journal")?,
            record["root_mtime_sec"].as_i64().context("invalid-restore-journal")?,
            record["root_mtime_nsec"].as_i64().context("invalid-restore-journal")?,
        ),
        (
            record["staged_dev"].as_u64().context("invalid-restore-journal")?,
            record["staged_ino"].as_u64().context("invalid-restore-journal")?,
            record["staged_mtime_sec"].as_i64().context("invalid-restore-journal")?,
            record["staged_mtime_nsec"].as_i64().context("invalid-restore-journal")?,
        ),
    )))
}

pub fn recover_restore<F>(root: &Path, mut fenced: F) -> Result<String>
where
    F: FnMut() -> Result<()>,
{
    fenced()?;
    let lock = restore_lock(root)?;
    let result = (|| -> Result<String> {
        let journal = journal_path(root);
        if !journal_entry_exists(&journal)? {
            return Ok("none".into());
        }
        let mut record = read_journal(&journal, root)?;
        let old = PathBuf::from(record["old"].as_str().unwrap());
        let staged = PathBuf::from(record["staged"].as_str().unwrap());
        let root_signature = restore_dir_signature(root, "unsafe-restore-generation")?;
        let old_signature = restore_dir_signature(&old, "unsafe-restore-generation")?;
        let staged_signature = restore_dir_signature(&staged, "unsafe-restore-generation")?;
        let root_identity = root_signature.map(|v| (v.0, v.1));
        let old_identity = old_signature.map(|v| (v.0, v.1));
        let staged_identity = staged_signature.map(|v| (v.0, v.1));
        if let Some((expected_root, expected_staged)) = journal_signatures(&record)? {
            let expected_root_identity = (expected_root.0, expected_root.1);
            let expected_staged_identity = (expected_staged.0, expected_staged.1);
            match record["state"].as_str().unwrap() {
                "prepared" => {
                    if staged_signature != Some(expected_staged) {
                        bail!("restore-generation-changed")
                    }
                    match (root_signature, old_signature) {
                        (Some(actual), None) if actual == expected_root => {}
                        (None, Some(actual)) if actual == expected_root => {
                            fs::rename(&old, root)?;
                            fsync_dir(root.parent().unwrap())?
                        }
                        _ => bail!("restore-generation-changed"),
                    };
                    remove_candidate(&staged)?;
                    fs::remove_file(&journal)?;
                    fsync_dir(root.parent().unwrap())?;
                    return Ok("rolled-back".into());
                }
                "old_moved" => {
                    if old_signature != Some(expected_root) {
                        bail!("restore-generation-changed")
                    }
                    if root_signature == Some(expected_staged) && staged_signature.is_none() {
                        record["state"] = json!("committed");
                        write_journal(&journal, &record)?;
                        return Ok("completed".into());
                    }
                    if root_signature.is_none()
                        && (staged_signature == Some(expected_staged) || staged_signature.is_none())
                    {
                        fs::rename(&old, root)?;
                        fsync_dir(root.parent().unwrap())?;
                        remove_candidate(&staged)?;
                        fs::remove_file(&journal)?;
                        fsync_dir(root.parent().unwrap())?;
                        return Ok("rolled-back".into());
                    }
                    bail!("restore-generation-changed")
                }
                "committed" => {
                    if root_identity != Some(expected_staged_identity)
                        || staged_identity.is_some()
                        || old_signature.is_some_and(|actual| actual != expected_root)
                    {
                        bail!("restore-generation-changed")
                    }
                    return Ok("completed".into());
                }
                _ => bail!("invalid-restore-journal"),
            }
        }
        let root_exists = root_identity.is_some();
        let old_exists = old_identity.is_some();
        let staged_exists = staged_identity.is_some();
        match record["state"].as_str().unwrap() {
            "prepared" | "old_moved" => {
                if record["state"] == "old_moved" && root_exists && old_exists && !staged_exists {
                    record["state"] = json!("committed");
                    write_journal(&journal, &record)?;
                    return Ok("completed".into());
                }
                if !root_exists && old_exists {
                    fs::rename(&old, root)?;
                    fsync_dir(root.parent().unwrap())?;
                } else if root_exists && old_exists {
                    bail!("restore-recovery-ambiguous")
                };
                remove_candidate(&staged)?;
                fs::remove_file(&journal)?;
                fsync_dir(root.parent().unwrap())?;
                Ok("rolled-back".into())
            }
            "committed" => {
                if !root_exists {
                    bail!("restore-committed-root-missing")
                };
                Ok("completed".into())
            }
            _ => bail!("invalid-restore-journal"),
        }
    })();
    unlock(&lock);
    result
}
pub fn finalize_restore<F>(root: &Path, mut fenced: F) -> Result<String>
where
    F: FnMut() -> Result<()>,
{
    fenced()?;
    let lock = restore_lock(root)?;
    let result = (|| -> Result<String> {
        let journal = journal_path(root);
        if !journal_entry_exists(&journal)? {
            bail!("restore-finalize-not-required")
        };
        let record = read_journal(&journal, root)?;
        if record["state"] != "committed" {
            bail!("restore-not-finalizable")
        };
        let old = PathBuf::from(record["old"].as_str().unwrap());
        let staged = PathBuf::from(record["staged"].as_str().unwrap());
        let root_identity = restore_dir_identity(root, "restore-not-finalizable")?;
        let old_signature = restore_dir_signature(&old, "unsafe-restore-generation")?;
        let old_identity = old_signature.map(|v| (v.0, v.1));
        let staged_identity = restore_dir_identity(&staged, "unsafe-restore-generation")?;
        if let Some((expected_root, expected_staged)) = journal_signatures(&record)? {
            let expected_staged_identity = (expected_staged.0, expected_staged.1);
            if root_identity != Some(expected_staged_identity)
                || staged_identity.is_some()
                || old_signature.is_some_and(|actual| actual != expected_root)
            {
                bail!("restore-generation-changed")
            }
        } else if root_identity.is_none() {
            bail!("restore-not-finalizable")
        };
        if old_identity.is_some() {
            remove_candidate(&old)?;
            fsync_dir(root.parent().unwrap())?
        }
        fs::remove_file(&journal)?;
        fsync_dir(root.parent().unwrap())?;
        Ok("finalized".into())
    })();
    unlock(&lock);
    result
}
pub fn recover_and_finalize_restore<F>(root: &Path, mut fenced: F) -> Result<String>
where
    F: FnMut() -> Result<()>,
{
    let recovered = recover_restore(root, || fenced())?;
    if recovered == "completed" { finalize_restore(root, || fenced()) } else { Ok(recovered) }
}
fn cutover<F>(root: &Path, staged: &Path, mut fenced: F) -> Result<String>
where
    F: FnMut() -> Result<()>,
{
    fenced()?;
    if root.parent() != staged.parent() || root == staged {
        bail!("restore-root-and-staged-directory-required")
    };
    let root_signature = restore_dir_signature(root, "restore-generation-changed")?
        .context("restore-root-and-staged-directory-required")?;
    let staged_signature = restore_dir_signature(staged, "restore-generation-changed")?
        .context("restore-root-and-staged-directory-required")?;
    let journal = journal_path(root);
    if journal_entry_exists(&journal)? {
        bail!("restore-recovery-required")
    };
    fsync_tree(staged)?;
    fenced()?;
    if restore_dir_signature(root, "restore-generation-changed")? != Some(root_signature)
        || restore_dir_signature(staged, "restore-generation-changed")? != Some(staged_signature)
    {
        bail!("restore-generation-changed")
    };
    let old = root.parent().unwrap().join(format!(
        ".{}.restore-old-{}",
        root.file_name().unwrap_or_default().to_string_lossy(),
        uuid::Uuid::new_v4().simple()
    ));
    let mut record = json!({"version":2,"state":"prepared","root":root.to_string_lossy(),"staged":staged.to_string_lossy(),"old":old.to_string_lossy(),"root_dev":root_signature.0,"root_ino":root_signature.1,"root_mtime_sec":root_signature.2,"root_mtime_nsec":root_signature.3,"staged_dev":staged_signature.0,"staged_ino":staged_signature.1,"staged_mtime_sec":staged_signature.2,"staged_mtime_nsec":staged_signature.3});
    write_journal(&journal, &record)?;
    fs::rename(root, &old)?;
    fsync_dir(root.parent().unwrap())?;
    record["state"] = json!("old_moved");
    write_journal(&journal, &record)?;
    if let Err(e) = fs::rename(staged, root) {
        let _ = fs::rename(&old, root);
        let _ = fs::remove_file(&journal);
        let _ = fsync_dir(root.parent().unwrap());
        return Err(e.into());
    }
    fsync_dir(root.parent().unwrap())?;
    record["state"] = json!("committed");
    write_journal(&journal, &record)?;
    Ok("committed".into())
}

fn restore_mode(value: &Value) -> Result<u32> {
    let mode = value.as_u64().context("invalid-backup-manifest")?;
    if mode > 0o7777 {
        bail!("invalid-backup-manifest")
    }
    Ok(mode as u32)
}
fn restore_owner(value: &Value) -> Result<u32> {
    let owner = value.as_u64().context("invalid-backup-manifest")?;
    u32::try_from(owner).map_err(|_| anyhow::anyhow!("invalid-backup-manifest"))
}
fn restore_mtime(seconds: &Value, nanos: &Value) -> Result<(i64, i64)> {
    let seconds = seconds.as_i64().context("invalid-backup-manifest")?;
    let nanos = nanos.as_i64().context("invalid-backup-manifest")?;
    if !(0..1_000_000_000).contains(&nanos) {
        bail!("invalid-backup-manifest")
    }
    Ok((seconds, nanos))
}
fn manifest_inventory(manifest: &Value, format: i64) -> Result<Value> {
    if format >= 3 {
        let root_mode = manifest.get("root_mode").context("invalid-backup-manifest")?.clone();
        let root_uid = manifest.get("root_uid").context("invalid-backup-manifest")?.clone();
        let root_gid = manifest.get("root_gid").context("invalid-backup-manifest")?.clone();
        let root_mtime_sec = manifest.get("root_mtime_sec").context("invalid-backup-manifest")?.clone();
        let root_mtime_nsec = manifest.get("root_mtime_nsec").context("invalid-backup-manifest")?.clone();
        let root_xattrs = manifest.get("root_xattrs").context("invalid-backup-manifest")?.clone();
        let directories = manifest.get("directories").context("invalid-backup-manifest")?.clone();
        let files = manifest.get("files").context("invalid-backup-manifest")?.clone();
        let logical_metadata = manifest.get("logical_metadata").context("invalid-backup-manifest")?.clone();
        Ok(
            json!({"root_mode":root_mode,"root_uid":root_uid,"root_gid":root_gid,"root_mtime_sec":root_mtime_sec,"root_mtime_nsec":root_mtime_nsec,"root_xattrs":root_xattrs,"directories":directories,"files":files,"logical_metadata":logical_metadata}),
        )
    } else {
        Ok(manifest.get("files").context("invalid-backup-manifest")?.clone())
    }
}
/// Whether the file contents of this backup can be opened with `kek`.
pub fn made_with(manifest: &Value, kek: &[u8]) -> bool {
    manifest["kek_ref"].as_str().is_some_and(|reference| bool::from(reference.as_bytes().ct_eq(sha(kek).as_bytes())))
}
pub fn manifest_stats(manifest: &Value) -> Result<(i64, i64, i64)> {
    let format = manifest["version"].as_i64().context("invalid-backup-manifest")?;
    let files = manifest["files"].as_array().context("invalid-backup-manifest")?;
    let mut bytes = 0u64;
    for entry in files {
        if format >= 3 {
            validate_v3_file_layout(entry)?;
            bytes = bytes
                .checked_add(entry["size"].as_u64().context("invalid-backup-file-layout")?)
                .context("backup-size-overflow")?;
        } else {
            for chunk in entry["chunks"].as_array().context("invalid-backup-chunk")? {
                bytes = bytes
                    .checked_add(chunk["size"].as_u64().context("invalid-backup-chunk")?)
                    .context("backup-size-overflow")?;
            }
        }
    }
    let logical = i64::try_from(bytes).map_err(|_| anyhow::anyhow!("backup-size-overflow"))?;
    Ok((files.len() as i64, logical, format))
}
fn manifest_chunk_objects(manifest: &Value) -> Result<BTreeSet<String>> {
    let format = manifest["version"].as_i64().context("invalid-backup-manifest")?;
    if !matches!(format, 1 | 2 | FORMAT_VERSION) {
        bail!("invalid-backup-manifest")
    }
    let inventory = manifest_inventory(manifest, format)?;
    if sha(&canonical(&inventory)) != manifest["inventory_hash"].as_str().unwrap_or("") {
        bail!("backup-manifest-hash-mismatch")
    }
    if format >= 3 {
        validate_restore_topology(manifest, format)?;
    }
    let generation = manifest
        .get("kek_generation")
        .and_then(Value::as_str)
        .or_else(|| manifest.get("kek_ref").and_then(Value::as_str))
        .unwrap_or("");
    if format >= 2 && (generation.len() != 64 || !generation.bytes().all(|b| b.is_ascii_hexdigit())) {
        bail!("invalid-backup-manifest")
    }
    let mut chunks = BTreeSet::new();
    for entry in manifest["files"].as_array().context("invalid-backup-manifest")? {
        for chunk in entry["chunks"].as_array().context("invalid-backup-chunk")? {
            let digest = chunk["hash"].as_str().context("invalid-backup-chunk")?;
            if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
                bail!("invalid-backup-chunk")
            };
            chunks.insert(if format >= 2 {
                format!("chunks/{generation}/{digest}")
            } else {
                format!("chunks/{digest}")
            });
        }
    }
    Ok(chunks)
}

async fn restore_backup_at<F>(
    target_location: &str,
    repository: Option<&str>,
    expected_source: Option<(&str, &str)>,
    id: &str,
    destination: &Path,
    keyring: &BTreeMap<i64, Vec<u8>>,
    kek: &[u8],
    verify_only: bool,
    mut fenced: F,
) -> Result<String>
where
    F: FnMut() -> Result<()>,
{
    if !valid_snapshot(id) {
        bail!("invalid-snapshot-id")
    }
    if kek.len() < 32 {
        bail!("invalid-injected-kek")
    }
    if let Some(repository) = repository {
        if !valid_repository(repository) {
            bail!("invalid-backup-repository")
        }
    }
    let target = BackupTarget::new(target_location)?;
    let manifest = read_manifest_at(&target, repository, id, keyring).await?;
    let format = manifest["version"].as_i64().context("invalid-backup-manifest")?;
    if let Some((scope, owner)) = expected_source {
        let source = manifest.get("source").and_then(Value::as_object).context("backup-source-identity-missing")?;
        if source.get("repository_id").and_then(Value::as_str) != repository
            || source.get("scope").and_then(Value::as_str) != Some(scope)
            || source.get("owner_id").and_then(Value::as_str) != Some(owner)
        {
            bail!("backup-source-identity-mismatch")
        }
    }
    let reference = manifest["kek_ref"].as_str().context("invalid-backup-manifest")?;
    let generation = sha(kek);
    if !bool::from(reference.as_bytes().ct_eq(generation.as_bytes())) {
        bail!("backup-kek-mismatch")
    }
    let manifest_generation = manifest.get("kek_generation").and_then(Value::as_str).unwrap_or(reference);
    if manifest_generation.len() != 64 || !manifest_generation.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("invalid-backup-manifest")
    }
    let inventory = manifest_inventory(&manifest, format)?;
    if sha(&canonical(&inventory)) != manifest["inventory_hash"].as_str().unwrap_or("") {
        bail!("backup-manifest-hash-mismatch")
    }
    validate_restore_topology(&manifest, format)?;
    let requested_destination_meta =
        fs::symlink_metadata(destination).map_err(|_| anyhow::anyhow!("restore-root-directory-required"))?;
    if requested_destination_meta.file_type().is_symlink() || !requested_destination_meta.is_dir() {
        bail!("restore-root-directory-required")
    }
    let destination_path =
        destination.canonicalize().map_err(|_| anyhow::anyhow!("restore-root-directory-required"))?;
    let destination_meta =
        fs::symlink_metadata(&destination_path).map_err(|_| anyhow::anyhow!("restore-root-directory-required"))?;
    if destination_meta.file_type().is_symlink() || !destination_meta.is_dir() {
        bail!("restore-root-directory-required")
    }
    if destination_meta.dev() != requested_destination_meta.dev()
        || destination_meta.ino() != requested_destination_meta.ino()
    {
        bail!("restore-root-changed")
    }
    let destination_identity = (destination_meta.dev(), destination_meta.ino());
    let legacy_owner = (destination_meta.uid(), destination_meta.gid());
    fenced()?;
    let lock = restore_lock(&destination_path)?;
    let candidate = restore_candidate(&destination_path);
    let result = async {
        remove_candidate(&candidate)?;
        create_candidate(&candidate)?;
        let restore = (async {
            let mut directory_metadata = Vec::<(PathBuf, u32, u32, u32, i64, i64, Value)>::new();
            if format >= 3 {
                let root_mode = restore_mode(&manifest["root_mode"])?;
                let root_uid = restore_owner(&manifest["root_uid"])?;
                let root_gid = restore_owner(&manifest["root_gid"])?;
                let (root_mtime_sec, root_mtime_nsec) =
                    restore_mtime(&manifest["root_mtime_sec"], &manifest["root_mtime_nsec"])?;
                let root_xattrs = manifest.get("root_xattrs").context("invalid-backup-manifest")?.clone();
                let _ = decode_xattrs(&root_xattrs, true)?;
                fs::set_permissions(&candidate, fs::Permissions::from_mode(0o700))?;
                for entry in manifest["directories"].as_array().context("invalid-backup-manifest")? {
                    fenced()?;
                    let relative = entry["path"].as_str().context("invalid-backup-path")?;
                    let path = candidate.join(safe_restore_path(relative)?);
                    fs::create_dir_all(&path)?;
                    let mode = restore_mode(&entry["mode"])?;
                    let uid = restore_owner(&entry["uid"])?;
                    let gid = restore_owner(&entry["gid"])?;
                    let (mtime_sec, mtime_nsec) = restore_mtime(&entry["mtime_sec"], &entry["mtime_nsec"])?;
                    let xattrs = entry.get("xattrs").context("invalid-backup-manifest")?.clone();
                    let _ = decode_xattrs(&xattrs, true)?;
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
                    directory_metadata.push((path, mode, uid, gid, mtime_sec, mtime_nsec, xattrs));
                }
                directory_metadata.push((
                    candidate.clone(),
                    root_mode,
                    root_uid,
                    root_gid,
                    root_mtime_sec,
                    root_mtime_nsec,
                    root_xattrs,
                ));
            }
            for entry in manifest["files"].as_array().context("invalid-backup-manifest")? {
                fenced()?;
                let relative = entry["path"].as_str().context("invalid-backup-path")?;
                let output = candidate.join(safe_restore_path(relative)?);
                if let Some(parent) = output.parent() {
                    fs::create_dir_all(parent)?
                }
                let hardlink_to = if format >= 3 { entry.get("hardlink_to").and_then(Value::as_str) } else { None };
                if let Some(link) = hardlink_to {
                    let source_output = candidate.join(safe_restore_path(link)?);
                    let source_meta =
                        fs::symlink_metadata(&source_output).map_err(|_| anyhow::anyhow!("invalid-backup-hardlink"))?;
                    if source_meta.file_type().is_symlink() || !source_meta.is_file() {
                        bail!("invalid-backup-hardlink")
                    }
                    fs::hard_link(&source_output, &output)?;
                } else {
                    let mut writer = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&output)?;
                    if format >= 3 {
                        writer.set_len(entry["size"].as_u64().context("invalid-backup-file-layout")?)?;
                    }
                    for chunk in entry["chunks"].as_array().context("invalid-backup-chunk")? {
                        fenced()?;
                        let digest = chunk["hash"].as_str().context("invalid-backup-chunk")?;
                        let size = chunk["size"].as_u64().context("invalid-backup-chunk")? as usize;
                        if digest.len() != 64
                            || !digest.bytes().all(|b| b.is_ascii_hexdigit())
                            || size == 0
                            || size > MAX_CHUNK_BYTES
                        {
                            bail!("invalid-backup-chunk")
                        }
                        if format >= 3 {
                            writer.seek(SeekFrom::Start(
                                chunk["offset"].as_u64().context("invalid-backup-file-layout")?,
                            ))?;
                        }
                        let relative_name = if format >= 2 {
                            format!("chunks/{manifest_generation}/{digest}")
                        } else {
                            format!("chunks/{digest}")
                        };
                        let name = backup_object(repository, &relative_name)?;
                        let raw = match target.get(&name, MAX_CHUNK_OBJECT_BYTES).await {
                            Ok(raw) => raw,
                            Err(error) if error.to_string() == "backup-object-missing" => bail!("backup-chunk-missing"),
                            Err(error) => return Err(error),
                        };
                        let envelope: Value =
                            serde_json::from_slice(&raw).map_err(|_| anyhow::anyhow!("backup-chunk-corrupt"))?;
                        let aad = chunk_aad(
                            format,
                            if format >= 2 { Some(manifest_generation) } else { None },
                            digest,
                            repository,
                        );
                        let chunk_key = hmac_key(kek, digest)?;
                        let plain = decrypt(
                            &chunk_key,
                            &unb64(&envelope["n"])?,
                            &unb64(&envelope["c"])?,
                            &unb64(&envelope["t"])?,
                            &aad,
                        )?;
                        if plain.len() != size || sha(&plain) != digest {
                            bail!("backup-content-hash-mismatch")
                        };
                        writer.write_all(&plain)?;
                    }
                    writer.sync_all()?;
                    drop(writer);
                }
                if format >= 3 {
                    let uid = restore_owner(&entry["uid"])?;
                    let gid = restore_owner(&entry["gid"])?;
                    let (mtime_sec, mtime_nsec) = restore_mtime(&entry["mtime_sec"], &entry["mtime_nsec"])?;
                    let xattrs = entry.get("xattrs").context("invalid-backup-manifest")?;
                    set_owner(&output, uid, gid)?;
                    fs::set_permissions(&output, fs::Permissions::from_mode(restore_mode(&entry["mode"])?))?;
                    apply_managed_xattrs(&output, false, xattrs)?;
                    set_mtime(&output, mtime_sec, mtime_nsec)?;
                } else {
                    set_owner(&output, legacy_owner.0, legacy_owner.1)?;
                }
            }
            if format < 3 {
                for entry in WalkDir::new(&candidate).follow_links(false) {
                    let entry = entry?;
                    if entry.file_type().is_symlink() {
                        bail!("invalid-restore-candidate")
                    }
                    if entry.file_type().is_dir() {
                        set_owner(entry.path(), legacy_owner.0, legacy_owner.1)?;
                    }
                }
            }
            fenced()?;
            if !verify_only && expected_source.is_some() {
                preserve_scope_internal(&destination_path, &candidate)?;
            }
            if format >= 3 {
                directory_metadata.sort_by_key(|(path, _, _, _, _, _, _)| std::cmp::Reverse(path.components().count()));
                for (path, mode, uid, gid, mtime_sec, mtime_nsec, xattrs) in directory_metadata {
                    set_owner(&path, uid, gid)?;
                    fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
                    apply_managed_xattrs(&path, true, &xattrs)?;
                    set_mtime(&path, mtime_sec, mtime_nsec)?;
                }
            }
            fenced()?;
            fsync_tree(&candidate)?;
            if verify_only {
                remove_candidate(&candidate)?;
                Ok("verified".to_owned())
            } else {
                let current =
                    fs::symlink_metadata(&destination_path).map_err(|_| anyhow::anyhow!("restore-root-changed"))?;
                if current.file_type().is_symlink()
                    || !current.is_dir()
                    || current.dev() != destination_identity.0
                    || current.ino() != destination_identity.1
                {
                    bail!("restore-root-changed")
                }
                cutover(&destination_path, &candidate, &mut fenced)
            }
        })
        .await;
        if restore.is_err() {
            let _ = remove_candidate(&candidate);
        }
        restore
    }
    .await;
    unlock(&lock);
    result
}
pub async fn restore_backup<F>(
    target_location: &str,
    id: &str,
    destination: &Path,
    keyring: &BTreeMap<i64, Vec<u8>>,
    kek: &[u8],
    verify_only: bool,
    fenced: F,
) -> Result<String>
where
    F: FnMut() -> Result<()>,
{
    restore_backup_at(target_location, None, None, id, destination, keyring, kek, verify_only, fenced).await
}
pub async fn restore_repository_backup<F>(
    target_location: &str,
    repository: &str,
    id: &str,
    destination: &Path,
    keyring: &BTreeMap<i64, Vec<u8>>,
    kek: &[u8],
    verify_only: bool,
    fenced: F,
) -> Result<String>
where
    F: FnMut() -> Result<()>,
{
    restore_backup_at(target_location, Some(repository), None, id, destination, keyring, kek, verify_only, fenced).await
}
pub async fn restore_scoped_repository_backup<F>(
    target_location: &str,
    repository: &str,
    scope: &str,
    source_owner: &str,
    id: &str,
    destination: &Path,
    keyring: &BTreeMap<i64, Vec<u8>>,
    kek: &[u8],
    verify_only: bool,
    fenced: F,
) -> Result<String>
where
    F: FnMut() -> Result<()>,
{
    restore_backup_at(
        target_location,
        Some(repository),
        Some((scope, source_owner)),
        id,
        destination,
        keyring,
        kek,
        verify_only,
        fenced,
    )
    .await
}

fn retention_sets(
    stale_snapshot_ids: &[String],
    retained_snapshot_ids: &[String],
) -> Result<(BTreeSet<String>, BTreeSet<String>)> {
    let stale = stale_snapshot_ids.iter().cloned().collect::<BTreeSet<_>>();
    let retained = retained_snapshot_ids.iter().cloned().collect::<BTreeSet<_>>();
    if stale.len() != stale_snapshot_ids.len()
        || retained.len() != retained_snapshot_ids.len()
        || stale.iter().any(|id| !valid_snapshot(id))
        || retained.iter().any(|id| !valid_snapshot(id))
        || stale.iter().any(|id| retained.contains(id))
    {
        bail!("invalid-backup-retention-set")
    }
    Ok((stale, retained))
}
fn prune_plan_core(repository: &str, stale: &[String], retained: &[String], deletable_chunks: &[String]) -> Value {
    json!({"v":1,"repository":repository,"stale_snapshot_ids":stale,"retained_snapshot_ids":retained,"deletable_chunks":deletable_chunks})
}
fn validate_prune_plan(plan: &Value) -> Result<(String, Vec<String>, Vec<String>, Vec<String>)> {
    let object = plan.as_object().context("invalid-backup-prune-plan")?;
    if object.len() != 6 || object.get("v").and_then(Value::as_i64) != Some(1) {
        bail!("invalid-backup-prune-plan")
    }
    let repository = object.get("repository").and_then(Value::as_str).context("invalid-backup-prune-plan")?.to_owned();
    if !valid_repository(&repository) {
        bail!("invalid-backup-prune-plan")
    }
    let strings = |name: &str| -> Result<Vec<String>> {
        object
            .get(name)
            .and_then(Value::as_array)
            .context("invalid-backup-prune-plan")?
            .iter()
            .map(|value| value.as_str().map(ToOwned::to_owned).context("invalid-backup-prune-plan"))
            .collect()
    };
    let stale = strings("stale_snapshot_ids")?;
    let retained = strings("retained_snapshot_ids")?;
    let chunks = strings("deletable_chunks")?;
    let _ = retention_sets(&stale, &retained)?;
    let unique_chunks = chunks.iter().cloned().collect::<BTreeSet<_>>();
    if unique_chunks.len() != chunks.len() {
        bail!("invalid-backup-prune-plan")
    }
    for relative in &chunks {
        let path = Path::new(relative);
        let mut components = path.components();
        if !matches!(components.next(),Some(Component::Normal(value))if value=="chunks")
            || components.any(|component| !matches!(component, Component::Normal(_)))
        {
            bail!("invalid-backup-prune-plan")
        }
        let _ = backup_object(Some(&repository), relative)?;
    }
    let expected = object.get("plan_hash").and_then(Value::as_str).context("invalid-backup-prune-plan")?;
    let core = prune_plan_core(&repository, &stale, &retained, &chunks);
    if sha(&canonical(&core)) != expected {
        bail!("backup-prune-plan-hash-mismatch")
    }
    Ok((repository, stale, retained, chunks))
}
pub async fn repository_manifest_exists(target_location: &str, repository: &str, snapshot_id: &str) -> Result<bool> {
    if !valid_repository(repository) {
        bail!("invalid-backup-repository")
    }
    if !valid_snapshot(snapshot_id) {
        bail!("invalid-snapshot-id")
    }
    let target = BackupTarget::new(target_location)?;
    target.exists(&backup_object(Some(repository), &format!("manifests/{snapshot_id}"))?).await
}
pub fn empty_repository_prune_plan(
    repository: &str,
    stale_snapshot_ids: &[String],
    retained_snapshot_ids: &[String],
) -> Result<Value> {
    if !valid_repository(repository) {
        bail!("invalid-backup-repository")
    }
    let (stale, retained) = retention_sets(stale_snapshot_ids, retained_snapshot_ids)?;
    let core = prune_plan_core(
        repository,
        &stale.into_iter().collect::<Vec<_>>(),
        &retained.into_iter().collect::<Vec<_>>(),
        &[],
    );
    let mut plan = core;
    plan["plan_hash"] = json!(sha(&canonical(&plan)));
    Ok(plan)
}
pub async fn plan_repository_prune(
    target_location: &str,
    repository: &str,
    stale_snapshot_ids: &[String],
    retained_snapshot_ids: &[String],
    keyring: &BTreeMap<i64, Vec<u8>>,
) -> Result<Value> {
    if !valid_repository(repository) {
        bail!("invalid-backup-repository")
    }
    let (stale, retained) = retention_sets(stale_snapshot_ids, retained_snapshot_ids)?;
    let target = BackupTarget::new(target_location)?;
    let mut retained_chunks = BTreeSet::new();
    for id in &retained {
        let manifest = read_manifest_at(&target, Some(repository), id, keyring).await?;
        retained_chunks.extend(manifest_chunk_objects(&manifest)?);
    }
    let mut stale_chunks = BTreeSet::new();
    for id in &stale {
        let manifest = read_manifest_at(&target, Some(repository), id, keyring).await?;
        stale_chunks.extend(manifest_chunk_objects(&manifest)?);
    }
    let stale_ids = stale.into_iter().collect::<Vec<_>>();
    let retained_ids = retained.into_iter().collect::<Vec<_>>();
    let deletable_chunks = stale_chunks.difference(&retained_chunks).cloned().collect::<Vec<_>>();
    let core = prune_plan_core(repository, &stale_ids, &retained_ids, &deletable_chunks);
    let mut plan = core;
    plan["plan_hash"] = json!(sha(&canonical(&plan)));
    Ok(plan)
}
pub async fn execute_repository_prune_plan(
    target_location: &str,
    plan: &Value,
    protected_snapshot_ids: &[String],
    keyring: &BTreeMap<i64, Vec<u8>>,
) -> Result<Value> {
    let (repository, stale, retained, chunks) = validate_prune_plan(plan)?;
    let (_, protected) = retention_sets(&[], protected_snapshot_ids)?;
    let target = BackupTarget::new(target_location)?;
    let mut protected_chunks = BTreeSet::new();
    for id in &protected {
        let manifest = read_manifest_at(&target, Some(&repository), id, keyring).await?;
        protected_chunks.extend(manifest_chunk_objects(&manifest)?);
    }
    let mut deleted_manifests = 0usize;
    let mut skipped_protected_manifests = 0usize;
    for id in &stale {
        if protected.contains(id) {
            skipped_protected_manifests += 1;
            continue;
        }
        if target.delete(&backup_object(Some(&repository), &format!("manifests/{id}"))?).await? {
            deleted_manifests += 1;
        }
    }
    let mut deleted_chunks = 0usize;
    let mut skipped_protected_chunks = 0usize;
    for relative in &chunks {
        if protected_chunks.contains(relative) {
            skipped_protected_chunks += 1;
            continue;
        }
        if target.delete(&backup_object(Some(&repository), relative)?).await? {
            deleted_chunks += 1;
        }
    }
    Ok(
        json!({"repository":repository,"stale_manifests":stale.len(),"retained_manifests":retained.len(),"protected_manifests":protected.len(),"deleted_manifests":deleted_manifests,"skipped_protected_manifests":skipped_protected_manifests,"candidate_chunks":chunks.len(),"deleted_chunks":deleted_chunks,"skipped_protected_chunks":skipped_protected_chunks,"plan_hash":plan["plan_hash"]}),
    )
}
pub async fn prune_repository_snapshots(
    target_location: &str,
    repository: &str,
    stale_snapshot_ids: &[String],
    retained_snapshot_ids: &[String],
    keyring: &BTreeMap<i64, Vec<u8>>,
) -> Result<Value> {
    let plan =
        plan_repository_prune(target_location, repository, stale_snapshot_ids, retained_snapshot_ids, keyring).await?;
    execute_repository_prune_plan(target_location, &plan, retained_snapshot_ids, keyring).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn http_target_once(response: Vec<u8>) -> BackupTarget {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request).await;
            stream.write_all(&response).await.unwrap();
            let _ = stream.shutdown().await;
        });
        BackupTarget {
            kind: TargetKind::Https(url::Url::parse(&format!("http://{address}/backup")).unwrap()),
            client: BackupTarget::http_client_with_bearer(None).unwrap(),
        }
    }

    async fn stateful_http_object_store() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let objects = Arc::new(tokio::sync::Mutex::new(BTreeMap::<String, Vec<u8>>::new()));
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { break };
                let objects = objects.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut scratch = [0u8; 8192];
                    let header_end = loop {
                        let Ok(read) = stream.read(&mut scratch).await else { return };
                        if read == 0 {
                            return;
                        }
                        request.extend_from_slice(&scratch[..read]);
                        if request.len() > MAX_CHUNK_OBJECT_BYTES + MAX_MANIFEST_OBJECT_BYTES {
                            return;
                        }
                        if let Some(position) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                            break position + 4;
                        }
                    };
                    let header = String::from_utf8_lossy(&request[..header_end]).into_owned();
                    let mut lines = header.split("\r\n");
                    let Some(first) = lines.next() else { return };
                    let mut first = first.split_whitespace();
                    let (method, path) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
                    let mut content_length = 0usize;
                    let mut if_none_match = false;
                    for line in lines {
                        if let Some((name, value)) = line.split_once(':') {
                            if name.eq_ignore_ascii_case("content-length") {
                                content_length = value.trim().parse().unwrap_or(usize::MAX)
                            }
                            if name.eq_ignore_ascii_case("if-none-match") && value.trim() == "*" {
                                if_none_match = true
                            }
                        }
                    }
                    if content_length > MAX_CHUNK_OBJECT_BYTES {
                        return;
                    }
                    while request.len().saturating_sub(header_end) < content_length {
                        let Ok(read) = stream.read(&mut scratch).await else { return };
                        if read == 0 {
                            return;
                        }
                        request.extend_from_slice(&scratch[..read]);
                    }
                    let body = &request[header_end..header_end + content_length];
                    let mut objects = objects.lock().await;
                    let response = match method {
                        "HEAD" => {
                            if let Some(value) = objects.get(path) {
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    value.len()
                                )
                                .into_bytes()
                            } else {
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                            }
                        }
                        "GET" => {
                            if let Some(value) = objects.get(path) {
                                let mut out = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    value.len()
                                )
                                .into_bytes();
                                out.extend_from_slice(value);
                                out
                            } else {
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                            }
                        }
                        "PUT" => {
                            if !if_none_match {
                                b"HTTP/1.1 428 Precondition Required\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                    .to_vec()
                            } else if objects.contains_key(path) {
                                b"HTTP/1.1 412 Precondition Failed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                    .to_vec()
                            } else {
                                objects.insert(path.to_owned(), body.to_vec());
                                b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                            }
                        }
                        "DELETE" => {
                            if objects.remove(path).is_some() {
                                b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                            } else {
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                            }
                        }
                        _ => b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_vec(),
                    };
                    drop(objects);
                    let _ = stream.write_all(&response).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        format!("http://{address}/backup")
    }

    fn test_keys() -> (BTreeMap<i64, Vec<u8>>, Vec<u8>) {
        let mut keys = BTreeMap::new();
        keys.insert(1, vec![0x11; 32]);
        (keys, vec![0x22; 32])
    }

    #[test]
    fn injected_keyring_parser_fails_closed_on_untrusted_shape() {
        let key = B64.encode([0x11; 32]);
        let kek = B64.encode([0x22; 32]);
        let valid = B64.encode(canonical(&json!({"1":key})));
        let (keys, active, parsed_kek) = parse_keyring_material(&valid, Some("1"), &kek).unwrap();
        assert_eq!(keys.get(&1).unwrap().len(), 32);
        assert_eq!(active, 1);
        assert_eq!(parsed_kek.len(), 32);
        assert!(valid_secret_env_reference("NAS_BACKUP_KEYRING"));
        assert!(!valid_secret_env_reference("nas_backup_keyring"));
        assert!(!valid_secret_env_reference(""));
        assert!(!valid_secret_env_reference(&format!("A{}", "B".repeat(128))));
        assert_eq!(
            parse_keyring_material(&valid, Some("abc"), &kek).unwrap_err().to_string(),
            "invalid-backup-key-version"
        );
        assert_eq!(
            parse_keyring_material(&valid, Some("0"), &kek).unwrap_err().to_string(),
            "invalid-backup-key-version"
        );
        let alias = B64.encode(canonical(&json!({"01":B64.encode([0x11;32])})));
        assert_eq!(parse_keyring_material(&alias, Some("1"), &kek).unwrap_err().to_string(), "invalid-backup-keyring");
        let short_key = B64.encode(canonical(&json!({"1":B64.encode([0x11;31])})));
        assert_eq!(
            parse_keyring_material(&short_key, Some("1"), &kek).unwrap_err().to_string(),
            "invalid-backup-keyring"
        );
        let empty = B64.encode(canonical(&json!({})));
        assert_eq!(parse_keyring_material(&empty, Some("1"), &kek).unwrap_err().to_string(), "invalid-backup-keyring");
        let mut many = serde_json::Map::new();
        for version in 1..=(MAX_KEYRING_ENTRIES + 1) {
            many.insert(version.to_string(), json!(B64.encode([0x11; 32])));
        }
        let many = B64.encode(canonical(&Value::Object(many)));
        assert_eq!(parse_keyring_material(&many, Some("1"), &kek).unwrap_err().to_string(), "invalid-backup-keyring");
        assert_eq!(
            parse_keyring_material(&"A".repeat(MAX_KEYRING_ENCODED_BYTES + 1), Some("1"), &kek)
                .unwrap_err()
                .to_string(),
            "invalid-backup-keyring"
        );
        assert_eq!(
            parse_keyring_material(&valid, Some("1"), &B64.encode([0x22; 31])).unwrap_err().to_string(),
            "invalid-injected-kek"
        );
        assert_eq!(
            parse_keyring_material(&valid, Some("1"), &B64.encode([0x22; 65])).unwrap_err().to_string(),
            "invalid-injected-kek"
        );
    }

    #[tokio::test]
    async fn local_backup_round_trip_verifies_and_restores() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let restored = temporary.path().join("restored");
        fs::create_dir_all(source.join("nested")).expect("source directories");
        fs::write(source.join("hello.txt"), b"hello backup").expect("hello file");
        fs::write(source.join("nested").join("unicode-한글.bin"), vec![0x5a; 256 * 1024]).expect("nested file");
        {
            let conn = Connection::open(source.join("state.db")).expect("sqlite source");
            conn.execute_batch("CREATE TABLE sample(id INTEGER PRIMARY KEY, value TEXT); INSERT INTO sample(value) VALUES('consistent');").expect("sqlite data");
        }
        fs::create_dir(&restored).expect("restore root");
        fs::write(restored.join("old.txt"), b"old generation").expect("old root content");
        let (keys, kek) = test_keys();

        let id = create_backup(
            &source,
            target.to_str().unwrap(),
            &keys,
            1,
            &kek,
            Some("phase0-roundtrip"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("create backup");
        assert_eq!(id, "phase0-roundtrip");

        let verified = restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, true, || Ok(()))
            .await
            .expect("verify backup");
        assert_eq!(verified, "verified");
        assert_eq!(fs::read(restored.join("old.txt")).expect("verify keeps root"), b"old generation");

        let committed = restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, false, || Ok(()))
            .await
            .expect("restore backup");
        assert_eq!(committed, "committed");
        assert_eq!(fs::read(restored.join("hello.txt")).expect("restored hello"), b"hello backup");
        assert_eq!(
            fs::read(restored.join("nested").join("unicode-한글.bin")).expect("restored nested").len(),
            256 * 1024
        );
        let conn = Connection::open(restored.join("state.db")).expect("restored sqlite");
        let value: String =
            conn.query_row("SELECT value FROM sample", [], |row| row.get(0)).expect("restored sqlite row");
        assert_eq!(value, "consistent");
        drop(conn);

        assert!(journal_path(&restored).exists(), "committed restore must be journaled until finalization");
        assert_eq!(finalize_restore(&restored, || Ok(())).expect("finalize restore"), "finalized");
        assert!(!journal_path(&restored).exists());
    }

    #[tokio::test]
    async fn maximum_chunk_size_round_trip_remains_restorable() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let restored = temporary.path().join("restored");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&restored).unwrap();
        let payload = vec![0x6d; MAX_CHUNK_BYTES];
        fs::write(source.join("max-chunk.bin"), &payload).unwrap();
        let (keys, kek) = test_keys();
        let id = create_backup(
            &source,
            target.to_str().unwrap(),
            &keys,
            1,
            &kek,
            Some("max-chunk-boundary"),
            MAX_CHUNK_BYTES,
            || Ok(()),
        )
        .await
        .expect("max-size chunk backup");
        let generation = sha(&kek);
        let digest = sha(&payload);
        let object = target.join(format!("chunks/{generation}/{digest}"));
        let object_len = fs::metadata(&object).unwrap().len() as usize;
        assert!(
            object_len > MAX_CHUNK_BYTES,
            "encrypted/base64 envelope is larger than plaintext and must still be readable"
        );
        assert!(object_len <= MAX_CHUNK_OBJECT_BYTES);
        assert_eq!(
            restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, false, || Ok(()))
                .await
                .expect("max-size chunk restore"),
            "committed"
        );
        assert_eq!(fs::metadata(restored.join("max-chunk.bin")).unwrap().len(), MAX_CHUNK_BYTES as u64);
        assert_eq!(sha(&fs::read(restored.join("max-chunk.bin")).unwrap()), digest);
        assert_eq!(finalize_restore(&restored, || Ok(())).unwrap(), "finalized");
    }

    #[test]
    fn rclone_batch_keeps_shared_temp_permissions_and_stays_private() {
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o7777;
        let temporary = tempfile::tempdir().unwrap();
        let shared = temporary.path().join("tmp");
        fs::create_dir(&shared).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o1777)).unwrap();
        let batch = RcloneChunkBatch::new(&shared).unwrap();
        assert_eq!(mode(&shared), 0o1777);
        assert_eq!(mode(batch.dir.path()), 0o700);
        let created = temporary.path().join("new/batches");
        let _batch = RcloneChunkBatch::new(&created).unwrap();
        assert_eq!(mode(&created), 0o700);
    }

    #[test]
    fn staging_uses_the_data_disk_without_backing_itself_up() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("data");
        fs::create_dir_all(source.join("homes/u1")).unwrap();
        let inside = source.join(".backup-batches");
        assert_eq!(
            staging_base_in(&source, Some("system"), Some(inside.clone())).unwrap(),
            inside.canonicalize().unwrap()
        );
        assert_eq!(fs::metadata(&inside).unwrap().permissions().mode() & 0o7777, 0o700);
        assert_eq!(
            staging_base_in(&source.join("homes/u1"), Some("home"), Some(inside.clone())).unwrap(),
            inside.canonicalize().unwrap()
        );
        for scope in [None, Some("home")] {
            assert_eq!(
                staging_base_in(&source, scope, Some(inside.clone())).unwrap_err().to_string(),
                "backup-batch-dir-inside-source"
            );
        }
        assert_eq!(
            staging_base_in(&source, Some("system"), Some(source.join(".recovery"))).unwrap_err().to_string(),
            "backup-batch-dir-inside-source"
        );
        assert_eq!(staging_base_in(&source, Some("system"), None).unwrap(), std::env::temp_dir());
        let connection = Connection::open(source.join(".shnas.db")).unwrap();
        connection.execute_batch("CREATE TABLE t(v);INSERT INTO t VALUES(1)").unwrap();
        drop(connection);
        fs::write(inside.join("leftover"), b"x").unwrap();
        let stage = tempfile::tempdir_in(&inside).unwrap();
        let tree = snapshot_files(&source, stage.path(), Some("system")).unwrap();
        assert!(tree.files.iter().any(|file| file.path == ".shnas.db"));
        assert!(tree.files.iter().all(|file| !file.path.starts_with(".backup-batches")));
    }

    #[test]
    fn stale_staging_is_removed_but_nothing_else() {
        let base = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("keep"), b"x").unwrap();
        for name in ["shnas-backup-sqlite-a", ".shnas-chunk-batch-b", "other"] {
            fs::create_dir(base.path().join(name)).unwrap();
        }
        std::os::unix::fs::symlink(outside.path(), base.path().join("shnas-backup-sqlite-link")).unwrap();
        remove_stale_staging(base.path(), std::time::Duration::from_secs(3600));
        assert_eq!(fs::read_dir(base.path()).unwrap().count(), 4);
        remove_stale_staging(base.path(), std::time::Duration::ZERO);
        let mut left = fs::read_dir(base.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        left.sort();
        assert_eq!(left, ["other", "shnas-backup-sqlite-link"]);
        assert!(outside.path().join("keep").exists());
    }

    #[test]
    fn rclone_batch_bounds_flush_before_unbounded_growth() {
        let temporary = tempfile::tempdir().unwrap();
        let mut batch = RcloneChunkBatch::new(temporary.path()).unwrap();
        assert!(!batch.should_flush(1));
        batch.files = RCLONE_BATCH_MAX_FILES;
        assert!(batch.should_flush(1));
        batch.files = 1;
        batch.bytes = RCLONE_BATCH_MAX_BYTES;
        assert!(batch.should_flush(1));
    }

    #[test]
    fn rclone_process_interval_is_bounded_and_defaults_to_two_seconds() {
        assert_eq!(parse_rclone_min_interval(None).unwrap(), Duration::from_millis(2000));
        assert_eq!(parse_rclone_min_interval(Some("250")).unwrap(), Duration::from_millis(250));
        assert_eq!(parse_rclone_min_interval(Some("30000")).unwrap(), Duration::from_secs(30));
        for invalid in ["0", "249", "30001", "bad"] {
            assert_eq!(
                parse_rclone_min_interval(Some(invalid)).unwrap_err().to_string(),
                "invalid-rclone-min-interval"
            );
        }
    }

    #[tokio::test]
    async fn rclone_adapter_preserves_object_store_semantics() {
        if !Path::new("/usr/bin/rclone").is_file() {
            return;
        }
        let temporary = tempfile::tempdir().unwrap();
        let remote_root = temporary.path().join("remote");
        fs::create_dir(&remote_root).unwrap();
        let config = temporary.path().join("rclone.conf");
        fs::write(&config, format!("[fixture]\ntype = alias\nremote = {}\n", remote_root.display())).unwrap();
        let target = BackupTarget {
            kind: TargetKind::Rclone {
                remote: "fixture".into(),
                root: "shnas".into(),
                config,
                bin: "/usr/bin/rclone".into(),
            },
            client: BackupTarget::http_client_with_bearer(None).unwrap(),
        };
        assert!(!target.exists("repo/object").await.unwrap());
        assert!(target.put_if_absent("repo/object", b"payload").await.unwrap());
        assert!(target.exists("repo/object").await.unwrap());
        assert_eq!(target.get("repo/object", 1024).await.unwrap(), b"payload");
        assert!(!target.put_if_absent("repo/object", b"other").await.unwrap());
        assert_eq!(target.get("repo/object", 1024).await.unwrap(), b"payload");
        assert!(target.put_content_addressed("repo/chunk", b"chunk-v1").await.unwrap());
        assert!(target.put_content_addressed("repo/chunk", b"chunk-v2").await.unwrap());
        assert_eq!(target.get("repo/chunk", 1024).await.unwrap(), b"chunk-v2");
        assert!(target.delete("repo/chunk").await.unwrap());
        let batch = tempfile::tempdir().unwrap();
        let first = batch.path().join("repo/batch/a");
        let second = batch.path().join("repo/batch/b");
        fs::create_dir_all(first.parent().unwrap()).unwrap();
        fs::write(&first, b"batch-a").unwrap();
        fs::write(&second, b"batch-b").unwrap();
        target.put_content_addressed_tree(batch.path()).await.unwrap();
        assert_eq!(target.get("repo/batch/a", 1024).await.unwrap(), b"batch-a");
        assert_eq!(target.get("repo/batch/b", 1024).await.unwrap(), b"batch-b");
        assert!(target.delete("repo/batch/a").await.unwrap());
        assert!(target.delete("repo/batch/b").await.unwrap());
        assert!(target.delete("repo/object").await.unwrap());
        assert!(!target.exists("repo/object").await.unwrap());
    }

    #[tokio::test]
    async fn rclone_catalog_redacts_secrets_and_classifies_backends() {
        if !Path::new("/usr/bin/rclone").is_file() {
            return;
        }
        let temporary = tempfile::tempdir().unwrap();
        let config = temporary.path().join("rclone.conf");
        let secret = "TOP-SECRET-CATALOG-SENTINEL";
        fs::write(&config,format!("[GDrive]\ntype = drive\ntoken = {{\"access_token\":\"{secret}\"}}\n[backupnas]\ntype = sftp\nhost = example.invalid\nuser = alice\npass = {secret}\n[archive]\ntype = s3\nprovider = Other\naccess_key_id = AKIAFAKE\nsecret_access_key = {secret}\n")).unwrap();
        let rows = rclone_catalog_at(Path::new("/usr/bin/rclone"), &config).await.unwrap();
        let encoded = serde_json::to_string(&rows).unwrap();
        assert!(!encoded.contains(secret), "catalog response must never expose credentials");
        let lookup = |name: &str| rows.iter().find(|row| row["name"] == name).unwrap();
        assert_eq!(lookup("GDrive")["category"], "google_drive");
        assert_eq!(lookup("backupnas")["category"], "nas");
        assert_eq!(lookup("archive")["category"], "object");
        assert_eq!(
            rows.first().unwrap()["name"],
            "GDrive",
            "Google Drive should be presented first as the easy default"
        );
    }

    #[test]
    fn vault_scope_snapshot_excludes_incomplete_upload_artifacts() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("vaults");
        let stage = temporary.path().join("stage");
        fs::create_dir_all(source.join("u1/v1/.parts/item1")).unwrap();
        fs::create_dir_all(source.join("u1/v1")).unwrap();
        fs::write(source.join("u1/v1/complete.bin"), b"cipher").unwrap();
        fs::write(source.join("u1/v1/complete.thumb.bin"), b"thumb").unwrap();
        fs::write(source.join("u1/v1/.parts/item1/0.part"), b"partial").unwrap();
        fs::write(source.join("u1/v1/item1.thumb.attempted"), b"1").unwrap();
        fs::write(source.join("u1/v1/.item1.thumb.bin.tmp"), b"tmp").unwrap();
        fs::create_dir(&stage).unwrap();
        let tree = snapshot_files(&source, &stage, Some("vaults")).unwrap();
        let paths = tree.files.iter().map(|f| f.path.as_str()).collect::<BTreeSet<_>>();
        assert!(paths.contains("u1/v1/complete.bin"));
        assert!(paths.contains("u1/v1/complete.thumb.bin"));
        assert!(
            !paths.iter().any(|p| p.contains("/.parts/") || p.ends_with(".thumb.attempted") || p.ends_with(".tmp"))
        );
    }

    #[test]
    fn system_scope_snapshot_excludes_user_payloads() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("data");
        let stage = temporary.path().join("stage");
        fs::create_dir_all(source.join("homes/u1")).unwrap();
        fs::create_dir_all(source.join("shared")).unwrap();
        fs::create_dir_all(source.join("teams/t1")).unwrap();
        fs::create_dir_all(source.join(".vaults/v1")).unwrap();
        fs::create_dir_all(source.join(".resource-limits")).unwrap();
        fs::write(source.join("homes/u1/private.bin"), b"home").unwrap();
        fs::write(source.join("shared/shared.bin"), b"shared").unwrap();
        fs::write(source.join("teams/t1/team.bin"), b"team").unwrap();
        fs::write(source.join(".vaults/v1/vault.bin"), b"vault").unwrap();
        fs::write(source.join(".resource-limits/current.json"), b"{}").unwrap();
        fs::write(source.join(".smb-teams.conf"), b"config").unwrap();
        {
            let conn = Connection::open(source.join(".shnas.db")).unwrap();
            conn.execute_batch("CREATE TABLE state(v INTEGER); INSERT INTO state VALUES(1);").unwrap();
        }
        fs::create_dir(&stage).unwrap();
        let tree = snapshot_files(&source, &stage, Some("system")).unwrap();
        let paths = tree.files.iter().map(|f| f.path.as_str()).collect::<BTreeSet<_>>();
        assert!(paths.contains(".shnas.db"));
        assert!(paths.contains(".smb-teams.conf"));
        assert!(!paths.iter().any(|p| p.starts_with(".resource-limits")));
        assert!(!paths.iter().any(|p| p.starts_with("homes/")
            || p.starts_with("shared/")
            || p.starts_with("teams/")
            || p.starts_with(".vaults/")));
    }

    #[test]
    fn local_target_requires_normalized_absolute_path() {
        let relative = format!("shnas-relative-target-{}", uuid::Uuid::new_v4().simple());
        assert_eq!(
            BackupTarget::new(&relative)
                .err()
                .expect("relative local target must be rejected before creation")
                .to_string(),
            "backup-local-target-must-be-normalized-absolute"
        );
        assert!(!Path::new(&relative).exists());
        let temporary = tempfile::tempdir().unwrap();
        let ambiguous = temporary.path().join("one").join("..").join("two");
        assert_eq!(
            BackupTarget::new(ambiguous.to_str().unwrap())
                .err()
                .expect("parent traversal in a local target must be rejected before creation")
                .to_string(),
            "backup-local-target-must-be-normalized-absolute"
        );
        assert!(!temporary.path().join("one").exists());
        let absolute = temporary.path().join("absolute");
        assert!(BackupTarget::new(absolute.to_str().unwrap()).is_ok());
    }

    #[tokio::test]
    async fn local_target_rejects_symlinked_object_parent() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("target");
        let outside = temporary.path().join("outside");
        fs::create_dir(&outside).unwrap();
        let target = BackupTarget::new(root.to_str().unwrap()).unwrap();
        fs::create_dir(root.join("repositories")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("repositories/repo-link")).unwrap();
        let error = target
            .put_if_absent("repositories/repo-link/manifests/snap", b"must-not-escape")
            .await
            .expect_err("symlinked object parent must fail closed");
        assert_eq!(error.to_string(), "unsafe-local-backup-target");
        assert!(!outside.join("manifests").exists(), "target write must not create data through a symlinked parent");
    }

    #[tokio::test]
    async fn backup_pins_canonical_source_against_parent_symlink_retarget() {
        let temporary = tempfile::tempdir().unwrap();
        let first = temporary.path().join("first");
        let second = temporary.path().join("second");
        let alias = temporary.path().join("source-link");
        let target = temporary.path().join("target");
        let restored = temporary.path().join("restored");
        fs::create_dir_all(first.join("root")).unwrap();
        fs::create_dir_all(second.join("root")).unwrap();
        fs::create_dir(&restored).unwrap();
        fs::write(first.join("root/first.txt"), b"first-tree").unwrap();
        fs::write(second.join("root/second.txt"), b"second-tree").unwrap();
        std::os::unix::fs::symlink(&first, &alias).unwrap();
        let source = alias.join("root");
        let (keys, kek) = test_keys();
        let mut fences = 0usize;
        let id =
            create_backup(&source, target.to_str().unwrap(), &keys, 1, &kek, Some("source-pin"), 64 * 1024, || {
                fences += 1;
                if fences == 2 {
                    fs::remove_file(&alias)?;
                    std::os::unix::fs::symlink(&second, &alias)?;
                }
                Ok(())
            })
            .await
            .expect("canonical source must remain pinned after ancestor retarget");
        assert!(fences >= 2);
        assert_eq!(
            restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, false, || Ok(())).await.unwrap(),
            "committed"
        );
        assert_eq!(fs::read(restored.join("first.txt")).unwrap(), b"first-tree");
        assert!(!restored.join("second.txt").exists());
        assert_eq!(finalize_restore(&restored, || Ok(())).unwrap(), "finalized");
        let leaf_link = temporary.path().join("source-leaf-link");
        std::os::unix::fs::symlink(first.join("root"), &leaf_link).unwrap();
        assert_eq!(
            create_backup(
                &leaf_link,
                target.to_str().unwrap(),
                &keys,
                1,
                &kek,
                Some("leaf-link-source"),
                64 * 1024,
                || Ok(())
            )
            .await
            .expect_err("source leaf symlink remains forbidden")
            .to_string(),
            "backup-source-directory-required"
        );
    }

    #[tokio::test]
    async fn local_target_pins_canonical_root_against_parent_symlink_retarget() {
        let temporary = tempfile::tempdir().unwrap();
        let first = temporary.path().join("first");
        let second = temporary.path().join("second");
        let link = temporary.path().join("target-link");
        fs::create_dir(&first).unwrap();
        fs::create_dir_all(second.join("repository")).unwrap();
        std::os::unix::fs::symlink(&first, &link).unwrap();
        let configured = link.join("repository");
        let target = BackupTarget::new(configured.to_str().unwrap()).unwrap();
        let pinned = fs::canonicalize(&configured).unwrap();
        assert_eq!(target.local_root().unwrap(), pinned.as_path());
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&second, &link).unwrap();
        target.put_if_absent("manifests/snap", b"pinned-root").await.unwrap();
        assert_eq!(fs::read(first.join("repository/manifests/snap")).unwrap(), b"pinned-root");
        assert!(
            !second.join("repository/manifests/snap").exists(),
            "retargeting a parent symlink after construction must not redirect backup objects"
        );
    }

    #[tokio::test]
    async fn local_target_rejects_symlinked_object_leaf_for_read_and_delete() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("target");
        let outside = temporary.path().join("outside-object");
        fs::write(&outside, b"outside-data").unwrap();
        let target = BackupTarget::new(root.to_str().unwrap()).unwrap();
        let parent = root.join("repositories/repo/manifests");
        fs::create_dir_all(&parent).unwrap();
        std::os::unix::fs::symlink(&outside, parent.join("snap")).unwrap();
        assert_eq!(
            target
                .exists("repositories/repo/manifests/snap")
                .await
                .expect_err("symlink leaf must not count as an object")
                .to_string(),
            "unsafe-local-backup-target"
        );
        assert_eq!(
            target
                .get("repositories/repo/manifests/snap", 1024)
                .await
                .expect_err("symlink leaf must not be read")
                .to_string(),
            "unsafe-local-backup-target"
        );
        assert_eq!(
            target
                .delete("repositories/repo/manifests/snap")
                .await
                .expect_err("symlink leaf must not be deleted as an object")
                .to_string(),
            "unsafe-local-backup-target"
        );
        assert_eq!(fs::read(&outside).unwrap(), b"outside-data");
    }

    #[tokio::test]
    async fn local_put_if_absent_commits_single_link_object_without_temp_alias() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("target");
        let target = BackupTarget::new(root.to_str().unwrap()).unwrap();
        assert!(target.put_if_absent("repositories/repo/manifests/snap", b"payload").await.unwrap());
        let parent = root.join("repositories/repo/manifests");
        let meta = fs::metadata(parent.join("snap")).unwrap();
        assert_eq!(meta.nlink(), 1, "committed local objects must never depend on a temporary hardlink alias");
        let names = fs::read_dir(&parent).unwrap().map(|entry| entry.unwrap().file_name()).collect::<Vec<_>>();
        assert_eq!(names, [OsStr::new("snap")]);
        assert!(!target.put_if_absent("repositories/repo/manifests/snap", b"other").await.unwrap());
        assert_eq!(fs::read(parent.join("snap")).unwrap(), b"payload");
    }

    #[tokio::test]
    async fn local_target_rejects_hardlinked_object_leaf_for_read_and_delete() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("target");
        let outside = temporary.path().join("outside-object");
        fs::write(&outside, b"outside-data").unwrap();
        let target = BackupTarget::new(root.to_str().unwrap()).unwrap();
        let parent = root.join("repositories/repo/manifests");
        fs::create_dir_all(&parent).unwrap();
        fs::hard_link(&outside, parent.join("snap")).unwrap();
        assert_eq!(
            target
                .exists("repositories/repo/manifests/snap")
                .await
                .expect_err("hardlinked object leaf must not count as a valid object")
                .to_string(),
            "unsafe-local-backup-target"
        );
        assert_eq!(
            target
                .get("repositories/repo/manifests/snap", 1024)
                .await
                .expect_err("hardlinked object leaf must not be read")
                .to_string(),
            "unsafe-local-backup-target"
        );
        assert_eq!(
            target
                .delete("repositories/repo/manifests/snap")
                .await
                .expect_err("hardlinked object leaf must not be deleted")
                .to_string(),
            "unsafe-local-backup-target"
        );
        assert_eq!(fs::read(&outside).unwrap(), b"outside-data");
        assert_eq!(fs::metadata(&outside).unwrap().nlink(), 2);
    }

    #[tokio::test]
    async fn remote_object_store_end_to_end_backup_restore_and_retention() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let restored = temporary.path().join("restored");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&restored).unwrap();
        fs::write(source.join("shared.txt"), b"remote-shared").unwrap();
        fs::write(source.join("old.txt"), b"remote-old-only").unwrap();
        let (keys, kek) = test_keys();
        let remote = stateful_http_object_store().await;
        create_repository_backup(
            &source,
            &remote,
            "repo-http-e2e",
            &keys,
            1,
            &kek,
            Some("remote-old"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("first remote backup");
        let remote_target = BackupTarget::new(&remote).unwrap();
        let first_manifest =
            read_repository_manifest(&remote_target, "repo-http-e2e", "remote-old", &keys).await.unwrap();
        let generation = first_manifest["kek_generation"].as_str().unwrap();
        let digest = first_manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["path"] == "old.txt")
            .unwrap()["chunks"][0]["hash"]
            .as_str()
            .unwrap();
        let missing_name = format!("repositories/repo-http-e2e/chunks/{generation}/{digest}");
        assert!(
            remote_target.delete(&missing_name).await.unwrap(),
            "simulate interrupted remote object upload/storage loss"
        );
        assert!(!remote_target.exists(&missing_name).await.unwrap());
        assert_eq!(
            create_repository_backup(
                &source,
                &remote,
                "repo-http-e2e",
                &keys,
                1,
                &kek,
                Some("remote-old"),
                64 * 1024,
                || Ok(())
            )
            .await
            .expect("resume remote snapshot from durable manifest"),
            "remote-old"
        );
        assert!(
            remote_target.exists(&missing_name).await.unwrap(),
            "resume must refill the missing chunk referenced by the durable manifest"
        );
        fs::remove_file(source.join("old.txt")).unwrap();
        fs::write(source.join("new.txt"), b"remote-new-only").unwrap();
        create_repository_backup(
            &source,
            &remote,
            "repo-http-e2e",
            &keys,
            1,
            &kek,
            Some("remote-new"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("second remote backup with dedup reuse");
        assert_eq!(
            restore_repository_backup(&remote, "repo-http-e2e", "remote-new", &restored, &keys, &kek, true, || Ok(()))
                .await
                .unwrap(),
            "verified"
        );
        let plan = plan_repository_prune(
            &remote,
            "repo-http-e2e",
            &["remote-old".to_owned()],
            &["remote-new".to_owned()],
            &keys,
        )
        .await
        .expect("remote prune plan");
        let result = execute_repository_prune_plan(&remote, &plan, &["remote-new".to_owned()], &keys)
            .await
            .expect("remote prune execution");
        assert_eq!(result["deleted_manifests"], 1);
        assert!(result["deleted_chunks"].as_u64().unwrap() >= 1);
        assert!(!repository_manifest_exists(&remote, "repo-http-e2e", "remote-old").await.unwrap());
        assert!(repository_manifest_exists(&remote, "repo-http-e2e", "remote-new").await.unwrap());
        assert_eq!(
            restore_repository_backup(&remote, "repo-http-e2e", "remote-new", &restored, &keys, &kek, false, || Ok(()))
                .await
                .unwrap(),
            "committed"
        );
        assert_eq!(fs::read(restored.join("shared.txt")).unwrap(), b"remote-shared");
        assert_eq!(fs::read(restored.join("new.txt")).unwrap(), b"remote-new-only");
        assert!(!restored.join("old.txt").exists());
        assert_eq!(finalize_restore(&restored, || Ok(())).unwrap(), "finalized");
    }

    #[test]
    fn remote_timeout_and_target_url_configuration_is_bounded() {
        assert_eq!(BackupTarget::http_timeouts(None, None).unwrap(), (10, 120));
        assert_eq!(BackupTarget::http_timeouts(Some("5"), Some("180")).unwrap(), (5, 180));
        for (connect, overall) in [
            (Some("0"), None),
            (Some("31"), None),
            (None, Some("9")),
            (None, Some("241")),
            (Some("30"), Some("20")),
            (Some("bad"), None),
        ] {
            assert!(BackupTarget::http_timeouts(connect, overall).is_err())
        }
        for invalid in [
            "http://user:pass@127.0.0.1:9/backup",
            "http://127.0.0.1:9/backup?token=secret",
            "http://127.0.0.1:9/backup#fragment",
            "file://server/tmp/shnas-backup",
            "https://",
        ] {
            assert_eq!(BackupTarget::new(invalid).err().expect("invalid target").to_string(), "invalid-backup-target")
        }
    }

    #[test]
    fn remote_bearer_auth_is_bound_to_configured_origin() {
        let target = url::Url::parse("https://backup.example:8443/tenant/root").unwrap();
        assert!(BackupTarget::validate_bearer_origin(&target, "https://backup.example:8443").is_ok());
        assert!(BackupTarget::validate_bearer_origin(&target, "https://backup.example:8443/").is_ok());
        for origin in [
            "https://other.example:8443",
            "https://backup.example:443",
            "http://backup.example:8443",
            "https://user@backup.example:8443",
            "https://backup.example:8443/path",
            "https://backup.example:8443?token=x",
            "not-a-url",
        ] {
            assert!(
                BackupTarget::validate_bearer_origin(&target, origin).is_err(),
                "origin {origin} must not receive the configured bearer"
            )
        }
    }

    #[tokio::test]
    async fn remote_bearer_auth_is_sent_without_embedding_secret_in_target_url() {
        assert!(BackupTarget::http_client_with_bearer(Some("bad\nsecret")).is_err());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 4096];
            let read = stream.read(&mut request).await.unwrap();
            let text = String::from_utf8_lossy(&request[..read]).to_ascii_lowercase();
            assert!(text.starts_with("get /backup/auth-object "));
            assert!(text.contains("\r\nauthorization: bearer fixture-token\r\n"));
            stream
                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            let _ = stream.shutdown().await;
        });
        let target = BackupTarget {
            kind: TargetKind::Https(url::Url::parse(&format!("http://{address}/backup")).unwrap()),
            client: BackupTarget::http_client_with_bearer(Some("fixture-token")).unwrap(),
        };
        assert_eq!(
            target
                .get("auth-object", 32)
                .await
                .expect_err("fixture returns missing after authenticated request")
                .to_string(),
            "backup-object-missing"
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn remote_put_if_absent_uses_conditional_request_across_head_put_race() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut head, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 4096];
            let read = head.read(&mut request).await.unwrap();
            let text = String::from_utf8_lossy(&request[..read]);
            assert!(text.starts_with("HEAD /backup/race-object "));
            head.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            let _ = head.shutdown().await;
            let (mut put, _) = listener.accept().await.unwrap();
            let read = put.read(&mut request).await.unwrap();
            let text = String::from_utf8_lossy(&request[..read]).to_ascii_lowercase();
            assert!(text.starts_with("put /backup/race-object "));
            assert!(text.contains("\r\nif-none-match: *\r\n"), "conditional PUT must carry If-None-Match: *");
            put.write_all(b"HTTP/1.1 412 Precondition Failed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            let _ = put.shutdown().await;
        });
        let target = BackupTarget {
            kind: TargetKind::Https(url::Url::parse(&format!("http://{address}/backup")).unwrap()),
            client: BackupTarget::http_client_with_bearer(None).unwrap(),
        };
        assert!(
            !target.put_if_absent("race-object", b"payload").await.unwrap(),
            "conditional race winner must be preserved rather than overwritten"
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn remote_target_rejects_oversized_content_length_before_buffering() {
        let response = b"HTTP/1.1 200 OK\r\nContent-Length: 4096\r\nConnection: close\r\n\r\nx".to_vec();
        let target = http_target_once(response).await;
        let error = target
            .get("object", 128)
            .await
            .expect_err("oversized remote object must be rejected before buffering the body");
        assert_eq!(error.to_string(), "backup-object-too-large");
    }

    #[tokio::test]
    async fn remote_target_enforces_limit_for_chunked_body() {
        let mut response = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
        for _ in 0..2 {
            response.extend_from_slice(b"50\r\n");
            response.extend_from_slice(&vec![b'x'; 0x50]);
            response.extend_from_slice(b"\r\n")
        }
        response.extend_from_slice(b"0\r\n\r\n");
        let target = http_target_once(response).await;
        let error =
            target.get("object", 100).await.expect_err("chunked remote object must respect the same hard limit");
        assert_eq!(error.to_string(), "backup-object-too-large");
    }

    #[tokio::test]
    async fn remote_target_distinguishes_missing_from_unavailable() {
        let missing =
            http_target_once(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec())
                .await;
        assert_eq!(
            missing.get("object", 1024).await.expect_err("404 must be a missing object").to_string(),
            "backup-object-missing"
        );
        let unavailable = http_target_once(
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        )
        .await;
        assert_eq!(
            unavailable.get("object", 1024).await.expect_err("5xx must remain a target failure").to_string(),
            "backup-target-unavailable"
        );
    }

    #[tokio::test]
    async fn remote_target_does_not_follow_redirects() {
        let first = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let first_addr = first.local_addr().unwrap();
        let destination = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let destination_addr = destination.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = first.accept().await.unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request).await;
            let response = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{destination_addr}/escaped\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(response.as_bytes()).await.unwrap();
            let _ = stream.shutdown().await;
        });
        let target = BackupTarget {
            kind: TargetKind::Https(url::Url::parse(&format!("http://{first_addr}/backup")).unwrap()),
            client: BackupTarget::http_client_with_bearer(None).unwrap(),
        };
        let error = target.get("object", 1024).await.expect_err("backup target redirects must fail closed");
        assert_eq!(error.to_string(), "backup-target-unavailable");
        assert!(
            tokio::time::timeout(Duration::from_millis(250), destination.accept()).await.is_err(),
            "redirect destination must never receive a backup request"
        );
    }

    #[test]
    fn regular_source_copy_rejects_inode_replacement_after_enumeration() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source.bin");
        let old = temporary.path().join("old.bin");
        let copied = temporary.path().join("copied.bin");
        fs::write(&source, b"original").unwrap();
        let expected = fs::symlink_metadata(&source).unwrap();
        fs::rename(&source, &old).unwrap();
        fs::write(&source, b"replacement").unwrap();
        let error = copy_regular_file(&source, &copied, &expected)
            .expect_err("replacement inode must not be copied under stale metadata");
        assert_eq!(error.to_string(), "backup-source-changed");
        assert!(!copied.exists());
    }

    #[test]
    fn final_source_recheck_detects_post_copy_mutation() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source.bin");
        let copied = temporary.path().join("copied.bin");
        fs::write(&source, b"stable-before-copy").unwrap();
        let expected = fs::symlink_metadata(&source).unwrap();
        let (mode, uid, gid, mtime_sec, mtime_nsec, xattrs, identity, _logical_size) =
            copy_regular_file(&source, &copied, &expected).expect("initial stable copy");
        verify_source_snapshot(&source, false, &identity, mode, uid, gid, mtime_sec, mtime_nsec, &xattrs)
            .expect("unchanged source must pass final recheck");
        fs::write(&source, b"changed-after-copy").unwrap();
        let error = verify_source_snapshot(&source, false, &identity, mode, uid, gid, mtime_sec, mtime_nsec, &xattrs)
            .expect_err("mutation after copy must invalidate the snapshot before manifest commit");
        assert_eq!(error.to_string(), "backup-source-changed");
    }

    #[test]
    fn system_root_recheck_allows_transient_directory_timestamp_churn_but_not_replacement() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("system-root");
        fs::create_dir(&source).unwrap();
        let meta = fs::symlink_metadata(&source).unwrap();
        let xattrs = source_xattrs(&source, &meta, true).unwrap();
        let identity = source_identity(&meta);
        let mode = meta.mode() & 0o7777;
        let uid = meta.uid();
        let gid = meta.gid();
        let marker = source.join(".shnas.db-shm");
        fs::write(&marker, b"transient").unwrap();
        fs::remove_file(&marker).unwrap();
        assert_eq!(
            verify_source_snapshot(&source, true, &identity, mode, uid, gid, meta.mtime(), meta.mtime_nsec(), &xattrs)
                .unwrap_err()
                .to_string(),
            "backup-source-changed"
        );
        verify_system_root_snapshot(&source, &identity, mode, uid, gid, &xattrs)
            .expect("system root timestamps may change when SQLite transient sidecars appear and disappear");
        let displaced = temporary.path().join("displaced");
        fs::rename(&source, &displaced).unwrap();
        fs::create_dir(&source).unwrap();
        assert_eq!(
            verify_system_root_snapshot(&source, &identity, mode, uid, gid, &xattrs).unwrap_err().to_string(),
            "backup-source-changed"
        );
    }

    #[test]
    fn sqlite_source_copy_rejects_symlink_swap_after_enumeration() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("state.db");
        let original = temporary.path().join("state-original.db");
        let copied = temporary.path().join("copied.db");
        {
            let conn = Connection::open(&source).unwrap();
            conn.execute_batch("CREATE TABLE t(v TEXT); INSERT INTO t VALUES('safe');").unwrap();
        }
        let expected = fs::symlink_metadata(&source).unwrap();
        fs::rename(&source, &original).unwrap();
        std::os::unix::fs::symlink(&original, &source).unwrap();
        let error = copy_sqlite(&source, &copied, &expected).expect_err("SQLite source symlink swap must fail closed");
        assert_eq!(error.to_string(), "backup-source-changed");
        assert!(!copied.exists());
    }

    #[tokio::test]
    async fn restore_pins_canonical_destination_against_parent_symlink_retarget() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let first = temporary.path().join("first");
        let second = temporary.path().join("second");
        let alias = temporary.path().join("alias");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("new.txt"), b"new-generation").unwrap();
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();
        fs::create_dir(first.join("root")).unwrap();
        fs::create_dir(second.join("root")).unwrap();
        fs::write(first.join("root/old-a.txt"), b"old-a").unwrap();
        fs::write(second.join("root/old-b.txt"), b"old-b").unwrap();
        std::os::unix::fs::symlink(&first, &alias).unwrap();
        let (keys, kek) = test_keys();
        let id = create_backup(
            &source,
            target.to_str().unwrap(),
            &keys,
            1,
            &kek,
            Some("canonical-destination"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .unwrap();
        let destination = alias.join("root");
        let mut retargeted = false;
        let state = restore_backup(target.to_str().unwrap(), &id, &destination, &keys, &kek, false, || {
            if !retargeted {
                fs::remove_file(&alias)?;
                std::os::unix::fs::symlink(&second, &alias)?;
                retargeted = true;
            }
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(state, "committed");
        assert!(retargeted);
        assert_eq!(fs::read(first.join("root/new.txt")).unwrap(), b"new-generation");
        assert!(!first.join("root/old-a.txt").exists());
        assert_eq!(fs::read(second.join("root/old-b.txt")).unwrap(), b"old-b");
        assert!(!second.join("root/new.txt").exists(), "retargeted alias must not redirect an in-flight restore");
        assert_eq!(finalize_restore(&first.join("root"), || Ok(())).unwrap(), "finalized");
        let leaf_link = temporary.path().join("leaf-root-link");
        std::os::unix::fs::symlink(first.join("root"), &leaf_link).unwrap();
        assert_eq!(
            restore_backup(target.to_str().unwrap(), &id, &leaf_link, &keys, &kek, true, || Ok(()))
                .await
                .expect_err("destination leaf symlink remains forbidden")
                .to_string(),
            "restore-root-directory-required"
        );
    }

    #[tokio::test]
    async fn restore_rechecks_live_root_inode_immediately_before_cutover() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let restored = temporary.path().join("restored");
        let displaced = temporary.path().join("displaced");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("new.txt"), b"new-generation").unwrap();
        fs::create_dir(&restored).unwrap();
        fs::write(restored.join("old.txt"), b"old-generation").unwrap();
        let (keys, kek) = test_keys();
        let id =
            create_backup(&source, target.to_str().unwrap(), &keys, 1, &kek, Some("root-leaf-swap"), 64 * 1024, || {
                Ok(())
            })
            .await
            .unwrap();
        let parent = restored.parent().unwrap().to_path_buf();
        let mut actual_candidate = None::<PathBuf>;
        let mut swapped = false;
        let error = restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, false, || {
            if !swapped {
                let candidate =
                    fs::read_dir(&parent)?.filter_map(|entry| entry.ok()).map(|entry| entry.path()).find(|path| {
                        path.file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(|name| name.starts_with(".shnas-restore-candidate-"))
                    });
                if let Some(candidate) = candidate {
                    actual_candidate = Some(candidate);
                    fs::rename(&restored, &displaced)?;
                    fs::create_dir(&restored)?;
                    fs::write(restored.join("replacement.txt"), b"replacement")?;
                    swapped = true;
                }
            }
            Ok(())
        })
        .await
        .expect_err("leaf root replacement must abort before cutover");
        assert!(swapped);
        assert_eq!(error.to_string(), "restore-root-changed");
        assert_eq!(fs::read(restored.join("replacement.txt")).unwrap(), b"replacement");
        assert_eq!(fs::read(displaced.join("old.txt")).unwrap(), b"old-generation");
        assert!(!restored.join("new.txt").exists());
        assert!(!actual_candidate.unwrap().exists(), "failed restore must clean its candidate");
        assert!(!journal_path(&restored).exists(), "identity failure must happen before journal/cutover");
    }

    #[tokio::test]
    async fn restore_renews_fence_during_chunk_io() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let restored = temporary.path().join("restored");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&restored).unwrap();
        fs::write(source.join("many-chunks.bin"), vec![0x5a; 128]).unwrap();
        let (keys, kek) = test_keys();
        create_backup(&source, target.to_str().unwrap(), &keys, 1, &kek, Some("fenced-restore"), 4, || Ok(()))
            .await
            .unwrap();
        let mut renewals = 0usize;
        let state = restore_backup(target.to_str().unwrap(), "fenced-restore", &restored, &keys, &kek, true, || {
            renewals += 1;
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(state, "verified");
        assert!(renewals >= 35, "restore should renew the maintenance fence across file/chunk IO, got {renewals}");
    }

    async fn write_v2_fixture(
        target: &BackupTarget,
        id: &str,
        keys: &BTreeMap<i64, Vec<u8>>,
        kek: &[u8],
        path: &str,
        payload: &[u8],
    ) {
        let digest = sha(payload);
        let generation = sha(kek);
        let chunk_key = hmac_key(kek, &digest).expect("chunk key");
        let chunk_aad = canonical(&json!({"v":2,"type":"chunk","generation":generation,"hash":digest}));
        let (nonce, cipher, tag) = encrypt(&chunk_key, payload, &chunk_aad).expect("encrypt v2 chunk");
        let envelope = canonical(&json!({"v":1,"n":b64(&nonce),"t":b64(&tag),"c":b64(&cipher)}));
        assert!(
            target.put_if_absent(&format!("chunks/{generation}/{digest}"), &envelope).await.expect("store v2 chunk")
        );
        let files = json!([{"path":path,"chunks":[{"hash":digest,"size":payload.len()}]}]);
        let manifest = json!({"version":2,"algorithm":"AES-256-GCM","snapshot":id,"key_version":1,"kek_ref":generation,"kek_generation":generation,"inventory_hash":sha(&canonical(&files)),"files":files});
        let manifest_key = key(keys, 1).expect("manifest key");
        let manifest_aad = canonical(&json!({"v":2,"snapshot":id,"type":"manifest"}));
        let (nonce, cipher, tag) =
            encrypt(&manifest_key, &canonical(&manifest), &manifest_aad).expect("encrypt v2 manifest");
        let wrapped = canonical(
            &json!({"v":1,"format_version":2,"key_version":1,"n":b64(&nonce),"t":b64(&tag),"c":b64(&cipher)}),
        );
        assert!(target.put_if_absent(&format!("manifests/{id}"), &wrapped).await.expect("store v2 manifest"));
    }

    #[tokio::test]
    async fn format_v2_fixture_remains_verifiable_and_restorable() {
        let owner0 = if unsafe { libc::geteuid() } == 0 {
            (2201u32, 3201u32)
        } else {
            (unsafe { libc::geteuid() }, unsafe { libc::getegid() })
        };
        let temporary = tempfile::tempdir().expect("temporary directory");
        let target_path = temporary.path().join("target");
        let destination = temporary.path().join("destination");
        fs::create_dir(&destination).expect("destination");
        set_owner(&destination, owner0.0, owner0.1).expect("legacy destination owner");
        fs::write(destination.join("old.txt"), b"old").expect("old destination");
        let (keys, kek) = test_keys();
        let target = BackupTarget::new(target_path.to_str().unwrap()).expect("target");
        write_v2_fixture(&target, "legacy-v2", &keys, &kek, "legacy.txt", b"legacy format two").await;
        let manifest = read_manifest(&target, "legacy-v2", &keys).await.expect("read v2 manifest");
        assert_eq!(manifest["version"], 2);
        assert_eq!(
            restore_backup(target_path.to_str().unwrap(), "legacy-v2", &destination, &keys, &kek, true, || Ok(()))
                .await
                .expect("verify v2"),
            "verified"
        );
        assert_eq!(fs::read(destination.join("old.txt")).expect("verify keeps destination"), b"old");
        assert_eq!(
            restore_backup(target_path.to_str().unwrap(), "legacy-v2", &destination, &keys, &kek, false, || Ok(()))
                .await
                .expect("restore v2"),
            "committed"
        );
        assert_eq!(fs::read(destination.join("legacy.txt")).expect("v2 content"), b"legacy format two");
        let legacy_file = fs::metadata(destination.join("legacy.txt")).expect("v2 metadata");
        let legacy_root = fs::metadata(&destination).expect("v2 root metadata");
        assert_eq!(legacy_file.permissions().mode() & 0o7777, 0o600);
        assert_eq!((legacy_file.uid(), legacy_file.gid()), owner0, "legacy formats must inherit destination ownership");
        assert_eq!((legacy_root.uid(), legacy_root.gid()), owner0);
        assert_eq!(finalize_restore(&destination, || Ok(())).expect("finalize v2"), "finalized");
    }

    #[tokio::test]
    async fn repository_namespaces_isolate_identical_content() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let target_path = temporary.path().join("target");
        fs::create_dir(&source).expect("source");
        fs::write(source.join("same.txt"), b"same repository payload").expect("payload");
        let (keys, kek) = test_keys();
        create_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-a",
            &keys,
            1,
            &kek,
            Some("snap-a"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("repo a backup");
        create_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-b",
            &keys,
            1,
            &kek,
            Some("snap-b"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("repo b backup");
        let target = BackupTarget::new(target_path.to_str().unwrap()).expect("target");
        let a = read_repository_manifest(&target, "repo-a", "snap-a", &keys).await.expect("repo a manifest");
        let b = read_repository_manifest(&target, "repo-b", "snap-b", &keys).await.expect("repo b manifest");
        let digest = a["files"][0]["chunks"][0]["hash"].as_str().unwrap();
        assert_eq!(digest, b["files"][0]["chunks"][0]["hash"].as_str().unwrap());
        let generation = a["kek_generation"].as_str().unwrap();
        assert!(target_path.join("repositories/repo-a/manifests/snap-a").is_file());
        assert!(target_path.join("repositories/repo-b/manifests/snap-b").is_file());
        assert!(target_path.join(format!("repositories/repo-a/chunks/{generation}/{digest}")).is_file());
        assert!(target_path.join(format!("repositories/repo-b/chunks/{generation}/{digest}")).is_file());
        assert!(!target_path.join("manifests/snap-a").exists());
    }

    #[test]
    fn regular_snapshot_scan_uses_live_source_without_full_staging_copy() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let stage = temporary.path().join("stage");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&stage).unwrap();
        let path = source.join("payload.bin");
        fs::write(&path, vec![0x5a; 2 * 1024 * 1024]).unwrap();
        let tree = snapshot_files(&source, &stage, Some("home")).unwrap();
        assert_eq!(tree.files.len(), 1);
        assert!(!tree.files[0].staged);
        assert_eq!(tree.files[0].copied, path);
        assert_eq!(fs::read_dir(&stage).unwrap().count(), 0, "regular payloads must not be copied into staging");
    }

    #[tokio::test]
    async fn incremental_backup_reuses_unchanged_files_and_hashes_only_changed_files() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target_path = temporary.path().join("target");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("stable.txt"), b"stable-payload").unwrap();
        fs::write(source.join("changing.txt"), b"before-change").unwrap();
        let (keys, kek) = test_keys();
        let metadata = json!({});
        create_scoped_repository_incremental_backup_with_metadata(
            &source,
            target_path.to_str().unwrap(),
            "repo-incremental",
            "home",
            "owner-1",
            &metadata,
            None,
            &keys,
            1,
            &kek,
            Some("snap-1"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .unwrap();
        let target = BackupTarget::new(target_path.to_str().unwrap()).unwrap();
        let first = read_repository_manifest(&target, "repo-incremental", "snap-1", &keys).await.unwrap();
        assert_eq!(first["incremental"]["reused_files"], 0);
        assert_eq!(first["incremental"]["hashed_files"], 2);
        assert!(
            first["files"]
                .as_array()
                .unwrap()
                .iter()
                .all(|entry| entry.get("source_ino").and_then(Value::as_u64).is_some())
        );
        let generation = first["kek_generation"].as_str().unwrap().to_owned();
        let chunk_root = target_path.join(format!("repositories/repo-incremental/chunks/{generation}"));
        let chunks_after_first = WalkDir::new(&chunk_root)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
            .count();
        assert_eq!(chunks_after_first, 2);
        create_scoped_repository_incremental_backup_with_metadata(
            &source,
            target_path.to_str().unwrap(),
            "repo-incremental",
            "home",
            "owner-1",
            &metadata,
            Some(&first),
            &keys,
            1,
            &kek,
            Some("snap-2"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .unwrap();
        let second = read_repository_manifest(&target, "repo-incremental", "snap-2", &keys).await.unwrap();
        assert_eq!(second["incremental"]["base_snapshot"], "snap-1");
        assert_eq!(second["incremental"]["reused_files"], 2);
        assert_eq!(second["incremental"]["hashed_files"], 0);
        let chunks_after_second = WalkDir::new(&chunk_root)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
            .count();
        assert_eq!(chunks_after_second, chunks_after_first, "unchanged backup must not add data chunks");
        fs::write(source.join("changing.txt"), b"after-change-with-new-size").unwrap();
        create_scoped_repository_incremental_backup_with_metadata(
            &source,
            target_path.to_str().unwrap(),
            "repo-incremental",
            "home",
            "owner-1",
            &metadata,
            Some(&second),
            &keys,
            1,
            &kek,
            Some("snap-3"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .unwrap();
        let third = read_repository_manifest(&target, "repo-incremental", "snap-3", &keys).await.unwrap();
        assert_eq!(third["incremental"]["base_snapshot"], "snap-2");
        assert_eq!(third["incremental"]["reused_files"], 1);
        assert_eq!(third["incremental"]["hashed_files"], 1);
        let chunks_after_third = WalkDir::new(&chunk_root)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
            .count();
        assert_eq!(chunks_after_third, chunks_after_first + 1, "only the changed content chunk should be added");
    }

    #[tokio::test]
    async fn incremental_reuse_rechecks_live_source_before_manifest_commit() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target_path = temporary.path().join("target");
        fs::create_dir(&source).unwrap();
        let path = source.join("stable.txt");
        fs::write(&path, b"before").unwrap();
        let (keys, kek) = test_keys();
        let metadata = json!({});
        create_scoped_repository_incremental_backup_with_metadata(
            &source,
            target_path.to_str().unwrap(),
            "repo-recheck",
            "home",
            "owner-1",
            &metadata,
            None,
            &keys,
            1,
            &kek,
            Some("recheck-1"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .unwrap();
        let target = BackupTarget::new(target_path.to_str().unwrap()).unwrap();
        let first = read_repository_manifest(&target, "repo-recheck", "recheck-1", &keys).await.unwrap();
        let mut calls = 0usize;
        let error = create_scoped_repository_incremental_backup_with_metadata(
            &source,
            target_path.to_str().unwrap(),
            "repo-recheck",
            "home",
            "owner-1",
            &metadata,
            Some(&first),
            &keys,
            1,
            &kek,
            Some("recheck-2"),
            64 * 1024,
            || {
                calls += 1;
                if calls == 3 {
                    fs::write(&path, b"changed-during-backup")?;
                }
                Ok(())
            },
        )
        .await
        .expect_err("reused file mutation before manifest commit must fail closed");
        assert_eq!(error.to_string(), "backup-source-changed");
        assert!(!target_path.join("repositories/repo-recheck/manifests/recheck-2").exists());
    }

    #[tokio::test]
    async fn sqlite_files_are_never_reused_from_metadata_only() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target_path = temporary.path().join("target");
        fs::create_dir(&source).unwrap();
        let db = source.join("state.db");
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch("CREATE TABLE t(v INTEGER); INSERT INTO t VALUES(1);").unwrap();
        }
        let (keys, kek) = test_keys();
        let metadata = json!({});
        create_scoped_repository_incremental_backup_with_metadata(
            &source,
            target_path.to_str().unwrap(),
            "repo-sqlite-incremental",
            "home",
            "owner-1",
            &metadata,
            None,
            &keys,
            1,
            &kek,
            Some("sqlite-1"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .unwrap();
        let target = BackupTarget::new(target_path.to_str().unwrap()).unwrap();
        let first = read_repository_manifest(&target, "repo-sqlite-incremental", "sqlite-1", &keys).await.unwrap();
        create_scoped_repository_incremental_backup_with_metadata(
            &source,
            target_path.to_str().unwrap(),
            "repo-sqlite-incremental",
            "home",
            "owner-1",
            &metadata,
            Some(&first),
            &keys,
            1,
            &kek,
            Some("sqlite-2"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .unwrap();
        let second = read_repository_manifest(&target, "repo-sqlite-incremental", "sqlite-2", &keys).await.unwrap();
        assert_eq!(second["incremental"]["reused_files"], 0);
        assert_eq!(
            second["incremental"]["hashed_files"], 1,
            "SQLite must always be snapshotted because WAL contents can change without main-file metadata proving equivalence"
        );
    }

    #[tokio::test]
    async fn reused_dedup_chunk_is_reauthenticated_before_backup_succeeds() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target_path = temporary.path().join("target");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("same.txt"), b"dedup-integrity-payload").unwrap();
        let (keys, kek) = test_keys();
        create_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-dedup",
            &keys,
            1,
            &kek,
            Some("snap-one"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .unwrap();
        let target = BackupTarget::new(target_path.to_str().unwrap()).unwrap();
        let manifest = read_repository_manifest(&target, "repo-dedup", "snap-one", &keys).await.unwrap();
        let generation = manifest["kek_generation"].as_str().unwrap();
        let digest = manifest["files"][0]["chunks"][0]["hash"].as_str().unwrap();
        let chunk_path = target_path.join(format!("repositories/repo-dedup/chunks/{generation}/{digest}"));
        let mut envelope: Value = serde_json::from_slice(&fs::read(&chunk_path).unwrap()).unwrap();
        let mut cipher = B64.decode(envelope["c"].as_str().unwrap()).unwrap();
        cipher[0] ^= 0x01;
        envelope["c"] = json!(B64.encode(cipher));
        fs::write(&chunk_path, canonical(&envelope)).unwrap();
        let error = create_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-dedup",
            &keys,
            1,
            &kek,
            Some("snap-two"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect_err("backup must not silently reuse a corrupted dedup object");
        assert_eq!(error.to_string(), "backup-authentication-failed");
    }

    #[tokio::test]
    async fn v3_repository_aad_rejects_cross_repository_manifest_and_chunk_transplant() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target_path = temporary.path().join("target");
        let destination = temporary.path().join("destination");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&destination).unwrap();
        fs::write(source.join("same.txt"), b"repository-bound-payload").unwrap();
        let (keys, kek) = test_keys();
        create_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-a",
            &keys,
            1,
            &kek,
            Some("snap-a"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .unwrap();
        create_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-b",
            &keys,
            1,
            &kek,
            Some("snap-b"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .unwrap();
        let target = BackupTarget::new(target_path.to_str().unwrap()).unwrap();
        let a = read_repository_manifest(&target, "repo-a", "snap-a", &keys).await.unwrap();
        let b = read_repository_manifest(&target, "repo-b", "snap-b", &keys).await.unwrap();
        let transplanted_manifest = target_path.join("repositories/repo-x/manifests/snap-a");
        fs::create_dir_all(transplanted_manifest.parent().unwrap()).unwrap();
        fs::copy(target_path.join("repositories/repo-a/manifests/snap-a"), &transplanted_manifest).unwrap();
        assert_eq!(
            read_repository_manifest(&target, "repo-x", "snap-a", &keys)
                .await
                .expect_err("v3 manifest ciphertext must be cryptographically bound to its repository namespace")
                .to_string(),
            "backup-authentication-failed"
        );
        let generation = b["kek_generation"].as_str().unwrap();
        let digest = b["files"][0]["chunks"][0]["hash"].as_str().unwrap();
        assert_eq!(digest, a["files"][0]["chunks"][0]["hash"].as_str().unwrap());
        let a_chunk = target_path.join(format!("repositories/repo-a/chunks/{generation}/{digest}"));
        let b_chunk = target_path.join(format!("repositories/repo-b/chunks/{generation}/{digest}"));
        fs::copy(&a_chunk, &b_chunk).unwrap();
        assert_eq!(
            restore_repository_backup(
                target_path.to_str().unwrap(),
                "repo-b",
                "snap-b",
                &destination,
                &keys,
                &kek,
                true,
                || Ok(())
            )
            .await
            .expect_err("v3 chunk ciphertext transplanted from another repository must fail AEAD authentication")
            .to_string(),
            "backup-authentication-failed"
        );
    }

    #[tokio::test]
    async fn backup_sigkill_child_helper() {
        let Some(base) = std::env::var_os("SHNAS_BACKUP_SIGKILL_CHILD_ROOT") else { return };
        let base = PathBuf::from(base);
        let source = base.join("source");
        let target = base.join("target");
        let ready = base.join("manifest-ready");
        let manifest = target.join("repositories/repo-process-kill/manifests/snap-process-kill");
        let (keys, kek) = test_keys();
        let mut parked = false;
        create_repository_backup(
            &source,
            target.to_str().unwrap(),
            "repo-process-kill",
            &keys,
            1,
            &kek,
            Some("snap-process-kill"),
            64 * 1024,
            || {
                if manifest.is_file() && !parked {
                    parked = true;
                    fs::write(&ready, b"manifest-durable")?;
                    File::open(&base)?.sync_all()?;
                    std::thread::sleep(std::time::Duration::from_secs(30));
                }
                Ok(())
            },
        )
        .await
        .expect("child backup should only finish if parent failed to SIGKILL it");
    }

    #[tokio::test]
    async fn process_sigkill_after_durable_manifest_resumes_same_snapshot() {
        use std::os::unix::process::ExitStatusExt;
        let temporary = tempfile::tempdir().unwrap();
        let base = temporary.path();
        let source = base.join("source");
        let target = base.join("target");
        let restored = base.join("restored");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&restored).unwrap();
        let payload = vec![0x42; 512 * 1024];
        fs::write(source.join("payload.bin"), &payload).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("backup::tests::backup_sigkill_child_helper")
            .arg("--nocapture")
            .env("SHNAS_BACKUP_SIGKILL_CHILD_ROOT", base)
            .spawn()
            .expect("spawn backup child");
        let ready = base.join("manifest-ready");
        for _ in 0..500 {
            if ready.is_file() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        if !ready.is_file() {
            let _ = child.kill();
            let _ = child.wait();
            panic!("child never reached durable-manifest crash point")
        }
        child.kill().expect("SIGKILL backup child");
        let status = child.wait().expect("wait backup child");
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        let (keys, kek) = test_keys();
        let manifest_path = target.join("repositories/repo-process-kill/manifests/snap-process-kill");
        assert!(manifest_path.is_file(), "durable manifest must survive process SIGKILL");
        let target_object = BackupTarget::new(target.to_str().unwrap()).unwrap();
        let manifest =
            read_repository_manifest(&target_object, "repo-process-kill", "snap-process-kill", &keys).await.unwrap();
        let generation = manifest["kek_generation"].as_str().unwrap();
        let digest = manifest["files"][0]["chunks"][0]["hash"].as_str().unwrap();
        let first_chunk = target.join(format!("repositories/repo-process-kill/chunks/{generation}/{digest}"));
        assert!(!first_chunk.exists(), "SIGKILL point is before the first chunk commit");
        assert_eq!(
            create_repository_backup(
                &source,
                target.to_str().unwrap(),
                "repo-process-kill",
                &keys,
                1,
                &kek,
                Some("snap-process-kill"),
                64 * 1024,
                || Ok(())
            )
            .await
            .expect("resume killed backup"),
            "snap-process-kill"
        );
        assert!(first_chunk.is_file(), "resume fills objects referenced by durable manifest");
        assert_eq!(
            restore_repository_backup(
                target.to_str().unwrap(),
                "repo-process-kill",
                "snap-process-kill",
                &restored,
                &keys,
                &kek,
                false,
                || Ok(())
            )
            .await
            .expect("restore resumed backup"),
            "committed"
        );
        assert_eq!(fs::read(restored.join("payload.bin")).unwrap(), payload);
        assert_eq!(finalize_restore(&restored, || Ok(())).unwrap(), "finalized");
    }

    #[tokio::test]
    async fn manifest_is_durable_before_chunks_and_resume_fills_missing_objects() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let target_path = temporary.path().join("target");
        fs::create_dir(&source).expect("source");
        fs::write(source.join("payload.bin"), b"manifest first payload").expect("payload");
        let (keys, kek) = test_keys();
        let manifest_path = target_path.join("repositories/repo-resume/manifests/snap-partial");
        let mut tripped = false;
        let error = create_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-resume",
            &keys,
            1,
            &kek,
            Some("snap-partial"),
            64 * 1024,
            || {
                if manifest_path.is_file() && !tripped {
                    tripped = true;
                    anyhow::bail!("synthetic-after-manifest")
                }
                Ok(())
            },
        )
        .await
        .expect_err("crash after durable manifest");
        assert_eq!(error.to_string(), "synthetic-after-manifest");
        assert!(manifest_path.is_file(), "manifest must be durable before the first chunk write");
        let target = BackupTarget::new(target_path.to_str().unwrap()).expect("target");
        let manifest =
            read_repository_manifest(&target, "repo-resume", "snap-partial", &keys).await.expect("partial manifest");
        let digest = manifest["files"][0]["chunks"][0]["hash"].as_str().unwrap();
        let generation = manifest["kek_generation"].as_str().unwrap();
        let chunk_path = target_path.join(format!("repositories/repo-resume/chunks/{generation}/{digest}"));
        assert!(!chunk_path.exists(), "synthetic crash occurs before chunk creation");
        assert_eq!(
            create_repository_backup(
                &source,
                target_path.to_str().unwrap(),
                "repo-resume",
                &keys,
                1,
                &kek,
                Some("snap-partial"),
                64 * 1024,
                || Ok(())
            )
            .await
            .expect("resume partial snapshot"),
            "snap-partial"
        );
        assert!(chunk_path.is_file(), "resume must fill the missing chunk referenced by the durable manifest");
        fs::write(source.join("payload.bin"), b"before conflict").expect("conflict source");
        let conflict_manifest = target_path.join("repositories/repo-resume/manifests/snap-conflict");
        let mut conflict_tripped = false;
        create_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-resume",
            &keys,
            1,
            &kek,
            Some("snap-conflict"),
            64 * 1024,
            || {
                if conflict_manifest.is_file() && !conflict_tripped {
                    conflict_tripped = true;
                    anyhow::bail!("synthetic-after-manifest")
                }
                Ok(())
            },
        )
        .await
        .expect_err("second partial crash");
        fs::write(source.join("payload.bin"), b"after conflict").expect("mutate after manifest");
        let changed_digest = sha(b"after conflict");
        let changed_chunk = target_path.join(format!("repositories/repo-resume/chunks/{generation}/{changed_digest}"));
        let conflict = create_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-resume",
            &keys,
            1,
            &kek,
            Some("snap-conflict"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect_err("source changed after durable manifest");
        assert_eq!(conflict.to_string(), "snapshot-id-conflict");
        assert!(!changed_chunk.exists(), "manifest conflict must fence changed-source chunks before upload");
    }

    #[tokio::test]
    async fn scoped_repository_manifest_binds_source_identity() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let target_path = temporary.path().join("target");
        let destination = temporary.path().join("destination");
        fs::create_dir(&source).expect("source");
        fs::create_dir(&destination).expect("destination");
        fs::write(source.join("bound.txt"), b"identity").expect("payload");
        let (keys, kek) = test_keys();
        create_scoped_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-bound",
            "home",
            "owner-1",
            &keys,
            1,
            &kek,
            Some("snap-bound"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("scoped backup");
        let target = BackupTarget::new(target_path.to_str().unwrap()).expect("target");
        let manifest = read_repository_manifest(&target, "repo-bound", "snap-bound", &keys).await.expect("manifest");
        assert_eq!(manifest["source"]["repository_id"], "repo-bound");
        assert_eq!(manifest["source"]["scope"], "home");
        assert_eq!(manifest["source"]["owner_id"], "owner-1");
        assert_eq!(
            create_scoped_repository_backup(
                &source,
                target_path.to_str().unwrap(),
                "repo-bound",
                "home",
                "owner-1",
                &keys,
                1,
                &kek,
                Some("snap-bound"),
                64 * 1024,
                || Ok(())
            )
            .await
            .expect("resume completed manifest"),
            "snap-bound"
        );
        let scope_mismatch = restore_scoped_repository_backup(
            target_path.to_str().unwrap(),
            "repo-bound",
            "shared",
            "owner-1",
            "snap-bound",
            &destination,
            &keys,
            &kek,
            true,
            || Ok(()),
        )
        .await
        .expect_err("scope mismatch");
        assert_eq!(scope_mismatch.to_string(), "backup-source-identity-mismatch");
        let owner_mismatch = restore_scoped_repository_backup(
            target_path.to_str().unwrap(),
            "repo-bound",
            "home",
            "owner-2",
            "snap-bound",
            &destination,
            &keys,
            &kek,
            true,
            || Ok(()),
        )
        .await
        .expect_err("owner mismatch");
        assert_eq!(owner_mismatch.to_string(), "backup-source-identity-mismatch");
        let repository_mismatch = restore_scoped_repository_backup(
            target_path.to_str().unwrap(),
            "repo-other",
            "home",
            "owner-1",
            "snap-bound",
            &destination,
            &keys,
            &kek,
            true,
            || Ok(()),
        )
        .await
        .expect_err("repository mismatch");
        assert!(repository_mismatch.to_string().contains("backup-manifest"));
        assert_eq!(
            restore_scoped_repository_backup(
                target_path.to_str().unwrap(),
                "repo-bound",
                "home",
                "owner-1",
                "snap-bound",
                &destination,
                &keys,
                &kek,
                true,
                || Ok(())
            )
            .await
            .expect("matching verify"),
            "verified"
        );
        fs::write(source.join("bound.txt"), b"changed after completed manifest").expect("mutate source");
        let conflict = create_scoped_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-bound",
            "home",
            "owner-1",
            &keys,
            1,
            &kek,
            Some("snap-bound"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect_err("changed resume must conflict");
        assert_eq!(conflict.to_string(), "snapshot-id-conflict");
    }

    #[tokio::test]
    async fn scoped_shared_logical_metadata_is_authenticated_and_filtered() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let target_path = temporary.path().join("target");
        fs::create_dir_all(source.join("folder/.uploads")).expect("nested folder");
        fs::write(source.join("visible.txt"), b"visible").expect("visible file");
        fs::write(source.join("folder/.uploads/user.txt"), b"nested").expect("nested file");
        let (keys, kek) = test_keys();
        let metadata = json!({"shared_owners":{"visible.txt":"user-a","folder/.uploads/user.txt":"user-b","missing.txt":"stale-user",".uploads/hidden.part":"hidden-user"}});
        create_scoped_repository_backup_with_metadata(
            &source,
            target_path.to_str().unwrap(),
            "repo-shared-meta",
            "shared",
            "owner-1",
            &metadata,
            &keys,
            1,
            &kek,
            Some("snap-shared-meta"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("shared metadata backup");
        let target = BackupTarget::new(target_path.to_str().unwrap()).expect("target");
        let manifest =
            read_repository_manifest(&target, "repo-shared-meta", "snap-shared-meta", &keys).await.expect("manifest");
        assert_eq!(manifest["logical_metadata"]["shared_owners_complete"], true);
        assert_eq!(manifest["logical_metadata"]["shared_owners"]["visible.txt"], "user-a");
        assert_eq!(manifest["logical_metadata"]["shared_owners"]["folder/.uploads/user.txt"], "user-b");
        assert!(manifest["logical_metadata"]["shared_owners"].get("missing.txt").is_none());
        assert!(manifest["logical_metadata"]["shared_owners"].get(".uploads/hidden.part").is_none());
        let mut tampered = manifest.clone();
        tampered["logical_metadata"]["shared_owners"]["visible.txt"] = json!("attacker");
        let error =
            manifest_chunk_objects(&tampered).expect_err("logical metadata must be authenticated by inventory hash");
        assert_eq!(error.to_string(), "backup-manifest-hash-mismatch");
    }

    #[tokio::test]
    async fn scoped_backup_excludes_internal_state_and_restore_preserves_live_internal() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let target_path = temporary.path().join("target");
        let destination = temporary.path().join("destination");
        fs::create_dir_all(source.join(".uploads")).expect("source internal");
        fs::create_dir_all(source.join("folder/.uploads")).expect("nested user directory");
        fs::write(source.join("visible.txt"), b"backup-visible").expect("visible source");
        fs::write(source.join(".uploads/stale.part"), b"must-not-back-up").expect("stale upload");
        fs::write(source.join("folder/.uploads/user.txt"), b"nested-user-data").expect("nested user data");
        fs::create_dir_all(destination.join(".uploads")).expect("live internal");
        fs::write(destination.join("visible.txt"), b"live-newer").expect("live visible");
        fs::write(destination.join(".uploads/live.part"), b"preserve-current-internal").expect("live upload");
        let (keys, kek) = test_keys();
        create_scoped_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-internal",
            "home",
            "owner-1",
            &keys,
            1,
            &kek,
            Some("snap-internal"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("scoped backup");
        let target = BackupTarget::new(target_path.to_str().unwrap()).expect("target");
        let manifest =
            read_repository_manifest(&target, "repo-internal", "snap-internal", &keys).await.expect("manifest");
        let files = manifest["files"].as_array().unwrap();
        let directories = manifest["directories"].as_array().unwrap();
        assert!(!files.iter().any(|entry| entry["path"].as_str().unwrap_or("").starts_with(".uploads/")));
        assert!(!directories.iter().any(|entry| entry["path"] == ".uploads"));
        assert!(
            files.iter().any(|entry| entry["path"] == "folder/.uploads/user.txt"),
            "nested internal-named user directory must remain user data"
        );
        assert_eq!(
            restore_scoped_repository_backup(
                target_path.to_str().unwrap(),
                "repo-internal",
                "home",
                "owner-1",
                "snap-internal",
                &destination,
                &keys,
                &kek,
                false,
                || Ok(())
            )
            .await
            .expect("scoped restore"),
            "committed"
        );
        assert_eq!(fs::read(destination.join("visible.txt")).unwrap(), b"backup-visible");
        assert_eq!(fs::read(destination.join("folder/.uploads/user.txt")).unwrap(), b"nested-user-data");
        let live_internal = destination.join(".uploads/live.part");
        assert_eq!(fs::read(&live_internal).unwrap(), b"preserve-current-internal");
        assert!(
            !destination.join(".uploads/stale.part").exists(),
            "backup-internal state must not replace current live internal state"
        );
        let record = read_journal(&journal_path(&destination), &destination).expect("committed journal");
        let rollback = PathBuf::from(record["old"].as_str().unwrap());
        let rollback_internal = rollback.join(".uploads/live.part");
        assert_ne!(
            fs::metadata(&live_internal).unwrap().ino(),
            fs::metadata(&rollback_internal).unwrap().ino(),
            "live internal state must not share an inode with the rollback generation"
        );
        fs::write(&live_internal, b"live-mutated-after-cutover").unwrap();
        assert_eq!(
            fs::read(&rollback_internal).unwrap(),
            b"preserve-current-internal",
            "post-cutover live writes must not mutate the retained rollback generation"
        );
        assert_eq!(finalize_restore(&destination, || Ok(())).expect("finalize"), "finalized");
    }

    #[tokio::test]
    async fn repository_retention_preserves_shared_chunks_and_deletes_stale_only_chunks() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let target_path = temporary.path().join("target");
        let restored = temporary.path().join("restored");
        fs::create_dir(&source).expect("source");
        fs::write(source.join("shared.txt"), b"shared payload").expect("shared");
        fs::write(source.join("reused-after-plan.txt"), b"reused after plan").expect("reused");
        fs::write(source.join("obsolete.txt"), b"obsolete only").expect("obsolete");
        let (keys, kek) = test_keys();
        create_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-retention",
            &keys,
            1,
            &kek,
            Some("snap-old"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("old backup");
        fs::remove_file(source.join("reused-after-plan.txt")).expect("remove reused source");
        fs::remove_file(source.join("obsolete.txt")).expect("remove obsolete source");
        fs::write(source.join("retained.txt"), b"retained only").expect("retained");
        create_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-retention",
            &keys,
            1,
            &kek,
            Some("snap-new"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("new backup");
        let target = BackupTarget::new(target_path.to_str().unwrap()).expect("target");
        let old = read_repository_manifest(&target, "repo-retention", "snap-old", &keys).await.expect("old manifest");
        let new = read_repository_manifest(&target, "repo-retention", "snap-new", &keys).await.expect("new manifest");
        let generation = old["kek_generation"].as_str().unwrap();
        let old_shared=old["files"].as_array().unwrap().iter().find(|entry|entry["path"]=="shared.txt").unwrap()["chunks"][0]["hash"].as_str().unwrap().to_owned();
        let old_reused = old["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["path"] == "reused-after-plan.txt")
            .unwrap()["chunks"][0]["hash"]
            .as_str()
            .unwrap()
            .to_owned();
        let old_obsolete =
            old["files"].as_array().unwrap().iter().find(|entry| entry["path"] == "obsolete.txt").unwrap()["chunks"][0]
                ["hash"]
                .as_str()
                .unwrap()
                .to_owned();
        let new_shared=new["files"].as_array().unwrap().iter().find(|entry|entry["path"]=="shared.txt").unwrap()["chunks"][0]["hash"].as_str().unwrap().to_owned();
        assert_eq!(old_shared, new_shared);
        let shared_path = target_path.join(format!("repositories/repo-retention/chunks/{generation}/{old_shared}"));
        let reused_path = target_path.join(format!("repositories/repo-retention/chunks/{generation}/{old_reused}"));
        let obsolete_path = target_path.join(format!("repositories/repo-retention/chunks/{generation}/{old_obsolete}"));
        assert!(shared_path.is_file() && reused_path.is_file() && obsolete_path.is_file());
        let plan = plan_repository_prune(
            target_path.to_str().unwrap(),
            "repo-retention",
            &["snap-old".to_owned()],
            &["snap-new".to_owned()],
            &keys,
        )
        .await
        .expect("plan prune");
        assert_eq!(plan["repository"], "repo-retention");
        assert!(plan["plan_hash"].as_str().is_some());
        let mut tampered = plan.clone();
        tampered["deletable_chunks"] = json!(["chunks/bad/deadbeef"]);
        let tamper_error =
            execute_repository_prune_plan(target_path.to_str().unwrap(), &tampered, &["snap-new".to_owned()], &keys)
                .await
                .expect_err("tampered plan must fail before deletion");
        assert!(matches!(
            tamper_error.to_string().as_str(),
            "backup-prune-plan-hash-mismatch" | "invalid-backup-prune-plan"
        ));
        fs::write(source.join("reused-after-plan.txt"), b"reused after plan")
            .expect("reintroduce planned stale content");
        create_repository_backup(
            &source,
            target_path.to_str().unwrap(),
            "repo-retention",
            &keys,
            1,
            &kek,
            Some("snap-later"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("later backup");
        let later =
            read_repository_manifest(&target, "repo-retention", "snap-later", &keys).await.expect("later manifest");
        let later_reused = later["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["path"] == "reused-after-plan.txt")
            .unwrap()["chunks"][0]["hash"]
            .as_str()
            .unwrap();
        assert_eq!(
            later_reused, old_reused,
            "later retained snapshot must reuse the chunk that looked stale when the plan was created"
        );
        let stale_manifest = target_path.join("repositories/repo-retention/manifests/snap-old");
        assert!(stale_manifest.is_file());
        fs::remove_file(&stale_manifest).expect("simulate crash after stale manifest deletion");
        assert!(reused_path.is_file() && obsolete_path.is_file(), "crash point must occur before chunk GC");
        let protected = vec!["snap-new".to_owned(), "snap-later".to_owned()];
        let result = execute_repository_prune_plan(target_path.to_str().unwrap(), &plan, &protected, &keys)
            .await
            .expect("resume prune after manifest deletion");
        assert_eq!(result["deleted_manifests"], 0);
        assert_eq!(result["deleted_chunks"], 1);
        assert_eq!(result["skipped_protected_chunks"], 1);
        assert!(!stale_manifest.exists());
        assert!(target_path.join("repositories/repo-retention/manifests/snap-new").is_file());
        assert!(target_path.join("repositories/repo-retention/manifests/snap-later").is_file());
        assert!(shared_path.is_file(), "shared retained chunk must survive resumed GC");
        assert!(reused_path.is_file(), "chunk reused by a snapshot created after the plan must survive");
        assert!(!obsolete_path.exists(), "truly stale-only chunk should be deleted");
        let resumed = execute_repository_prune_plan(target_path.to_str().unwrap(), &plan, &protected, &keys)
            .await
            .expect("idempotent prune resume");
        assert_eq!(resumed["deleted_manifests"], 0);
        assert_eq!(resumed["deleted_chunks"], 0);
        assert_eq!(resumed["skipped_protected_chunks"], 1);
        assert!(shared_path.is_file() && reused_path.is_file());
        fs::create_dir(&restored).expect("restore destination");
        assert_eq!(
            restore_repository_backup(
                target_path.to_str().unwrap(),
                "repo-retention",
                "snap-later",
                &restored,
                &keys,
                &kek,
                false,
                || Ok(())
            )
            .await
            .expect("retained restore"),
            "committed"
        );
        assert_eq!(fs::read(restored.join("shared.txt")).unwrap(), b"shared payload");
        assert_eq!(fs::read(restored.join("retained.txt")).unwrap(), b"retained only");
        assert_eq!(fs::read(restored.join("reused-after-plan.txt")).unwrap(), b"reused after plan");
        assert_eq!(finalize_restore(&restored, || Ok(())).expect("finalize"), "finalized");
    }

    #[test]
    fn restore_candidate_is_created_private_for_all_manifest_versions() {
        let temporary = tempfile::tempdir().unwrap();
        let candidate = temporary.path().join("candidate");
        create_candidate(&candidate).unwrap();
        assert_eq!(fs::metadata(&candidate).unwrap().mode() & 0o7777, 0o700);
        remove_candidate(&candidate).unwrap();
    }

    #[test]
    fn restore_control_files_reject_symlink_and_hardlink_substitution() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("restored");
        fs::create_dir(&root).unwrap();
        let outside = temporary.path().join("outside");
        fs::write(&outside, b"outside").unwrap();
        let lock_path =
            root.parent().unwrap().join(format!(".{}.restore.lock", root.file_name().unwrap().to_string_lossy()));
        std::os::unix::fs::symlink(&outside, &lock_path).unwrap();
        assert_eq!(restore_lock(&root).expect_err("symlink lock must fail closed").to_string(), "unsafe-restore-lock");
        fs::remove_file(&lock_path).unwrap();
        let journal = journal_path(&root);
        std::os::unix::fs::symlink(&outside, &journal).unwrap();
        assert!(read_journal(&journal, &root).is_err(), "symlink journal must not be followed");
        fs::remove_file(&journal).unwrap();
        fs::write(&journal, b"{}").unwrap();
        fs::hard_link(&journal, temporary.path().join("journal-alias")).unwrap();
        assert_eq!(
            read_journal(&journal, &root).expect_err("hardlinked journal must fail closed").to_string(),
            "invalid-restore-journal"
        );
        assert_eq!(fs::read(&outside).unwrap(), b"outside");
    }

    #[test]
    fn cutover_rechecks_root_and_staged_identity_after_fsync() {
        use std::os::unix::fs::symlink;
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("root");
        let staged = temporary.path().join("staged");
        let displaced = temporary.path().join("staged-original");
        let outside = temporary.path().join("outside");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("old.txt"), b"old").unwrap();
        fs::create_dir(&staged).unwrap();
        fs::write(staged.join("new.txt"), b"new").unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("outside.txt"), b"outside").unwrap();
        let mut fences = 0;
        let error = cutover(&root, &staged, || {
            fences += 1;
            if fences == 2 {
                fs::rename(&staged, &displaced)?;
                symlink(&outside, &staged)?;
            }
            Ok(())
        })
        .expect_err("staged replacement after fsync must abort before journal/rename");
        assert_eq!(error.to_string(), "restore-generation-changed");
        assert_eq!(fs::read(root.join("old.txt")).unwrap(), b"old");
        assert_eq!(fs::read(displaced.join("new.txt")).unwrap(), b"new");
        assert_eq!(fs::read(outside.join("outside.txt")).unwrap(), b"outside");
        assert!(fs::symlink_metadata(&staged).unwrap().file_type().is_symlink());
        assert!(!journal_path(&root).exists());
    }

    #[test]
    fn version2_restore_journal_binds_crash_recovery_to_expected_inodes() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("root");
        let staged = temporary.path().join("staged");
        let old = temporary.path().join(".root.restore-old-22222222222222222222222222222222");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("old.txt"), b"old").unwrap();
        fs::create_dir(&staged).unwrap();
        fs::write(staged.join("new.txt"), b"new").unwrap();
        let root_sig = restore_dir_signature(&root, "test").unwrap().unwrap();
        let staged_sig = restore_dir_signature(&staged, "test").unwrap().unwrap();
        fs::rename(&root, &old).unwrap();
        fs::rename(&staged, &root).unwrap();
        let journal = journal_path(&root);
        write_journal(&journal,&json!({"version":2,"state":"old_moved","root":root.to_string_lossy(),"staged":staged.to_string_lossy(),"old":old.to_string_lossy(),"root_dev":root_sig.0,"root_ino":root_sig.1,"root_mtime_sec":root_sig.2,"root_mtime_nsec":root_sig.3,"staged_dev":staged_sig.0,"staged_ino":staged_sig.1,"staged_mtime_sec":staged_sig.2,"staged_mtime_nsec":staged_sig.3})).unwrap();
        assert_eq!(recover_restore(&root, || Ok(())).unwrap(), "completed");
        assert_eq!(read_journal(&journal, &root).unwrap()["state"], "committed");
        assert_eq!(finalize_restore(&root, || Ok(())).unwrap(), "finalized");
        assert_eq!(fs::read(root.join("new.txt")).unwrap(), b"new");
        assert!(!old.exists());
        let bad_root = temporary.path().join("bad-root");
        let bad_old = temporary.path().join(".bad-root.restore-old-33333333333333333333333333333333");
        let expected_staged = temporary.path().join("expected-staged");
        fs::create_dir(&bad_old).unwrap();
        set_mtime(&bad_old, 1_500_000_000, 111_111_111).unwrap();
        let original_sig = restore_dir_signature(&bad_old, "test").unwrap().unwrap();
        fs::create_dir(&expected_staged).unwrap();
        set_mtime(&expected_staged, 1_600_000_000, 222_222_222).unwrap();
        let expected_staged_sig = restore_dir_signature(&expected_staged, "test").unwrap().unwrap();
        fs::remove_dir(&expected_staged).unwrap();
        fs::create_dir(&bad_root).unwrap();
        fs::write(bad_root.join("replacement.txt"), b"replacement").unwrap();
        let bad_journal = journal_path(&bad_root);
        write_journal(&bad_journal,&json!({"version":2,"state":"old_moved","root":bad_root.to_string_lossy(),"staged":expected_staged.to_string_lossy(),"old":bad_old.to_string_lossy(),"root_dev":original_sig.0,"root_ino":original_sig.1,"root_mtime_sec":original_sig.2,"root_mtime_nsec":original_sig.3,"staged_dev":expected_staged_sig.0,"staged_ino":expected_staged_sig.1,"staged_mtime_sec":expected_staged_sig.2,"staged_mtime_nsec":expected_staged_sig.3})).unwrap();
        assert_eq!(
            recover_restore(&bad_root, || Ok(()))
                .expect_err(
                    "replacement root must not be mistaken for the committed staged generation even after inode reuse"
                )
                .to_string(),
            "restore-generation-changed"
        );
        assert_eq!(fs::read(bad_root.join("replacement.txt")).unwrap(), b"replacement");
        assert!(bad_old.is_dir());
        assert!(bad_journal.is_file());
    }

    #[test]
    fn version2_prepared_journal_recovers_root_moved_before_state_update() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("root");
        let staged = temporary.path().join("staged");
        let old = temporary.path().join(".root.restore-old-44444444444444444444444444444444");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("old.txt"), b"old-generation").unwrap();
        fs::create_dir(&staged).unwrap();
        fs::write(staged.join("new.txt"), b"new-generation").unwrap();
        set_mtime(&root, 1_700_000_000, 111_222_333).unwrap();
        set_mtime(&staged, 1_700_000_100, 444_555_666).unwrap();
        let root_sig = restore_dir_signature(&root, "test").unwrap().unwrap();
        let staged_sig = restore_dir_signature(&staged, "test").unwrap().unwrap();
        let journal = journal_path(&root);
        write_journal(&journal,&json!({"version":2,"state":"prepared","root":root.to_string_lossy(),"staged":staged.to_string_lossy(),"old":old.to_string_lossy(),"root_dev":root_sig.0,"root_ino":root_sig.1,"root_mtime_sec":root_sig.2,"root_mtime_nsec":root_sig.3,"staged_dev":staged_sig.0,"staged_ino":staged_sig.1,"staged_mtime_sec":staged_sig.2,"staged_mtime_nsec":staged_sig.3})).unwrap();
        fs::rename(&root, &old).unwrap();
        assert_eq!(recover_restore(&root, || Ok(())).unwrap(), "rolled-back");
        assert_eq!(fs::read(root.join("old.txt")).unwrap(), b"old-generation");
        assert!(!staged.exists());
        assert!(!old.exists());
        assert!(!journal.exists());
    }

    #[tokio::test]
    async fn version2_committed_finalize_allows_live_root_mtime_change() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let restored = temporary.path().join("restored");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("new.txt"), b"new-generation").unwrap();
        fs::create_dir(&restored).unwrap();
        fs::write(restored.join("old.txt"), b"old-generation").unwrap();
        let (keys, kek) = test_keys();
        let id = create_backup(
            &source,
            target.to_str().unwrap(),
            &keys,
            1,
            &kek,
            Some("journal-v2-live-mtime"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .unwrap();
        assert_eq!(
            restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, false, || Ok(())).await.unwrap(),
            "committed"
        );
        let journal = journal_path(&restored);
        let record = read_journal(&journal, &restored).unwrap();
        assert_eq!(record["version"], 2);
        assert_eq!(record["state"], "committed");
        set_mtime(&restored, 1_800_000_000, 777_888_999).unwrap();
        fs::write(restored.join("live-after-commit.txt"), b"live").unwrap();
        assert_eq!(recover_restore(&restored, || Ok(())).unwrap(), "completed");
        assert_eq!(finalize_restore(&restored, || Ok(())).unwrap(), "finalized");
        assert_eq!(fs::read(restored.join("new.txt")).unwrap(), b"new-generation");
        assert_eq!(fs::read(restored.join("live-after-commit.txt")).unwrap(), b"live");
    }

    #[tokio::test]
    async fn version2_committed_rejects_mutated_rollback_generation() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let restored = temporary.path().join("restored");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("new.txt"), b"new-generation").unwrap();
        fs::create_dir(&restored).unwrap();
        fs::write(restored.join("old.txt"), b"old-generation").unwrap();
        let (keys, kek) = test_keys();
        let id = create_backup(
            &source,
            target.to_str().unwrap(),
            &keys,
            1,
            &kek,
            Some("journal-v2-old-mutation"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .unwrap();
        assert_eq!(
            restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, false, || Ok(())).await.unwrap(),
            "committed"
        );
        let journal = journal_path(&restored);
        let record = read_journal(&journal, &restored).unwrap();
        let old = PathBuf::from(record["old"].as_str().unwrap());
        assert!(old.is_dir());
        fs::write(old.join("unexpected.txt"), b"mutated-rollback").unwrap();
        assert_eq!(
            recover_restore(&restored, || Ok(()))
                .expect_err("committed recovery must reject a mutated rollback generation")
                .to_string(),
            "restore-generation-changed"
        );
        assert_eq!(
            finalize_restore(&restored, || Ok(()))
                .expect_err("finalize must not delete a mutated rollback generation")
                .to_string(),
            "restore-generation-changed"
        );
        assert_eq!(fs::read(restored.join("new.txt")).unwrap(), b"new-generation");
        assert_eq!(fs::read(old.join("unexpected.txt")).unwrap(), b"mutated-rollback");
        assert!(journal.is_file());
    }

    #[test]
    fn restore_recovery_and_finalize_reject_symlinked_generations() {
        use std::os::unix::fs::symlink;
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("restored");
        let staged = temporary.path().join(".shnas-restore-candidate-crash");
        let old = temporary.path().join(".restored.restore-old-11111111111111111111111111111111");
        let outside = temporary.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep.txt"), b"outside").unwrap();
        symlink(&outside, &old).unwrap();
        let journal = journal_path(&root);
        write_journal(&journal,&json!({"version":1,"state":"old_moved","root":root.to_string_lossy(),"staged":staged.to_string_lossy(),"old":old.to_string_lossy()})).unwrap();
        assert_eq!(
            recover_restore(&root, || Ok(()))
                .expect_err("recovery must not rename a substituted symlink generation")
                .to_string(),
            "unsafe-restore-generation"
        );
        assert!(!root.exists());
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside");
        assert!(journal.exists());
        fs::remove_file(&old).unwrap();
        fs::remove_file(&journal).unwrap();
        fs::create_dir(&root).unwrap();
        symlink(&outside, &old).unwrap();
        write_journal(&journal,&json!({"version":1,"state":"committed","root":root.to_string_lossy(),"staged":staged.to_string_lossy(),"old":old.to_string_lossy()})).unwrap();
        assert_eq!(
            finalize_restore(&root, || Ok(()))
                .expect_err("finalize must not recursively remove through a substituted generation")
                .to_string(),
            "unsafe-restore-generation"
        );
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside");
        assert!(journal.exists());
    }

    #[test]
    fn prepared_restore_recovery_removes_staged_candidate() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let root = temporary.path().join("restored");
        let staged = temporary.path().join(".shnas-restore-candidate-crash");
        let old = temporary.path().join(".restored.restore-old-00000000000000000000000000000000");
        fs::create_dir(&root).expect("live root");
        fs::write(root.join("live.txt"), b"live").expect("live file");
        fs::create_dir(&staged).expect("staged root");
        fs::write(staged.join("new.txt"), b"new").expect("staged file");
        let journal = journal_path(&root);
        write_journal(&journal,&json!({"version":1,"state":"prepared","root":root.to_string_lossy(),"staged":staged.to_string_lossy(),"old":old.to_string_lossy()})).expect("prepared journal");
        assert_eq!(recover_restore(&root, || Ok(())).expect("recover prepared"), "rolled-back");
        assert_eq!(fs::read(root.join("live.txt")).unwrap(), b"live");
        assert!(!staged.exists(), "crash recovery must remove the abandoned staged candidate");
        assert!(!journal.exists());
        assert!(!old.exists());
    }

    #[tokio::test]
    async fn committed_restore_blocks_second_restore_until_finalize() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let restored = temporary.path().join("restored");
        fs::create_dir(&source).expect("source");
        fs::write(source.join("file.txt"), b"generation").expect("source file");
        fs::create_dir(&restored).expect("restore root");
        fs::write(restored.join("old.txt"), b"old").expect("old file");
        let (keys, kek) = test_keys();
        let id = create_backup(
            &source,
            target.to_str().unwrap(),
            &keys,
            1,
            &kek,
            Some("phase3-finalize-gap"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("backup");
        assert_eq!(
            restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, false, || Ok(()))
                .await
                .expect("first restore"),
            "committed"
        );
        assert_eq!(recover_restore(&restored, || Ok(())).expect("recover committed"), "completed");
        let error = restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, false, || Ok(()))
            .await
            .expect_err("second restore must remain blocked before finalization");
        assert_eq!(error.to_string(), "restore-recovery-required");
        assert_eq!(finalize_restore(&restored, || Ok(())).expect("finalize"), "finalized");
        assert_eq!(
            restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, false, || Ok(()))
                .await
                .expect("restore after finalize"),
            "committed"
        );
        assert_eq!(finalize_restore(&restored, || Ok(())).expect("finalize second"), "finalized");
    }

    #[tokio::test]
    async fn corrupt_chunk_is_detected_by_verify() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let destination = temporary.path().join("destination");
        fs::create_dir(&source).expect("source");
        fs::write(source.join("payload.bin"), vec![0x7b; 128 * 1024]).expect("payload");
        fs::create_dir(&destination).expect("destination");
        let (keys, kek) = test_keys();
        let id = create_backup(
            &source,
            target.to_str().unwrap(),
            &keys,
            1,
            &kek,
            Some("phase3-corrupt-chunk"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("backup");
        let backup_target = BackupTarget::new(target.to_str().unwrap()).expect("target");
        let manifest = read_manifest(&backup_target, &id, &keys).await.expect("manifest");
        let digest = manifest["files"][0]["chunks"][0]["hash"].as_str().expect("chunk hash");
        let generation = manifest["kek_generation"].as_str().expect("generation");
        let chunk = target.join("chunks").join(generation).join(digest);
        fs::write(&chunk, b"corrupt").expect("corrupt chunk");
        let error = restore_backup(target.to_str().unwrap(), &id, &destination, &keys, &kek, true, || Ok(()))
            .await
            .expect_err("verify must detect corrupt chunk");
        assert!(
            matches!(
                error.to_string().as_str(),
                "backup-chunk-corrupt" | "backup-authentication-failed" | "invalid-backup-encoding"
            ),
            "unexpected error: {error:#}"
        );
    }

    #[tokio::test]
    async fn local_target_inside_source_is_rejected() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let target = source.join("backup-target");
        fs::create_dir(&source).expect("source");
        fs::write(source.join("payload.txt"), b"payload").expect("payload");
        let (keys, kek) = test_keys();
        let error = create_backup(
            &source,
            target.to_str().unwrap(),
            &keys,
            1,
            &kek,
            Some("phase3-self-target-1"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect_err("target inside source must be rejected");
        assert_eq!(error.to_string(), "backup-target-inside-source");
    }

    #[tokio::test]
    async fn directory_symlink_is_rejected_fail_closed() {
        use std::os::unix::fs::symlink;
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        fs::create_dir(&source).expect("source");
        let external = temporary.path().join("external");
        fs::create_dir(&external).expect("external");
        fs::write(external.join("through-link.txt"), b"linked").expect("external file");
        symlink(&external, source.join("linked-dir")).expect("directory symlink");
        fs::write(source.join("regular.txt"), b"regular").expect("regular file");
        let (keys, kek) = test_keys();
        let error = create_backup(
            &source,
            target.to_str().unwrap(),
            &keys,
            1,
            &kek,
            Some("phase3-symlink-gap"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect_err("directory symlink must fail backup");
        assert_eq!(error.to_string(), "backup-source-contains-unsafe-entry");
    }

    #[tokio::test]
    async fn sqlite_wal_sidecars_are_excluded_while_committed_wal_data_is_preserved() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let restored = temporary.path().join("restored");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&restored).unwrap();
        let db = source.join("state.db");
        let conn = Connection::open(&db).unwrap();
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        conn.execute_batch("CREATE TABLE sample(id INTEGER PRIMARY KEY,value TEXT); INSERT INTO sample(value) VALUES('committed-in-wal');").unwrap();
        assert!(source.join("state.db-wal").is_file(), "WAL sidecar must exist while source connection stays open");
        assert!(source.join("state.db-shm").is_file(), "SHM sidecar must exist while source connection stays open");
        let (keys, kek) = test_keys();
        let id = create_backup(&source, target.to_str().unwrap(), &keys, 1, &kek, Some("wal-v3"), 64 * 1024, || Ok(()))
            .await
            .expect("WAL-mode backup");
        let backup_target = BackupTarget::new(target.to_str().unwrap()).unwrap();
        let manifest = read_manifest(&backup_target, &id, &keys).await.unwrap();
        let paths = manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["path"].as_str().unwrap())
            .collect::<BTreeSet<_>>();
        assert!(paths.contains("state.db"));
        assert!(!paths.contains("state.db-wal"));
        assert!(!paths.contains("state.db-shm"));
        assert!(!paths.contains("state.db-journal"));
        assert_eq!(
            restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, false, || Ok(())).await.unwrap(),
            "committed"
        );
        assert!(!restored.join("state.db-wal").exists());
        assert!(!restored.join("state.db-shm").exists());
        let restored_conn = Connection::open(restored.join("state.db")).unwrap();
        let value: String = restored_conn.query_row("SELECT value FROM sample", [], |row| row.get(0)).unwrap();
        assert_eq!(value, "committed-in-wal");
        drop(restored_conn);
        assert_eq!(finalize_restore(&restored, || Ok(())).unwrap(), "finalized");
        drop(conn);
    }

    #[tokio::test]
    async fn format_v3_preserves_literal_backslash_filename_without_aliasing_slash_path() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let restored = temporary.path().join("restored");
        fs::create_dir_all(source.join("literal")).unwrap();
        fs::create_dir(&restored).unwrap();
        fs::write(source.join("literal\\name.txt"), b"backslash-name").unwrap();
        fs::write(source.join("literal/name.txt"), b"slash-path").unwrap();
        let (keys, kek) = test_keys();
        let id = create_backup(
            &source,
            target.to_str().unwrap(),
            &keys,
            1,
            &kek,
            Some("backslash-v3"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("backup distinct linux paths");
        let backup_target = BackupTarget::new(target.to_str().unwrap()).unwrap();
        let manifest = read_manifest(&backup_target, &id, &keys).await.unwrap();
        let paths = manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["path"].as_str().unwrap().to_owned())
            .collect::<BTreeSet<_>>();
        assert!(paths.contains("literal\\name.txt"));
        assert!(paths.contains("literal/name.txt"));
        assert_eq!(paths.len(), 2);
        assert_eq!(
            restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, false, || Ok(())).await.unwrap(),
            "committed"
        );
        assert_eq!(fs::read(restored.join("literal\\name.txt")).unwrap(), b"backslash-name");
        assert_eq!(fs::read(restored.join("literal/name.txt")).unwrap(), b"slash-path");
        assert_eq!(finalize_restore(&restored, || Ok(())).unwrap(), "finalized");
    }

    #[tokio::test]
    async fn format_v3_preserves_sparse_layout_without_materializing_holes() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let restored = temporary.path().join("restored");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&restored).unwrap();
        let path = source.join("sparse.bin");
        let logical_size = 64u64 * 1024 * 1024;
        let mut file = OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap();
        file.set_len(logical_size).unwrap();
        file.seek(SeekFrom::Start(4096)).unwrap();
        file.write_all(b"sparse-begin").unwrap();
        file.seek(SeekFrom::Start(logical_size - 8192)).unwrap();
        file.write_all(b"sparse-end").unwrap();
        file.sync_all().unwrap();
        drop(file);
        let source_file = File::open(&path).unwrap();
        let source_extents = sparse_extents(&source_file, logical_size)
            .unwrap()
            .expect("validation filesystem must support SEEK_DATA/SEEK_HOLE");
        let source_data_bytes = source_extents.iter().map(|(start, end)| end - start).sum::<u64>();
        assert!(source_data_bytes < logical_size / 4, "source should be genuinely sparse for this regression");
        let (keys, kek) = test_keys();
        let id =
            create_backup(&source, target.to_str().unwrap(), &keys, 1, &kek, Some("sparse-v3"), 64 * 1024, || Ok(()))
                .await
                .expect("sparse backup");
        let backup_target = BackupTarget::new(target.to_str().unwrap()).unwrap();
        let manifest = read_manifest(&backup_target, &id, &keys).await.unwrap();
        let entry = manifest["files"].as_array().unwrap().iter().find(|entry| entry["path"] == "sparse.bin").unwrap();
        assert_eq!(entry["size"].as_u64(), Some(logical_size));
        let stored_data_bytes =
            entry["chunks"].as_array().unwrap().iter().map(|chunk| chunk["size"].as_u64().unwrap()).sum::<u64>();
        assert!(stored_data_bytes < logical_size / 4, "hole bytes must not be chunked into backup objects");
        assert!(
            entry["chunks"].as_array().unwrap().iter().any(|chunk| chunk["offset"].as_u64().unwrap() > 0),
            "sparse chunks must carry authenticated offsets"
        );
        assert_eq!(manifest_stats(&manifest).unwrap(), (1, logical_size as i64, 3));
        assert_eq!(
            restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, false, || Ok(())).await.unwrap(),
            "committed"
        );
        let restored_path = restored.join("sparse.bin");
        let restored_meta = fs::metadata(&restored_path).unwrap();
        assert_eq!(restored_meta.len(), logical_size);
        let mut restored_file = File::open(&restored_path).unwrap();
        let mut begin = [0u8; 12];
        restored_file.seek(SeekFrom::Start(4096)).unwrap();
        restored_file.read_exact(&mut begin).unwrap();
        assert_eq!(&begin, b"sparse-begin");
        let mut middle = [1u8; 16];
        restored_file.seek(SeekFrom::Start(logical_size / 2)).unwrap();
        restored_file.read_exact(&mut middle).unwrap();
        assert_eq!(middle, [0u8; 16]);
        let mut end = [0u8; 10];
        restored_file.seek(SeekFrom::Start(logical_size - 8192)).unwrap();
        restored_file.read_exact(&mut end).unwrap();
        assert_eq!(&end, b"sparse-end");
        let restored_extents =
            sparse_extents(&restored_file, logical_size).unwrap().expect("restored sparse detection");
        let restored_data_bytes = restored_extents.iter().map(|(start, end)| end - start).sum::<u64>();
        assert!(
            restored_data_bytes < logical_size / 4,
            "restore must preserve holes instead of allocating logical zero ranges"
        );
        assert_eq!(finalize_restore(&restored, || Ok(())).unwrap(), "finalized");
    }

    #[tokio::test]
    async fn format_v3_preserves_all_hole_file_size_with_zero_chunks() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let restored = temporary.path().join("restored");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&restored).unwrap();
        let logical_size = 16u64 * 1024 * 1024;
        let hole = OpenOptions::new().write(true).create_new(true).open(source.join("all-hole.bin")).unwrap();
        hole.set_len(logical_size).unwrap();
        hole.sync_all().unwrap();
        drop(hole);
        let (keys, kek) = test_keys();
        let id =
            create_backup(&source, target.to_str().unwrap(), &keys, 1, &kek, Some("all-hole-v3"), 64 * 1024, || Ok(()))
                .await
                .unwrap();
        let backup_target = BackupTarget::new(target.to_str().unwrap()).unwrap();
        let manifest = read_manifest(&backup_target, &id, &keys).await.unwrap();
        let entry = &manifest["files"][0];
        assert_eq!(entry["size"].as_u64(), Some(logical_size));
        assert_eq!(
            entry["chunks"].as_array().unwrap().len(),
            0,
            "an all-hole file must not create zero-data backup chunks"
        );
        assert_eq!(
            restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, false, || Ok(())).await.unwrap(),
            "committed"
        );
        let restored_path = restored.join("all-hole.bin");
        let meta = fs::metadata(&restored_path).unwrap();
        assert_eq!(meta.len(), logical_size);
        let file = File::open(&restored_path).unwrap();
        assert!(sparse_extents(&file, logical_size).unwrap().expect("sparse support").is_empty());
        assert_eq!(finalize_restore(&restored, || Ok(())).unwrap(), "finalized");
    }

    #[tokio::test]
    async fn format_v3_preserves_hardlink_identity() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let restored = temporary.path().join("restored");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&restored).unwrap();
        fs::write(source.join("a.txt"), b"hardlink-payload").unwrap();
        fs::hard_link(source.join("a.txt"), source.join("b.txt")).unwrap();
        let xattrs = json!([{"name":B64.encode(b"user.shnas.hardlink"),"value":B64.encode(b"shared-inode")}]);
        apply_managed_xattrs(&source.join("a.txt"), false, &xattrs).unwrap();
        set_mtime(&source.join("a.txt"), 1_700_100_001, 444_000_000).unwrap();
        let (keys, kek) = test_keys();
        let id =
            create_backup(&source, target.to_str().unwrap(), &keys, 1, &kek, Some("hardlink-v3"), 64 * 1024, || Ok(()))
                .await
                .expect("hardlink backup");
        let backup_target = BackupTarget::new(target.to_str().unwrap()).unwrap();
        let manifest = read_manifest(&backup_target, &id, &keys).await.unwrap();
        let files = manifest["files"].as_array().unwrap();
        let first = files.iter().find(|entry| entry["path"] == "a.txt").unwrap();
        let second = files.iter().find(|entry| entry["path"] == "b.txt").unwrap();
        assert!(first.get("hardlink_to").is_none_or(Value::is_null));
        assert_eq!(second["hardlink_to"], "a.txt");
        assert_eq!(second["chunks"], first["chunks"]);
        assert_eq!(
            restore_backup(target.to_str().unwrap(), &id, &restored, &keys, &kek, false, || Ok(())).await.unwrap(),
            "committed"
        );
        let a = fs::metadata(restored.join("a.txt")).unwrap();
        let b = fs::metadata(restored.join("b.txt")).unwrap();
        assert_eq!((a.dev(), a.ino()), (b.dev(), b.ino()), "restored hardlink paths must share the same inode");
        assert!(a.nlink() >= 2);
        assert_eq!(fs::read(restored.join("b.txt")).unwrap(), b"hardlink-payload");
        assert_eq!(
            source_xattrs(&restored.join("b.txt"), &b, false).unwrap(),
            vec![(b"user.shnas.hardlink".to_vec(), b"shared-inode".to_vec())]
        );
        assert_eq!((b.mtime(), b.mtime_nsec()), (1_700_100_001, 444_000_000));
        assert_eq!(finalize_restore(&restored, || Ok(())).unwrap(), "finalized");
    }

    #[test]
    fn restore_topology_rejects_duplicate_and_file_ancestor_paths() {
        let duplicate =
            json!({"files":[{"path":"a","size":0,"chunks":[]},{"path":"a","size":0,"chunks":[]}],"directories":[]});
        assert_eq!(
            validate_restore_topology(&duplicate, 3)
                .expect_err("duplicate files must fail before candidate creation")
                .to_string(),
            "invalid-backup-path-topology"
        );
        let conflict = json!({"files":[{"path":"a","size":0,"chunks":[]}],"directories":[{"path":"a"}]});
        assert_eq!(
            validate_restore_topology(&conflict, 3)
                .expect_err("file/directory same-path conflict must fail")
                .to_string(),
            "invalid-backup-path-topology"
        );
        let ancestor = json!({"files":[{"path":"parent","size":0,"chunks":[]},{"path":"parent/child","size":0,"chunks":[]}],"directories":[]});
        assert_eq!(
            validate_restore_topology(&ancestor, 3)
                .expect_err("a file cannot be an ancestor of another restored path")
                .to_string(),
            "invalid-backup-path-topology"
        );
        let valid = json!({"files":[{"path":"dir/file","size":0,"chunks":[]},{"path":"other","size":0,"chunks":[]}],"directories":[{"path":"dir"}]});
        validate_restore_topology(&valid, 3).expect("normal restore topology");
    }

    #[test]
    fn manifest_budget_fails_closed_before_inventory_can_grow_unbounded() {
        let mut budget = MAX_MANIFEST_PLAINTEXT_BYTES - 1;
        assert_eq!(
            consume_manifest_budget(&mut budget, &json!({"path":"x"}))
                .expect_err("manifest budget must be enforced while source inventory is still being accumulated")
                .to_string(),
            "backup-manifest-too-large"
        );
    }

    #[test]
    fn sparse_extent_discovery_has_explicit_fragmentation_bound() {
        let mut extents = Vec::new();
        for index in 0..MAX_SPARSE_EXTENTS {
            push_sparse_extent(&mut extents, index as u64 * 2, index as u64 * 2 + 1).unwrap();
        }
        assert_eq!(extents.len(), MAX_SPARSE_EXTENTS);
        assert_eq!(
            push_sparse_extent(&mut extents, 1_000_000, 1_000_001)
                .expect_err("one extent past the explicit bound must fail closed")
                .to_string(),
            "backup-sparse-too-fragmented"
        );
    }

    #[test]
    fn v3_sparse_layout_rejects_invalid_extents_before_restore() {
        let digest = "0".repeat(64);
        let zero = json!({"size":1,"chunks":[{"offset":0,"size":0,"hash":digest}]});
        assert_eq!(
            validate_v3_file_layout(&zero).expect_err("zero-length data chunk is invalid").to_string(),
            "invalid-backup-file-layout"
        );
        let digest = "1".repeat(64);
        let overlap =
            json!({"size":32,"chunks":[{"offset":0,"size":16,"hash":digest},{"offset":8,"size":8,"hash":digest}]});
        assert_eq!(
            validate_v3_file_layout(&overlap).expect_err("overlapping sparse chunks are invalid").to_string(),
            "invalid-backup-file-layout"
        );
        let digest = "2".repeat(64);
        let outside = json!({"size":10,"chunks":[{"offset":8,"size":4,"hash":digest}]});
        assert_eq!(
            validate_v3_file_layout(&outside).expect_err("chunk past logical eof is invalid").to_string(),
            "invalid-backup-file-layout"
        );
        let huge = json!({"size":u64::MAX,"chunks":[]});
        assert_eq!(
            validate_v3_file_layout(&huge).expect_err("logical size must fit Linux off_t").to_string(),
            "invalid-backup-file-layout"
        );
        let all_hole = json!({"size":4096,"chunks":[]});
        validate_v3_file_layout(&all_hole).expect("nonzero all-hole file is a valid sparse layout");
    }

    #[test]
    fn v3_xattr_allowlist_rejects_security_capability() {
        let payload = json!([{"name":B64.encode(b"security.capability"),"value":B64.encode(b"privileged") }]);
        let error = decode_xattrs(&payload, false)
            .expect_err("security capability xattr must never be accepted from a backup manifest");
        assert_eq!(error.to_string(), "invalid-backup-manifest");
        assert!(!managed_xattr_name(b"security.capability", false));
        assert!(managed_xattr_name(b"user.shnas.test", false));
        assert!(managed_xattr_name(b"system.posix_acl_access", false));
        assert!(managed_xattr_name(b"system.posix_acl_default", true));
        assert!(!managed_xattr_name(b"system.posix_acl_default", false));
    }

    #[tokio::test]
    async fn format_v3_restores_empty_directories_and_authenticated_metadata() {
        let owner0 = if unsafe { libc::geteuid() } == 0 {
            (2101u32, 3101u32)
        } else {
            (unsafe { libc::geteuid() }, unsafe { libc::getegid() })
        };
        let owner1 = if unsafe { libc::geteuid() } == 0 {
            (2102u32, 3102u32)
        } else {
            (unsafe { libc::geteuid() }, unsafe { libc::getegid() })
        };
        let owner2 = if unsafe { libc::geteuid() } == 0 {
            (2103u32, 3103u32)
        } else {
            (unsafe { libc::geteuid() }, unsafe { libc::getegid() })
        };
        use std::os::unix::fs::PermissionsExt;
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let target = temporary.path().join("target");
        let destination = temporary.path().join("destination");
        fs::create_dir(&source).expect("source");
        set_owner(&source, owner0.0, owner0.1).expect("root owner");
        fs::set_permissions(&source, fs::Permissions::from_mode(0o750)).expect("root mode");
        fs::create_dir(source.join("empty")).expect("empty directory");
        set_owner(&source.join("empty"), owner1.0, owner1.1).expect("empty owner");
        fs::set_permissions(source.join("empty"), fs::Permissions::from_mode(0o710)).expect("empty mode");
        fs::write(source.join("mode.txt"), b"mode").expect("mode file");
        set_owner(&source.join("mode.txt"), owner2.0, owner2.1).expect("file owner");
        fs::set_permissions(source.join("mode.txt"), fs::Permissions::from_mode(0o640)).expect("source mode");
        let root_xattrs = json!([{"name":B64.encode(b"user.shnas.root"),"value":B64.encode(b"root-meta")}]);
        let dir_xattrs = json!([{"name":B64.encode(b"user.shnas.dir"),"value":B64.encode(b"dir-meta")}]);
        let file_xattrs = json!([{"name":B64.encode(b"user.shnas.file"),"value":B64.encode(b"file-meta")}]);
        apply_managed_xattrs(&source, true, &root_xattrs).expect("root xattr");
        apply_managed_xattrs(&source.join("empty"), true, &dir_xattrs).expect("dir xattr");
        apply_managed_xattrs(&source.join("mode.txt"), false, &file_xattrs).expect("file xattr");
        set_mtime(&source.join("empty"), 1_700_000_002, 222_000_000).expect("empty mtime");
        set_mtime(&source.join("mode.txt"), 1_700_000_003, 333_000_000).expect("file mtime");
        set_mtime(&source, 1_700_000_001, 111_000_000).expect("root mtime");
        fs::create_dir(&destination).expect("destination");
        let (keys, kek) = test_keys();
        let id = create_backup(
            &source,
            target.to_str().unwrap(),
            &keys,
            1,
            &kek,
            Some("phase3-metadata-v3"),
            64 * 1024,
            || Ok(()),
        )
        .await
        .expect("backup");
        let backup_target = BackupTarget::new(target.to_str().unwrap()).expect("target");
        let manifest = read_manifest(&backup_target, &id, &keys).await.expect("manifest");
        let directory = manifest["directories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["path"] == "empty")
            .expect("empty manifest entry");
        assert_eq!(manifest["version"], 3);
        assert_eq!(manifest["root_mode"], 0o750);
        assert_eq!(manifest["root_uid"], owner0.0);
        assert_eq!(manifest["root_gid"], owner0.1);
        assert_eq!(manifest["root_mtime_sec"], 1_700_000_001);
        assert_eq!(manifest["root_mtime_nsec"], 111_000_000);
        assert_eq!(
            decode_xattrs(&manifest["root_xattrs"], true).unwrap(),
            vec![(b"user.shnas.root".to_vec(), b"root-meta".to_vec())]
        );
        assert_eq!(directory["mode"], 0o710);
        assert_eq!(directory["uid"], owner1.0);
        assert_eq!(directory["gid"], owner1.1);
        assert_eq!(directory["mtime_sec"], 1_700_000_002);
        assert_eq!(directory["mtime_nsec"], 222_000_000);
        assert_eq!(
            decode_xattrs(&directory["xattrs"], true).unwrap(),
            vec![(b"user.shnas.dir".to_vec(), b"dir-meta".to_vec())]
        );
        assert_eq!(manifest["files"][0]["mode"], 0o640);
        assert_eq!(manifest["files"][0]["uid"], owner2.0);
        assert_eq!(manifest["files"][0]["gid"], owner2.1);
        assert_eq!(manifest["files"][0]["mtime_sec"], 1_700_000_003);
        assert_eq!(manifest["files"][0]["mtime_nsec"], 333_000_000);
        assert_eq!(
            decode_xattrs(&manifest["files"][0]["xattrs"], false).unwrap(),
            vec![(b"user.shnas.file".to_vec(), b"file-meta".to_vec())]
        );
        assert_eq!(
            restore_backup(target.to_str().unwrap(), &id, &destination, &keys, &kek, false, || Ok(()))
                .await
                .expect("restore"),
            "committed"
        );
        assert!(destination.join("empty").is_dir(), "empty directory must be restored");
        let file_meta = fs::metadata(destination.join("mode.txt")).expect("restored file");
        let empty_meta = fs::metadata(destination.join("empty")).expect("restored directory");
        let root_meta = fs::metadata(&destination).expect("restored root");
        let file_mode = file_meta.permissions().mode() & 0o7777;
        let empty_mode = empty_meta.permissions().mode() & 0o7777;
        let root_mode = root_meta.permissions().mode() & 0o7777;
        assert_eq!(file_mode, 0o640);
        assert_eq!(empty_mode, 0o710);
        assert_eq!(root_mode, 0o750);
        assert_eq!((file_meta.uid(), file_meta.gid()), owner2);
        assert_eq!((empty_meta.uid(), empty_meta.gid()), owner1);
        assert_eq!((root_meta.uid(), root_meta.gid()), owner0);
        assert_eq!((file_meta.mtime(), file_meta.mtime_nsec()), (1_700_000_003, 333_000_000));
        assert_eq!((empty_meta.mtime(), empty_meta.mtime_nsec()), (1_700_000_002, 222_000_000));
        assert_eq!((root_meta.mtime(), root_meta.mtime_nsec()), (1_700_000_001, 111_000_000));
        assert_eq!(
            source_xattrs(&destination.join("mode.txt"), &file_meta, false).unwrap(),
            vec![(b"user.shnas.file".to_vec(), b"file-meta".to_vec())]
        );
        assert_eq!(
            source_xattrs(&destination.join("empty"), &empty_meta, true).unwrap(),
            vec![(b"user.shnas.dir".to_vec(), b"dir-meta".to_vec())]
        );
        assert_eq!(
            source_xattrs(&destination, &root_meta, true).unwrap(),
            vec![(b"user.shnas.root".to_vec(), b"root-meta".to_vec())]
        );
        assert_eq!(finalize_restore(&destination, || Ok(())).expect("finalize"), "finalized");
    }
    // Production spent 96 runs reporting one error for two different faults. These pin that
    // the report now tells the operator which half to fix, because the remedy differs:
    // a missing binary needs a new image, a missing config needs the owner's credentials.
    #[test]
    fn a_missing_rclone_binary_and_a_missing_config_report_differently() {
        let temporary = tempfile::tempdir().unwrap();
        let bin = temporary.path().join("rclone");
        let config = temporary.path().join("rclone.conf");

        // Neither present: the binary is the blocking fault and must be named first,
        // since a config is useless without something to run it.
        let error = rclone_preflight(&bin, &config).expect_err("absent binary must fail");
        assert_eq!(error.to_string(), "backup-rclone-binary-missing");

        // Binary present, config absent: this is the deployment that needs credentials.
        std::fs::write(
            &bin,
            b"#!/bin/sh
exit 0
",
        )
        .unwrap();
        let error = rclone_preflight(&bin, &config).expect_err("absent config must fail");
        assert_eq!(error.to_string(), "backup-rclone-config-missing");

        // Both present: preflight must not be the thing that blocks a working install.
        std::fs::write(
            &config,
            b"[gdrive]
type = drive
",
        )
        .unwrap();
        rclone_preflight(&bin, &config).expect("a complete install must pass preflight");

        // A directory at the binary path is not a runnable binary, and `exists()` would
        // wrongly accept it.
        let dir_bin = temporary.path().join("as-a-directory");
        std::fs::create_dir(&dir_bin).unwrap();
        let error = rclone_preflight(&dir_bin, &config).expect_err("a directory is not a binary");
        assert_eq!(error.to_string(), "backup-rclone-binary-missing");
    }
}
