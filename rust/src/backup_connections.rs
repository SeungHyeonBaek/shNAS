//! Backup locations that an administrator connects from the web UI.
//!
//! Every location owns one rclone configuration file, so a broken sign-in or a token
//! refresh can never damage another location or the operator's own rclone.conf. Secrets
//! are written once and never returned by the API.
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD},
};
use once_cell::sync::Lazy;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    auth::{self, SessionUser},
    backup::BackupTarget,
    config::Config,
    http_clients, mutations, snapshots,
};

const MAX_CONNECTIONS: usize = 32;
const PROBE_TIMEOUT: Duration = Duration::from_secs(75);
const OAUTH_TTL: Duration = Duration::from_secs(900);
const GOOGLE_REDIRECT: &str = "http://127.0.0.1:53682/";
const GOOGLE_SCOPE: &str = "https://www.googleapis.com/auth/drive.file";
static SAVE: Lazy<tokio::sync::Mutex<()>> = Lazy::new(|| tokio::sync::Mutex::new(()));

struct PendingGoogle {
    owner: String,
    session: String,
    verifier: String,
    client_id: String,
    client_secret: String,
    started: Instant,
}
static PENDING: Lazy<Mutex<HashMap<String, PendingGoogle>>> = Lazy::new(|| Mutex::new(HashMap::new()));

fn valid_name(name: &str) -> bool {
    name.strip_prefix("c-")
        .is_some_and(|id| id.len() == 10 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}
/// The name of the web-managed location a backup target is in.
pub fn managed(target: &str) -> Option<&str> {
    target.strip_prefix("rclone://")?.split_once('/').map(|(name, _)| name).filter(|name| valid_name(name))
}
/// What scripts/recovery_kit.py signs for a target. For a web-managed location it changes with
/// the sign-in, and kits from before those were included in it do not count.
pub fn recovery_mark(config: &Config, target: &str) -> Vec<u8> {
    match managed(target) {
        None => [b"shnas/recovery-kit/v1\0", target.as_bytes()].concat(),
        Some(name) => {
            let updated = read_meta(&data_dir(config).join(format!("{name}.json")))
                .and_then(|v| v["updated"].as_i64())
                .unwrap_or(0);
            [b"shnas/recovery-kit/v2\0", target.as_bytes(), format!("\0{updated}").as_bytes()].concat()
        }
    }
}
/// Every file of the web-managed locations, by name, for the recovery kit.
pub fn files(config: &Config) -> Result<BTreeMap<String, String>> {
    let Ok(entries) = fs::read_dir(data_dir(config)) else { return Ok(BTreeMap::new()) };
    entries
        .flatten()
        .filter_map(|entry| Some((entry.path(), entry.file_name().into_string().ok()?)))
        .filter(|(_, file)| {
            let (name, rest) = file.split_at_checked(12).unwrap_or(("", ""));
            let host = rest.strip_prefix('-').and_then(|rest| rest.strip_suffix(".hosts"));
            valid_name(name)
                && (matches!(rest, ".conf" | ".json")
                    || host.is_some_and(|id| id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit())))
        })
        .map(|(path, file)| Ok((file, fs::read_to_string(path)?)))
        .collect()
}
fn runtime_dir() -> PathBuf {
    PathBuf::from(std::env::var("NAS_RCLONE_CONFIG").unwrap_or_else(|_| "/run/shnas-rclone/rclone.conf".into()))
        .parent()
        .unwrap_or(Path::new("/"))
        .join("connections")
}
fn data_dir(config: &Config) -> PathBuf {
    config.root.join(".shnas-rclone/connections")
}
/// The dedicated configuration of a web-managed location, if `remote` names one.
pub fn config_for(remote: &str) -> Option<PathBuf> {
    if !valid_name(remote) {
        return None;
    }
    let path = runtime_dir().join(format!("{remote}.conf"));
    path.is_file().then_some(path)
}

// ── Input rules ─────────────────────────────────────────────────────────────
fn text<'a>(body: &'a Value, field: &str, max: usize) -> Result<&'a str> {
    let value = body.get(field).and_then(Value::as_str).unwrap_or("").trim();
    if value.len() > max || value.chars().any(char::is_control) {
        bail!("backup-connection-field-invalid:{field}")
    }
    Ok(value)
}
fn required<'a>(body: &'a Value, field: &str, max: usize) -> Result<&'a str> {
    let value = text(body, field, max)?;
    if value.is_empty() {
        bail!("backup-connection-field-required:{field}")
    }
    Ok(value)
}
/// Secrets keep surrounding spaces, but never line breaks: those would add configuration keys.
fn secret<'a>(body: &'a Value, field: &str) -> Result<&'a str> {
    let value = body.get(field).and_then(Value::as_str).unwrap_or("");
    if value.is_empty() {
        bail!("backup-connection-field-required:{field}")
    }
    if value.len() > 1024 || value.chars().any(char::is_control) {
        bail!("backup-connection-field-invalid:{field}")
    }
    Ok(value)
}
fn token<'a>(body: &'a Value, field: &str) -> Result<&'a str> {
    let value = required(body, field, 256)?;
    if !value.bytes().all(|b| b.is_ascii_alphanumeric() || b"/+=_.-~".contains(&b)) {
        bail!("backup-connection-field-invalid:{field}")
    }
    Ok(value)
}
fn host<'a>(body: &'a Value) -> Result<&'a str> {
    let value = required(body, "host", 253)?;
    let edge = |b: Option<&u8>| b.is_some_and(u8::is_ascii_alphanumeric);
    if !edge(value.as_bytes().first())
        || !edge(value.as_bytes().last())
        || value.contains("..")
        || !value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        || forbidden_ip(value)
    {
        bail!("backup-connection-field-invalid:host")
    }
    Ok(value)
}
fn forbidden_ip(host: &str) -> bool {
    host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|ip| match ip {
        std::net::IpAddr::V4(v) => v.is_link_local() || v.is_unspecified() || v.is_multicast() || v.is_broadcast(),
        std::net::IpAddr::V6(v) => v.is_unspecified() || v.is_multicast() || (v.segments()[0] & 0xffc0) == 0xfe80,
    })
}
fn port(body: &Value, default: u16) -> Result<u16> {
    match body.get("port") {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .and_then(|v| u16::try_from(v).ok())
            .filter(|v| *v > 0)
            .context("backup-connection-field-invalid:port"),
    }
}
/// Plain HTTP is only acceptable for a device on the same private network.
fn private_host(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v) => v.is_private() || v.is_loopback(),
            std::net::IpAddr::V6(v) => v.is_loopback() || (v.segments()[0] & 0xfe00) == 0xfc00,
        };
    }
    let lower = host.to_ascii_lowercase();
    !lower.contains('.') || [".local", ".lan", ".internal", ".home.arpa"].iter().any(|suffix| lower.ends_with(suffix))
}
fn endpoint(body: &Value, field: &str) -> Result<url::Url> {
    let url = url::Url::parse(required(body, field, 512)?)
        .map_err(|_| anyhow::anyhow!("backup-connection-field-invalid:{field}"))?;
    let name = url.host_str().unwrap_or("").to_owned();
    if name.is_empty()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || forbidden_ip(&name)
        || !matches!(url.scheme(), "https" | "http")
    {
        bail!("backup-connection-field-invalid:{field}")
    }
    if url.scheme() == "http" && !private_host(&name) {
        bail!("backup-connection-https-required")
    }
    Ok(url)
}
fn folder(body: &Value, field: &str) -> Result<String> {
    let value = text(body, field, 240)?.trim_matches('/');
    let value = if value.is_empty() { "shNAS-Backups" } else { value };
    if value.split('/').any(|part| part.is_empty() || matches!(part, "." | "..") || part.trim() != part)
        || value.contains(['\\', ':'])
    {
        bail!("backup-connection-field-invalid:{field}")
    }
    Ok(value.to_owned())
}

#[derive(Default, Debug)]
struct Conf(Vec<(&'static str, String)>);
impl Conf {
    /// The ini reader treats leading quotes and `%(` as syntax, so neither may come from input.
    fn set(&mut self, key: &'static str, value: &str) -> Result<()> {
        if value.is_empty() {
            return Ok(());
        }
        if value.chars().any(char::is_control)
            || value.starts_with(['"', '\'', '`'])
            || value.contains("%(")
            || value.trim() != value
        {
            bail!("backup-connection-field-invalid:{key}")
        }
        self.0.push((key, value.to_owned()));
        Ok(())
    }
    fn render(&self, name: &str) -> String {
        let mut out = format!("[{name}]\n");
        for (key, value) in &self.0 {
            out.push_str(key);
            out.push_str(" = ");
            out.push_str(value);
            out.push('\n')
        }
        out
    }
}
struct Plan {
    kind: &'static str,
    conf: Conf,
    root: String,
    fields: BTreeMap<&'static str, Value>,
    known_host: Option<String>,
}

async fn obscure(value: &str) -> Result<String> {
    use tokio::io::AsyncWriteExt;
    let bin = std::env::var("NAS_RCLONE_BIN").unwrap_or_else(|_| "/usr/bin/rclone".into());
    // Through stdin: command lines are visible to every process on the host.
    let mut child = tokio::process::Command::new(bin)
        .args(["obscure", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| anyhow::anyhow!("backup-rclone-binary-missing"))?;
    let mut input = child.stdin.take().context("backup-connection-failed")?;
    input.write_all(value.as_bytes()).await?;
    drop(input);
    let output = tokio::time::timeout(Duration::from_secs(15), child.wait_with_output())
        .await
        .map_err(|_| anyhow::anyhow!("backup-connection-failed"))??;
    let text = String::from_utf8(output.stdout).unwrap_or_default().trim().to_owned();
    if !output.status.success() || text.is_empty() {
        bail!("backup-connection-failed")
    }
    Ok(text)
}

async fn plan(body: &Value) -> Result<Plan> {
    let mut conf = Conf::default();
    let mut fields = BTreeMap::new();
    let folder = folder(body, "folder")?;
    fields.insert("folder", json!(folder));
    let mut known_host = None;
    let (kind, root) = match body.get("kind").and_then(Value::as_str).unwrap_or("") {
        "s3" => {
            let provider = match text(body, "provider", 32)? {
                "" | "Other" => "Other",
                "AWS" => "AWS",
                "Cloudflare" => "Cloudflare",
                "Wasabi" => "Wasabi",
                "Minio" => "Minio",
                _ => bail!("backup-connection-field-invalid:provider"),
            };
            let bucket = required(body, "bucket", 63)?;
            if bucket.len() < 3
                || !bucket.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
                || bucket.contains("..")
            {
                bail!("backup-connection-field-invalid:bucket")
            }
            let region = text(body, "region", 64)?;
            if !region.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                bail!("backup-connection-field-invalid:region")
            }
            conf.set("type", "s3")?;
            conf.set("provider", provider)?;
            conf.set("env_auth", "false")?;
            conf.set("access_key_id", token(body, "access_key_id")?)?;
            conf.set("secret_access_key", token(body, "secret_access_key")?)?;
            if provider == "AWS" {
                if region.is_empty() {
                    bail!("backup-connection-field-required:region")
                }
            } else {
                let url = endpoint(body, "endpoint")?;
                if url.path() != "/" {
                    bail!("backup-connection-field-invalid:endpoint")
                }
                let url = url.as_str().trim_end_matches('/').to_owned();
                conf.set("endpoint", &url)?;
                fields.insert("endpoint", json!(url));
            }
            conf.set("region", if region.is_empty() && provider == "Cloudflare" { "auto" } else { region })?;
            conf.set("no_check_bucket", "true")?;
            conf.set("acl", if provider == "AWS" { "" } else { "private" })?;
            fields.insert("provider", json!(provider));
            fields.insert("bucket", json!(bucket));
            fields.insert("region", json!(region));
            fields.insert("access_key_id", json!(text(body, "access_key_id", 256)?));
            ("s3", format!("{bucket}/{folder}"))
        }
        "sftp" => {
            let (host, port, user) = (host(body)?, port(body, 22)?, required(body, "user", 128)?);
            conf.set("type", "sftp")?;
            conf.set("host", host)?;
            conf.set("port", &port.to_string())?;
            conf.set("user", user)?;
            let key = body.get("private_key").and_then(Value::as_str).unwrap_or("").trim();
            if key.is_empty() {
                conf.set("pass", &obscure(secret(body, "password")?).await?)?
            } else {
                if key.len() > 16_384
                    || !key.starts_with("-----BEGIN ")
                    || !key.ends_with("PRIVATE KEY-----")
                    || !key.bytes().all(|b| {
                        matches!(b, b'\n' | b'\r')
                            || (0x20..0x7f).contains(&b) && !matches!(b, b'\\' | b'"' | b'`' | b'%')
                    })
                {
                    bail!("backup-connection-field-invalid:private_key")
                }
                conf.set("key_pem", &key.lines().map(str::trim_end).collect::<Vec<_>>().join("\\n"))?;
            }
            // Pin the key the administrator just confirmed; a different server is refused later.
            let accepted = required(body, "fingerprint", 80)?;
            let scanned = scan_host_key(host, port).await?;
            if scanned.fingerprint != accepted {
                bail!("backup-connection-host-key-changed")
            }
            conf.set(
                "host_key_algorithms",
                match scanned.algorithm.as_str() {
                    "ssh-rsa" => "rsa-sha2-512 rsa-sha2-256",
                    other => other,
                },
            )?;
            known_host = Some(scanned.line);
            // Restricted accounts (NAS appliances) allow SFTP but no remote shell commands.
            conf.set("shell_type", "none")?;
            conf.set("disable_hashcheck", "true")?;
            for (key, value) in
                [("host", json!(host)), ("port", json!(port)), ("user", json!(user)), ("fingerprint", json!(accepted))]
            {
                fields.insert(key, value);
            }
            ("sftp", folder)
        }
        "smb" => {
            let (host, port, user) = (host(body)?, port(body, 445)?, required(body, "user", 128)?);
            let share = required(body, "share", 80)?;
            let domain = text(body, "domain", 64)?;
            if share.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) || matches!(share, "." | "..") {
                bail!("backup-connection-field-invalid:share")
            }
            conf.set("type", "smb")?;
            conf.set("host", host)?;
            conf.set("port", &port.to_string())?;
            conf.set("user", user)?;
            conf.set("domain", domain)?;
            conf.set("pass", &obscure(secret(body, "password")?).await?)?;
            for (key, value) in [
                ("host", json!(host)),
                ("port", json!(port)),
                ("user", json!(user)),
                ("domain", json!(domain)),
                ("share", json!(share)),
            ] {
                fields.insert(key, value);
            }
            ("smb", format!("{share}/{folder}"))
        }
        "webdav" => {
            let url = endpoint(body, "url")?;
            let user = required(body, "user", 128)?;
            conf.set("type", "webdav")?;
            conf.set("url", url.as_str())?;
            conf.set("vendor", if url.path().contains("/remote.php/dav/files/") { "nextcloud" } else { "other" })?;
            conf.set("user", user)?;
            conf.set("pass", &obscure(secret(body, "password")?).await?)?;
            fields.insert("url", json!(url.as_str()));
            fields.insert("user", json!(user));
            ("webdav", folder)
        }
        _ => bail!("backup-connection-kind-unsupported"),
    };
    Ok(Plan { kind, conf, root, fields, known_host })
}

// ── SFTP server identity ────────────────────────────────────────────────────
struct HostKey {
    algorithm: String,
    fingerprint: String,
    line: String,
}
fn parse_host_keys(output: &str) -> Option<HostKey> {
    let rank = |algorithm: &str| match algorithm {
        "ssh-ed25519" => Some(0),
        "ecdsa-sha2-nistp256" => Some(1),
        "ecdsa-sha2-nistp384" => Some(2),
        "ecdsa-sha2-nistp521" => Some(3),
        "ssh-rsa" => Some(4),
        _ => None,
    };
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let (_, algorithm, key) = (parts.next()?, parts.next()?, parts.next()?);
            if line.starts_with('#') || parts.next().is_some() {
                return None;
            }
            let blob = STANDARD.decode(key).ok()?;
            Some((
                rank(algorithm)?,
                HostKey {
                    algorithm: algorithm.into(),
                    fingerprint: format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(&blob))),
                    line: line.into(),
                },
            ))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, key)| key)
}
async fn scan_host_key(host: &str, port: u16) -> Result<HostKey> {
    let output = tokio::time::timeout(
        Duration::from_secs(20),
        tokio::process::Command::new("ssh-keyscan")
            .args(["-T", "8", "-t", "ed25519,ecdsa,rsa", "-p", &port.to_string(), host])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| anyhow::anyhow!("backup-connection-host-unreachable"))?
    .map_err(|_| anyhow::anyhow!("backup-connection-host-key-tool-missing"))?;
    parse_host_keys(&String::from_utf8_lossy(&output.stdout)).context("backup-connection-host-unreachable")
}
pub async fn scan(body: &Value) -> Result<Value> {
    let key = scan_host_key(host(body)?, port(body, 22)?).await?;
    Ok(json!({"v":1,"algorithm":key.algorithm,"fingerprint":key.fingerprint}))
}

// ── Saving ──────────────────────────────────────────────────────────────────
fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().context("backup-connection-storage-unavailable")?;
    let mut file = tempfile::Builder::new().permissions(fs::Permissions::from_mode(0o600)).tempfile_in(dir)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}
fn ensure_dir(config: &Config) -> Result<PathBuf> {
    let dir = data_dir(config);
    let unavailable = |_| anyhow::anyhow!("backup-connection-storage-unavailable");
    if !dir.is_dir() {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(unavailable)?
    }
    // The backup worker reads the same directory through its own mount.
    let same = |a: &Path, b: &Path| match (fs::metadata(a), fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    };
    if !same(&dir, &runtime_dir()) {
        bail!("backup-connection-storage-unavailable")
    }
    Ok(dir)
}
fn failure(stderr: &[u8]) -> &'static str {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
    if has(&["key mismatch", "knownhosts:", "host key"]) {
        "backup-connection-host-key-changed"
    } else if has(&[
        "unable to authenticate",
        "invalidaccesskeyid",
        "signaturedoesnotmatch",
        "401 unauthorized",
        "unauthorized",
        "logon failure",
        "bad username",
        "password is not correct",
        "authentication failed",
        "invalid_client",
        "invalid_grant",
    ]) {
        "backup-connection-credentials-rejected"
    } else if has(&["accessdenied", "access denied", "permission denied", "forbidden", "insufficient"]) {
        "backup-connection-write-denied"
    } else if has(&["nosuchbucket", "bad network name", "share name", "directory not found", "404 not found"]) {
        "backup-connection-folder-missing"
    } else if has(&[
        "no such host",
        "connection refused",
        "no route to host",
        "i/o timeout",
        "connection timed out",
        "network is unreachable",
        "deadline exceeded",
    ]) {
        "backup-connection-host-unreachable"
    } else if has(&["certificate", "x509", "tls:"]) {
        "backup-connection-certificate-invalid"
    } else if has(&["quota", "no space left"]) {
        "backup-target-quota-exceeded"
    } else {
        "backup-connection-failed"
    }
}
/// Prove the location works the way a backup uses it: write, read back, delete.
async fn prove(conf: &Path, name: &str, root: &str) -> Result<()> {
    let bin = PathBuf::from(std::env::var("NAS_RCLONE_BIN").unwrap_or_else(|_| "/usr/bin/rclone".into()));
    let body = crate::security::random_token(32);
    let mut local = tempfile::NamedTempFile::new()?;
    local.write_all(body.as_bytes())?;
    local.as_file().sync_all()?;
    let object = format!("{name}:{root}/.shnas-probe-{}", uuid::Uuid::new_v4().simple());
    let run = async {
        for args in [
            vec!["copyto".into(), local.path().to_string_lossy().into_owned(), object.clone(), "--no-traverse".into()],
            vec!["cat".into(), object.clone()],
            vec!["deletefile".into(), object.clone()],
        ] {
            let read = args[0] == "cat";
            let output = BackupTarget::rclone_run_once(&bin, conf, &args).await?;
            if !output.status.success() {
                bail!("{}", failure(&output.stderr))
            }
            if read && output.stdout != body.as_bytes() {
                bail!("backup-connection-readback-mismatch")
            }
        }
        Ok(())
    };
    tokio::time::timeout(PROBE_TIMEOUT, run).await.map_err(|_| anyhow::anyhow!("backup-connection-host-unreachable"))?
}
fn read_meta(path: &Path) -> Option<Value> {
    let raw = fs::read(path).ok()?;
    if raw.len() > 16_384 {
        return None;
    }
    serde_json::from_slice(&raw).ok()
}
fn target(name: &str, root: &str) -> String {
    let path = root
        .split('/')
        .map(|part| percent_encoding::utf8_percent_encode(part, percent_encoding::NON_ALPHANUMERIC).to_string())
        .collect::<Vec<_>>()
        .join("/");
    format!("rclone://{name}/{path}")
}

async fn store(config: &Config, admin: &SessionUser, body: &Value, mut plan: Plan) -> Result<Value> {
    let _guard = SAVE.lock().await;
    let dir = ensure_dir(config)?;
    let label = {
        let value = text(body, "label", 80)?;
        if value.is_empty() { plan.kind.to_owned() } else { value.to_owned() }
    };
    let replacing = text(body, "name", 16)?;
    let mut previous = None;
    let name = if replacing.is_empty() {
        if fs::read_dir(&dir)?.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "conf")).count()
            >= MAX_CONNECTIONS
        {
            bail!("backup-connection-limit")
        }
        format!("c-{}", &uuid::Uuid::new_v4().simple().to_string()[..10])
    } else {
        if !valid_name(replacing) {
            bail!("backup-connection-not-found")
        }
        let meta = read_meta(&dir.join(format!("{replacing}.json"))).context("backup-connection-not-found")?;
        // Existing schedules point at this exact folder, so only the sign-in may change.
        if meta["kind"] != plan.kind || meta["root"] != plan.root {
            bail!("backup-connection-location-changed")
        }
        previous = meta["known_hosts"].as_str().map(str::to_owned);
        replacing.to_owned()
    };
    let serial = uuid::Uuid::new_v4().simple().to_string();
    let hosts = plan.known_host.take().map(|line| (format!("{name}-{}.hosts", &serial[..8]), line));
    if let Some((file, line)) = &hosts {
        write_private(&dir.join(file), format!("{line}\n").as_bytes())?;
        plan.conf.set("known_hosts_file", &runtime_dir().join(file).to_string_lossy())?;
    }
    let staged = dir.join(format!(".{name}.{serial}.staged"));
    let cleanup = || {
        let _ = fs::remove_file(&staged);
        if let Some((file, _)) = &hosts {
            let _ = fs::remove_file(dir.join(file));
        }
    };
    let result = async {
        write_private(&staged, plan.conf.render(&name).as_bytes())?;
        prove(&staged, &name, &plan.root).await
    }
    .await;
    if let Err(error) = result {
        cleanup();
        return Err(error);
    }
    let meta = json!({"v":1,"name":name,"label":label,"kind":plan.kind,"root":plan.root,"fields":plan.fields,"known_hosts":hosts.as_ref().map(|(file,_)|file),"updated":auth::now()});
    // The proof may have refreshed an OAuth token, so publish the staged file itself.
    if let Err(error) = (|| -> Result<()> {
        write_private(&dir.join(format!("{name}.json")), &serde_json::to_vec(&meta)?)?;
        fs::rename(&staged, dir.join(format!("{name}.conf")))?;
        fs::File::open(&dir)?.sync_all()?;
        Ok(())
    })() {
        cleanup();
        return Err(error);
    }
    if let Some(file) = previous.filter(|file| file.starts_with(&format!("{name}-")) && !file.contains('/')) {
        let _ = fs::remove_file(dir.join(file));
    }
    mutations::audit_event(
        config,
        &admin.id,
        if replacing.is_empty() { "backup.connection.created" } else { "backup.connection.updated" },
        &name,
        json!({"kind":plan.kind,"label":label}),
    )?;
    Ok(row(&meta))
}
fn row(meta: &Value) -> Value {
    let (name, root) = (meta["name"].as_str().unwrap_or(""), meta["root"].as_str().unwrap_or(""));
    json!({"name":name,"label":meta["label"],"backend":meta["kind"],"category":match meta["kind"].as_str().unwrap_or(""){"drive"=>"google_drive","s3"=>"object",_=>"nas"},"target":target(name,root),"fields":meta["fields"],"managed":true,"ready":true})
}
pub async fn save(config: &Config, admin: &SessionUser, body: &Value) -> Result<Value> {
    let plan = plan(body).await?;
    store(config, admin, body, plan).await
}
pub fn list(config: &Config) -> Vec<Value> {
    let Ok(entries) = fs::read_dir(data_dir(config)) else { return Vec::new() };
    let mut rows = entries
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name().into_string().ok()?;
            let name = file.strip_suffix(".json")?;
            if !valid_name(name) || config_for(name).is_none() {
                return None;
            }
            read_meta(&entry.path()).filter(|meta| meta["name"] == name).map(|meta| row(&meta))
        })
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| a["label"].as_str().cmp(&b["label"].as_str()));
    rows
}
pub fn delete(config: &Config, admin: &SessionUser, name: &str) -> Result<Value> {
    if !valid_name(name) {
        bail!("backup-connection-not-found")
    }
    let dir = data_dir(config);
    let meta = read_meta(&dir.join(format!("{name}.json"))).context("backup-connection-not-found")?;
    let prefix = format!("rclone://{name}/");
    if snapshots::backup_list(config)?
        .iter()
        .any(|schedule| schedule["target"].as_str().is_some_and(|target| target.starts_with(&prefix)))
    {
        bail!("backup-connection-in-use")
    }
    mutations::audit_event(
        config,
        &admin.id,
        "backup.connection.deleted",
        name,
        json!({"kind":meta["kind"],"label":meta["label"]}),
    )?;
    fs::remove_file(dir.join(format!("{name}.conf")))?;
    let _ = fs::remove_file(dir.join(format!("{name}.json")));
    if let Some(file) =
        meta["known_hosts"].as_str().filter(|file| file.starts_with(&format!("{name}-")) && !file.contains('/'))
    {
        let _ = fs::remove_file(dir.join(file));
    }
    Ok(json!({"v":1,"deleted":true}))
}
/// rclone rewrites a file after refreshing a token. When the root worker does that, hand it
/// back to the directory owner so the web process can still read it.
pub fn keep_owner(path: &Path) {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let Some(dir) = path.parent() else { return };
    if let (Ok(file), Ok(parent)) = (fs::symlink_metadata(path), fs::metadata(dir)) {
        if file.is_file() && (file.uid() != parent.uid() || file.gid() != parent.gid()) {
            let _ = std::os::unix::fs::lchown(path, Some(parent.uid()), Some(parent.gid()));
        }
    }
}

// ── Google Drive ────────────────────────────────────────────────────────────
// The operator signs in on any device; the browser ends on a loopback address that does not
// load, and pastes that address here. No terminal, tunnel or public callback is needed.
pub fn google_start(admin: &SessionUser, body: &Value) -> Result<Value> {
    let client_id = token(body, "client_id")?;
    if !client_id.ends_with(".apps.googleusercontent.com") {
        bail!("backup-connection-field-invalid:client_id")
    }
    let client_secret = token(body, "client_secret")?;
    let (state, verifier) = (crate::security::random_token(32), crate::security::random_token(48));
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let url = url::Url::parse_with_params(
        "https://accounts.google.com/o/oauth2/v2/auth",
        &[
            ("client_id", client_id),
            ("redirect_uri", GOOGLE_REDIRECT),
            ("response_type", "code"),
            ("scope", GOOGLE_SCOPE),
            ("access_type", "offline"),
            ("prompt", "consent"),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ],
    )?;
    let mut pending = PENDING.lock().map_err(|_| anyhow::anyhow!("backup-connection-failed"))?;
    pending.retain(|_, flow| flow.started.elapsed() < OAUTH_TTL && flow.session != admin.sid);
    if pending.len() >= 16 {
        bail!("backup-connection-busy")
    }
    pending.insert(
        state,
        PendingGoogle {
            owner: admin.id.clone(),
            session: admin.sid.clone(),
            verifier,
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            started: Instant::now(),
        },
    );
    Ok(json!({"v":1,"url":url.as_str()}))
}
fn pasted_code(value: &str) -> Result<(String, String)> {
    let url = url::Url::parse(value.trim()).map_err(|_| anyhow::anyhow!("backup-connection-address-invalid"))?;
    if url.host_str() != Some("127.0.0.1") || url.port() != Some(53682) {
        bail!("backup-connection-address-invalid")
    }
    let query = url.query_pairs().into_owned().collect::<HashMap<_, _>>();
    if query.contains_key("error") {
        bail!("backup-connection-sign-in-cancelled")
    }
    match (query.get("state"), query.get("code")) {
        (Some(state), Some(code)) if !state.is_empty() && !code.is_empty() && code.len() <= 2048 => {
            Ok((state.clone(), code.clone()))
        }
        _ => bail!("backup-connection-address-invalid"),
    }
}
pub async fn google_finish(config: &Config, admin: &SessionUser, body: &Value) -> Result<Value> {
    let folder = folder(body, "folder")?;
    let (state, code) = pasted_code(body.get("address").and_then(Value::as_str).unwrap_or(""))?;
    let flow = {
        let mut pending = PENDING.lock().map_err(|_| anyhow::anyhow!("backup-connection-failed"))?;
        pending.remove(&state)
    }
    .filter(|flow| flow.started.elapsed() < OAUTH_TTL && flow.owner == admin.id && flow.session == admin.sid)
    .context("backup-connection-sign-in-expired")?;
    let response = http_clients::google()
        .post("https://oauth2.googleapis.com/token")
        .timeout(Duration::from_secs(20))
        .form(&[
            ("code", code.as_str()),
            ("client_id", &flow.client_id),
            ("client_secret", &flow.client_secret),
            ("redirect_uri", GOOGLE_REDIRECT),
            ("grant_type", "authorization_code"),
            ("code_verifier", &flow.verifier),
        ])
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("backup-connection-host-unreachable"))?;
    if !response.status().is_success() {
        bail!("backup-connection-credentials-rejected")
    }
    let value: Value = response.json().await.map_err(|_| anyhow::anyhow!("backup-connection-failed"))?;
    let field = |key: &str| value[key].as_str().filter(|v| !v.is_empty());
    let access = field("access_token").context("backup-connection-failed")?;
    let refresh = field("refresh_token").context("backup-connection-credentials-rejected")?;
    if !field("scope").unwrap_or("").split_whitespace().any(|scope| scope == GOOGLE_SCOPE) {
        bail!("backup-connection-write-denied")
    }
    let expiry = chrono::DateTime::from_timestamp(
        auth::now() + value["expires_in"].as_i64().unwrap_or(3600).clamp(60, 86_400) - 30,
        0,
    )
    .context("backup-connection-failed")?
    .to_rfc3339();
    let mut conf = Conf::default();
    conf.set("type", "drive")?;
    conf.set("client_id", &flow.client_id)?;
    conf.set("client_secret", &flow.client_secret)?;
    conf.set("scope", "drive.file")?;
    conf.set(
        "token",
        &json!({"access_token":access,"token_type":"Bearer","refresh_token":refresh,"expiry":expiry}).to_string(),
    )?;
    let plan = Plan {
        kind: "drive",
        conf,
        root: folder.clone(),
        fields: BTreeMap::from([("folder", json!(folder)), ("client_id", json!(flow.client_id))]),
        known_host: None,
    };
    let mut row = store(config, admin, body, plan).await?;
    // Google only sends this for apps still in "Testing": the sign-in will stop working.
    if let Some(seconds) = value["refresh_token_expires_in"].as_i64().filter(|v| *v > 0) {
        row["sign_in_expires_days"] = json!((seconds + 43_200) / 86_400)
    }
    Ok(row)
}

// ── Attached disks ──────────────────────────────────────────────────────────
pub fn disks_root() -> PathBuf {
    PathBuf::from(std::env::var("NAS_BACKUP_DISKS_ROOT").unwrap_or_else(|_| "/backup-disks".into()))
}
#[derive(Debug, Clone, PartialEq)]
struct Mount {
    path: PathBuf,
    filesystem: String,
    device: String,
    read_only: bool,
}
fn unescape(value: &str) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let raw = value.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'\\' && i + 3 < raw.len() {
            if let Some(byte) = std::str::from_utf8(&raw[i + 1..i + 4]).ok().and_then(|v| u8::from_str_radix(v, 8).ok())
            {
                out.push(byte);
                i += 4;
                continue;
            }
        }
        out.push(raw[i]);
        i += 1
    }
    std::ffi::OsString::from_vec(out).into()
}
fn parse_mounts(text: &str, base: &Path) -> Vec<Mount> {
    let mut found = BTreeMap::new();
    for line in text.lines() {
        let Some((left, right)) = line.split_once(" - ") else { continue };
        let left = left.split(' ').collect::<Vec<_>>();
        let right = right.split(' ').collect::<Vec<_>>();
        if left.len() < 6 || right.len() < 3 {
            continue;
        }
        let path = unescape(left[4]);
        if path == base || !path.starts_with(base) {
            continue;
        }
        // Later entries are mounted on top of earlier ones.
        found.insert(
            path.clone(),
            Mount {
                path,
                filesystem: right[0].into(),
                device: left[2].into(),
                read_only: right[2].split(',').any(|v| v == "ro"),
            },
        );
    }
    found
        .into_values()
        .filter(|m| {
            !matches!(
                m.filesystem.as_str(),
                "tmpfs" | "ramfs" | "overlay" | "autofs" | "proc" | "sysfs" | "devtmpfs" | "squashfs"
            )
        })
        .collect()
}
fn device_of(path: &Path) -> Option<String> {
    let dev = fs::metadata(path).ok()?.dev();
    Some(format!("{}:{}", libc::major(dev), libc::minor(dev)))
}
fn mounts() -> Vec<Mount> {
    fs::read_to_string("/proc/self/mountinfo").map(|text| parse_mounts(&text, &disks_root())).unwrap_or_default()
}
fn check_disk(path: &Path, mounts: &[Mount], data: Option<&str>) -> Result<()> {
    // An unplugged disk leaves an empty folder on the system disk. Never fill that instead.
    let mount = mounts
        .iter()
        .filter(|m| path.starts_with(&m.path))
        .max_by_key(|m| m.path.as_os_str().len())
        .context("backup-disk-not-connected")?;
    if data == Some(mount.device.as_str()) {
        bail!("backup-disk-same-as-data")
    }
    if mount.read_only {
        bail!("backup-disk-read-only")
    }
    Ok(())
}
/// Applies only to targets below the attached-disk mount; other local paths are unchanged.
pub fn require_disk(path: &Path) -> Result<()> {
    if !path.starts_with(disks_root()) {
        return Ok(());
    }
    let data = std::env::var("NAS_ROOT").unwrap_or_else(|_| "/data".into());
    check_disk(path, &mounts(), device_of(Path::new(&data)).as_deref())
}
pub fn is_disk_target(location: &str) -> Option<PathBuf> {
    let path = url::Url::parse(location).ok().filter(|u| u.scheme() == "file")?.path().to_owned();
    let path = PathBuf::from(path);
    path.starts_with(disks_root()).then_some(path)
}
pub fn disks(config: &Config) -> Vec<Value> {
    let base = disks_root();
    let data = device_of(&config.root);
    mounts().into_iter().map(|mount|{
        let name=mount.path.strip_prefix(&base).unwrap_or(&mount.path).to_string_lossy().into_owned();
        let reason=if !name.bytes().all(|b|b.is_ascii_alphanumeric()||b" _./-".contains(&b)){Some("backup-disk-name-unsupported")}else{check_disk(&mount.path,std::slice::from_ref(&mount),data.as_deref()).err().map(|error|if error.to_string()=="backup-disk-read-only"{"backup-disk-read-only"}else{"backup-disk-same-as-data"})};
        let space=std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(mount.path.as_os_str())).ok().and_then(|path|{let mut stat=std::mem::MaybeUninit::<libc::statvfs>::uninit();if unsafe{libc::statvfs(path.as_ptr(),stat.as_mut_ptr())}!=0{return None}let s=unsafe{stat.assume_init()};Some((s.f_blocks as u64*s.f_frsize as u64,s.f_bavail as u64*s.f_frsize as u64))});
        json!({"name":format!("disk:{name}"),"label":name,"backend":mount.filesystem,"category":"local","target":format!("file://{}/shNAS-Backups",mount.path.display()),"ready":reason.is_none(),"reason":reason,"total_bytes":space.map(|v|v.0),"available_bytes":space.map(|v|v.1)})
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secrets_cannot_add_configuration_keys() {
        let mut conf = Conf::default();
        for bad in ["a\nendpoint = https://evil.example", "\"\"\"x", "`x", "a%(b)s", " a"] {
            assert!(conf.set("user", bad).is_err(), "{bad:?}");
        }
        conf.set("user", "me@example.com").unwrap();
        assert_eq!(conf.render("c-0123456789"), "[c-0123456789]\nuser = me@example.com\n");
        assert!(secret(&json!({"password":"a\rb"}), "password").is_err());
        assert!(token(&json!({"k":"abc def"}), "k").is_err());
    }
    #[test]
    fn plain_http_is_limited_to_the_private_network() {
        for ok in
            ["https://dav.example.com/x", "http://192.168.0.9:8080/dav/", "http://nas.local/dav", "http://nas/dav"]
        {
            assert!(endpoint(&json!({"url":ok}), "url").is_ok(), "{ok}");
        }
        assert_eq!(
            endpoint(&json!({"url":"http://dav.example.com/"}), "url").unwrap_err().to_string(),
            "backup-connection-https-required"
        );
        for bad in [
            "https://user:pw@dav.example.com/",
            "http://169.254.169.254/latest",
            "ftp://nas/",
            "https://dav.example.com/?a=1",
            "file:///etc/passwd",
        ] {
            assert!(endpoint(&json!({"url":bad}), "url").is_err(), "{bad}");
        }
    }
    #[test]
    fn hosts_and_folders_are_strict() {
        for bad in ["-oProxyCommand=x", "a b", "169.254.1.1", "0.0.0.0", "a..b", "host/", "::1"] {
            assert!(host(&json!({"host":bad})).is_err(), "{bad}");
        }
        assert_eq!(host(&json!({"host":"nas-2.lan"})).unwrap(), "nas-2.lan");
        for bad in ["../x", "a/../b", "a//b", "c:x", "a/ b"] {
            assert!(folder(&json!({"folder":bad}), "folder").is_err(), "{bad}");
        }
        assert_eq!(folder(&json!({}), "folder").unwrap(), "shNAS-Backups");
        assert!(valid_name("c-0123456789"));
        for bad in ["gdrive", "c-012345678", "c-012345678G", "c-../../../.."] {
            assert!(!valid_name(bad), "{bad}");
        }
    }
    #[test]
    fn unplugged_disk_never_falls_back_to_the_system_disk() {
        let base = Path::new("/backup-disks");
        let text = "1 0 8:1 / / rw - ext4 /dev/sda1 rw\n2 1 8:1 /mnt /backup-disks rw - ext4 /dev/sda1 rw\n3 2 8:17 / /backup-disks/usb\\040one rw - ext4 /dev/sdb1 rw\n4 2 8:33 / /backup-disks/ro rw - ext4 /dev/sdc1 ro\n5 2 0:9 / /backup-disks/ram rw - tmpfs tmpfs rw\n6 2 8:1 /x /backup-disks/same rw - ext4 /dev/sda1 rw\n";
        let mounts = parse_mounts(text, base);
        assert_eq!(mounts.len(), 3);
        let check = |p: &str| check_disk(Path::new(p), &mounts, Some("8:1")).map_err(|e| e.to_string());
        assert!(check("/backup-disks/usb one/shNAS-Backups").is_ok());
        assert_eq!(check("/backup-disks/usb/shNAS-Backups").unwrap_err(), "backup-disk-not-connected");
        assert_eq!(check("/backup-disks/ram/x").unwrap_err(), "backup-disk-not-connected");
        assert_eq!(check("/backup-disks/ro/x").unwrap_err(), "backup-disk-read-only");
        assert_eq!(check("/backup-disks/same/x").unwrap_err(), "backup-disk-same-as-data");
        assert!(require_disk(Path::new("/mnt/existing-local-target")).is_ok());
        assert_eq!(
            BackupTarget::new("file:///backup-disks/not-there/shNAS-Backups").err().unwrap().to_string(),
            "backup-disk-not-connected"
        );
    }
    #[test]
    fn host_key_prefers_modern_algorithms_and_matches_openssh_fingerprints() {
        let blob = STANDARD.encode(b"example-key");
        let key = parse_host_keys(&format!(
            "# nas:22 SSH-2.0\nnas ssh-rsa {}\nnas ssh-ed25519 {blob}\n",
            STANDARD.encode(b"rsa")
        ))
        .unwrap();
        assert_eq!(key.algorithm, "ssh-ed25519");
        assert_eq!(key.fingerprint, format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(b"example-key"))));
        assert!(parse_host_keys("").is_none());
    }
    #[test]
    fn pasted_google_address_must_be_the_loopback_redirect() {
        assert_eq!(
            pasted_code("http://127.0.0.1:53682/?state=s&code=4%2Fabc&scope=x").unwrap(),
            ("s".into(), "4/abc".into())
        );
        assert_eq!(
            pasted_code("http://127.0.0.1:53682/?error=access_denied&state=s").unwrap_err().to_string(),
            "backup-connection-sign-in-cancelled"
        );
        for bad in [
            "https://evil.example/?state=s&code=c",
            "http://127.0.0.1:53682/?code=c",
            "code",
            "http://127.0.0.1/?state=s&code=c",
        ] {
            assert!(pasted_code(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn provider_errors_become_stable_codes() {
        for (text, code) in [
            (
                "ssh: unable to authenticate, attempted methods [none password]",
                "backup-connection-credentials-rejected",
            ),
            ("api error InvalidAccessKeyId", "backup-connection-credentials-rejected"),
            ("NoSuchBucket: gone", "backup-connection-folder-missing"),
            ("dial tcp: lookup nas: no such host", "backup-connection-host-unreachable"),
            ("ssh: handshake failed: knownhosts: key mismatch", "backup-connection-host-key-changed"),
            ("secret=TOP unexpected", "backup-connection-failed"),
        ] {
            assert_eq!(failure(text.as_bytes()), code, "{text}");
        }
    }
}
