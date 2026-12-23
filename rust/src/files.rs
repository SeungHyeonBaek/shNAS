use crate::{
    auth::{self, SessionUser},
    catalog,
    config::Config,
    db, paths, perf, sync_catalog,
};
use anyhow::{Context, Result, bail};
use axum::{
    http::{HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use once_cell::sync::Lazy;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, UNIX_EPOCH},
};

const URL_QUOTE_SET: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');
const DISPLAY_USAGE_CACHE_TTL: Duration = Duration::from_secs(2);
static DISPLAY_QUOTA_USAGE: Lazy<Mutex<HashMap<PathBuf, (Instant, u64)>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static DISPLAY_RAW_USAGE: Lazy<Mutex<HashMap<PathBuf, (Instant, u64)>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static DISPLAY_LOGICAL_SCOPE_USAGE: Lazy<Mutex<HashMap<PathBuf, (Instant, u64)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

/// Fresh, fail-closed usage for admission. Never use a display TTL here.
pub fn enforcement_quota_usage(root: &Path) -> u64 {
    // A process-local TTL is not an admission authority: another process may
    // publish a file and retire its reservation before this process sees it.
    // Fail closed instead of treating failed traversal as zero usage.
    checked_enforcement_usage(root).unwrap_or(u64::MAX)
}

/// Keep scan errors distinct from a genuinely exhausted quota at admission.
pub fn checked_enforcement_usage(root: &Path) -> Result<u64> {
    perf::quota_usage_scanned();
    checked_quota_usage(root)
}

// ponytail: O(files) admission scan; use a shared journaled ledger only once all
// writers participate. Display-only caches remain unaffected.
pub fn checked_quota_usage(root: &Path) -> Result<u64> {
    checked_usage_tree(root, QuotaTree::Scope)
}
pub fn checked_shared_usage(root: &Path) -> Result<u64> {
    checked_usage_tree(root, QuotaTree::Shared)
}
#[derive(Clone, Copy)]
enum QuotaTree {
    Scope,
    Shared,
    VaultOwner,
    Appliance,
}
// A concurrent atomic publish can rename a child after directory enumeration.
// Never ignore that child or accept the partial sum: restart the entire scan.
// Only transient child NotFound is retryable, with a fixed three-scan budget.
fn quota_scan_disappeared(error: &anyhow::Error) -> bool {
    if !matches!(error.to_string().as_str(), "quota-scan-failed" | "quota-stat-failed") {
        return false;
    }
    error.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            || cause
                .downcast_ref::<walkdir::Error>()
                .and_then(|e| e.io_error())
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    })
}
fn retry_quota_scan(mut scan: impl FnMut() -> Result<u64>) -> Result<u64> {
    for attempt in 0..3 {
        match scan() {
            Err(error) if attempt < 2 && quota_scan_disappeared(&error) => continue,
            result => return result,
        }
    }
    unreachable!("bounded quota scan always returns its final result")
}
fn checked_usage_tree(root: &Path, tree: QuotaTree) -> Result<u64> {
    checked_usage_tree_observed(root, tree, |_| {})
}
fn checked_usage_tree_observed(root: &Path, tree: QuotaTree, mut before_stat: impl FnMut(&Path)) -> Result<u64> {
    retry_quota_scan(|| checked_usage_tree_once(root, tree, &mut before_stat))
}
fn checked_usage_tree_once(root: &Path, tree: QuotaTree, before_stat: &mut impl FnMut(&Path)) -> Result<u64> {
    let metadata = fs::symlink_metadata(root).context("quota-source-unavailable")?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        bail!("quota-source-unavailable")
    }
    let mut total = 0u64;
    let walker = walkdir::WalkDir::new(root).follow_links(false).into_iter().filter_entry(|entry| {
        if !entry.file_type().is_dir() {
            return true;
        }
        let Ok(relative) = entry.path().strip_prefix(root) else { return false };
        let parts = relative.components().filter_map(|part| part.as_os_str().to_str()).collect::<Vec<_>>();
        let reserved = match tree {
            QuotaTree::Scope => matches!(parts.as_slice(), [".uploads"]),
            QuotaTree::Shared => {
                matches!(parts.as_slice(), [".uploads" | ".trash" | ".versions" | ".thumbs" | ".previews"])
            }
            QuotaTree::VaultOwner => matches!(parts.as_slice(), [".parts"] | [_, ".parts"]),
            QuotaTree::Appliance => matches!(
                parts.as_slice(),
                [".backup-batches"]
                    | ["shared", ".uploads"]
                    | ["homes" | "teams", _, ".uploads"]
                    | [".vaults", _, ".parts"]
                    | [".vaults", _, _, ".parts"]
            ),
        };
        !reserved
    });
    for entry in walker {
        let entry = entry.context("quota-scan-failed")?;
        if entry.file_type().is_file() {
            before_stat(entry.path());
            total = total
                .checked_add(entry.metadata().context("quota-stat-failed")?.len())
                .context("quota-size-overflow")?;
        }
    }
    Ok(total)
}

/// Publication invalidates display estimates; authoritative usage is scanned.
pub fn note_enforcement_usage_delta(root: &Path, _delta: i64) {
    invalidate_enforcement_usage(root);
}
pub fn invalidate_enforcement_usage(root: &Path) {
    DISPLAY_QUOTA_USAGE.lock().unwrap().remove(root);
    DISPLAY_RAW_USAGE.lock().unwrap().remove(root);
    DISPLAY_LOGICAL_SCOPE_USAGE.lock().unwrap().remove(root);
}

pub fn usage(root: &Path) -> u64 {
    let mut total = 0u64;
    let walker = walkdir::WalkDir::new(root).follow_links(false).into_iter();
    for e in walker.filter_map(Result::ok) {
        if e.file_type().is_file() {
            if let Ok(m) = e.metadata() {
                total = total.saturating_add(m.len())
            }
        }
    }
    total
}

/// Bytes that count against a logical quota.
///
/// Upload workers preallocate resumable payloads under `.uploads` and
/// encrypted-vault payloads under `.parts`. Those files are already covered
/// by their database quota reservation. Counting them here as well would
/// charge an in-flight upload twice.
pub fn quota_usage(root: &Path) -> u64 {
    let mut total = 0u64;
    let walker = walkdir::WalkDir::new(root).follow_links(false).into_iter().filter_entry(|entry| {
        let name = entry.file_name().to_string_lossy();
        name != ".uploads" && name != ".parts"
    });
    for e in walker.filter_map(Result::ok) {
        if e.file_type().is_file() {
            if let Ok(m) = e.metadata() {
                total = total.saturating_add(m.len())
            }
        }
    }
    total
}

/// User-visible payload bytes in a scope. Hidden shNAS working trees are
/// excluded because uploads, trash, versions, and staging are protected by
/// their own reservations/retention plus the appliance-wide capacity guard.
pub fn logical_scope_usage(root: &Path) -> u64 {
    const INTERNAL_ROOT_DIRS: [&str; 5] = [".uploads", ".trash", ".versions", ".thumbs", ".previews"];
    let mut total = 0u64;
    let walker = walkdir::WalkDir::new(root).follow_links(false).into_iter().filter_entry(|entry| {
        !(entry.depth() == 1
            && entry.file_type().is_dir()
            && INTERNAL_ROOT_DIRS.contains(&entry.file_name().to_string_lossy().as_ref()))
    });
    for e in walker.filter_map(Result::ok) {
        if e.file_type().is_file() {
            if let Ok(m) = e.metadata() {
                total = total.saturating_add(m.len())
            }
        }
    }
    total
}

pub fn vault_usage(config: &Config, user_id: &str) -> u64 {
    let root = config.root.join(".vaults").join(user_id);
    if root.is_dir() { quota_usage(&root) } else { 0 }
}

/// Fresh vault bytes for quota enforcement; an absent vault is valid.
pub fn enforcement_vault_usage(config: &Config, user_id: &str) -> u64 {
    checked_enforcement_vault_usage(config, user_id).unwrap_or(u64::MAX)
}
/// Cheap form of the vault-source check used when the quota ledger is reused.
pub fn require_vault_source(config: &Config, user_id: &str) -> Result<()> {
    match fs::symlink_metadata(config.root.join(".vaults").join(user_id)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(()),
        Err(error) => Err(error).context("quota-source-unavailable"),
        _ => bail!("quota-source-unavailable"),
    }
}

pub fn checked_enforcement_vault_usage(config: &Config, user_id: &str) -> Result<u64> {
    let root = config.root.join(".vaults").join(user_id);
    match fs::symlink_metadata(&root) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => checked_usage_tree(&root, QuotaTree::VaultOwner),
        Err(error) => Err(error).context("quota-source-unavailable"),
        _ => bail!("quota-source-unavailable"),
    }
}

fn cached_display_usage(cache: &Mutex<HashMap<PathBuf, (Instant, u64)>>, root: &Path, scan: fn(&Path) -> u64) -> u64 {
    let now = Instant::now();
    if let Some((at, value)) = cache.lock().unwrap().get(root).copied() {
        if now.duration_since(at) < DISPLAY_USAGE_CACHE_TTL {
            return value;
        }
    }
    let value = scan(root);
    let mut cache = cache.lock().unwrap();
    if cache.len() > 256 {
        cache.retain(|_, (at, _)| now.duration_since(*at) < Duration::from_secs(30));
    }
    cache.insert(root.to_path_buf(), (now, value));
    value
}
fn cached_quota_usage(root: &Path) -> u64 {
    cached_display_usage(&DISPLAY_QUOTA_USAGE, root, quota_usage)
}
fn cached_usage(root: &Path) -> u64 {
    cached_display_usage(&DISPLAY_RAW_USAGE, root, usage)
}
fn cached_logical_scope_usage(root: &Path) -> u64 {
    cached_display_usage(&DISPLAY_LOGICAL_SCOPE_USAGE, root, logical_scope_usage)
}
fn cached_vault_usage(config: &Config, user_id: &str) -> u64 {
    let root = config.root.join(".vaults").join(user_id);
    if root.is_dir() { cached_quota_usage(&root) } else { 0 }
}

/// Read size for application-streamed file responses.
///
/// `ReaderStream::new` defaults to an 8 KiB buffer, which turns a 256 MiB
/// download into ~32k read syscalls plus the same number of stream chunks and
/// body frames. Measured on this host, that capped a single large GET at about
/// 118 MiB/s while the nginx `sendfile` offload reached about 3.2 GiB/s. A
/// larger read keeps the streamed path within range of the offload path for
/// deployments where the front end cannot open the data tree itself.
///
/// 512 KiB is deliberate: it is large enough to amortize syscall and framing
/// overhead, and small enough that a few hundred concurrent transfers do not
/// dominate resident memory.
pub const STREAM_CHUNK_BYTES: usize = 512 * 1024;

pub fn mime_for(name: &str) -> String {
    let suffix = Path::new(name).extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase();
    let custom = match suffix.as_str() {
        "hwp" => Some("application/x-hwp"),
        "hwpx" => Some("application/hwp+zip"),
        "md" => Some("text/markdown"),
        "yml" | "yaml" => Some("text/yaml"),
        "toml" | "log" | "ini" | "conf" => Some("text/plain"),
        "heic" => Some("image/heic"),
        "heif" => Some("image/heif"),
        "avif" => Some("image/avif"),
        "mkv" => Some("video/x-matroska"),
        "m4v" => Some("video/x-m4v"),
        "opus" => Some("audio/opus"),
        "flac" => Some("audio/flac"),
        "7z" => Some("application/x-7z-compressed"),
        "zst" => Some("application/zstd"),
        _ => None,
    };
    custom
        .map(str::to_owned)
        .or_else(|| mime_guess::from_path(name).first_raw().map(str::to_owned))
        .unwrap_or_else(|| "application/octet-stream".into())
}

pub fn rel(path: &Path, root: &Path) -> Result<String> {
    let value = path.strip_prefix(root)?.to_string_lossy().replace(char::from(92), "/");
    Ok(if value.is_empty() { ".".into() } else { value })
}

fn item_with_entry_count(path: &Path, root: &Path, count_entries: bool) -> Result<Value> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        bail!("symlink-not-listed")
    };
    let directory = meta.is_dir();
    let modified = meta.modified()?.duration_since(UNIX_EPOCH).unwrap_or_default();
    let mut value = json!({"name":path.file_name().and_then(|v|v.to_str()).unwrap_or(""),"path":rel(path,root)?,"directory":directory,"size":meta.len(),"modified":modified.as_secs() as i64,"revision":format!("{}",modified.as_nanos()),"type":mime_for(path.file_name().and_then(|v|v.to_str()).unwrap_or(""))});
    if directory {
        let count = if count_entries {
            fs::read_dir(path).ok().map(|iter| {
                iter.filter_map(Result::ok).filter(|e| !e.file_name().to_string_lossy().starts_with('.')).count()
            })
        } else {
            None
        };
        value.as_object_mut().unwrap().insert("entries".into(), count.map(|v| json!(v)).unwrap_or(Value::Null));
    }
    Ok(value)
}
pub fn item(path: &Path, root: &Path) -> Result<Value> {
    item_with_entry_count(path, root, true)
}
fn listing_item(path: &Path, root: &Path) -> Result<Value> {
    item_with_entry_count(path, root, false)
}

fn list_names(directory: &Path) -> Result<(Vec<String>, usize)> {
    let mut entries: Vec<(bool, String, String)> = Vec::new();
    let mut folders = 0;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        };
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        };
        let dir = ft.is_dir();
        if dir {
            folders += 1
        };
        entries.push((!dir, name.to_lowercase(), name));
    }
    entries.sort();
    Ok((entries.into_iter().map(|(_, _, n)| n).collect(), folders))
}

pub fn list_directory(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    raw_path: &str,
    cursor: &str,
    limit: usize,
    sort: &str,
    ascending: bool,
    paged: bool,
) -> Result<Value> {
    let root = auth::scope_root(config, user, scope)?;
    fs::create_dir_all(&root).ok();
    let directory = paths::user_path(&root, raw_path)?;
    let meta = fs::symlink_metadata(&directory)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        bail!("not-directory")
    };
    if paged {
        return catalog::list_page(
            config,
            &catalog::namespace(user, scope),
            &root,
            &directory,
            cursor,
            limit.clamp(50, 500),
            sort,
            ascending,
        );
    }
    let legacy_limit = std::env::var("NAS_LIST_LEGACY_MAX_ENTRIES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(2000)
        .clamp(100, 20_000);
    let mut visible = 0usize;
    for child in fs::read_dir(&directory)? {
        let child = child?;
        if child.file_name().to_string_lossy().starts_with('.') || child.file_type()?.is_symlink() {
            continue;
        }
        visible += 1;
        if visible > legacy_limit {
            bail!("pagination-required")
        }
    }
    let (names, _) = list_names(&directory)?;
    let rows = names.into_iter().filter_map(|n| item(&directory.join(n), &root).ok()).collect::<Vec<_>>();
    Ok(json!({"path":rel(&directory,&root)?,"items":rows}))
}

pub fn touch_metadata(config: &Config, user: &SessionUser, scope: &str, path: &str) {
    let now = auth::now();
    let unchanged = (|| -> Result<bool> {
        let conn = db::open_readonly(&config.db)?;
        Ok(conn
            .prepare_cached("SELECT accessed FROM file_metadata WHERE owner_id=? AND scope=? AND path=?")?
            .query_row(params![user.id, scope, path], |r| r.get::<_, i64>(0))
            .optional()?
            .is_some_and(|at| at >= now))
    })()
    .unwrap_or(false);
    if unchanged {
        return;
    }
    // The access time only orders "recent files". Losing the last few touches
    // on power loss is harmless, so this commit skips the WAL fsync that would
    // otherwise cost a full disk sync on every download (25-30 ms on an HDD).
    // The next FULL commit or checkpoint makes the row durable.
    if let Ok(conn) = db::open(&config.db) {
        if conn.pragma_update(None, "synchronous", "NORMAL").is_err() {
            return;
        }
        let _=conn.execute(
        "INSERT INTO file_metadata(owner_id,scope,path,tags,favorite,accessed) VALUES(?,?,?,'[]',0,?)
         ON CONFLICT(owner_id,scope,path) DO UPDATE SET accessed=excluded.accessed WHERE file_metadata.accessed<excluded.accessed",
        params![user.id,scope,path,now]);
        let _ = conn.pragma_update(None, "synchronous", "FULL");
    }
}

pub fn transfer_target(config: &Config, user: &SessionUser, scope: &str, raw_path: &str) -> Result<(PathBuf, String)> {
    let root = auth::scope_root(config, user, scope)?;
    let target = paths::user_path(&root, raw_path)?;
    let meta = fs::symlink_metadata(&target)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        bail!("not-found")
    };
    let resolved = fs::canonicalize(&target)?;
    let canonical_root = fs::canonicalize(&root)?;
    if resolved != canonical_root && !resolved.starts_with(&canonical_root) {
        bail!("path-outside-root")
    };
    if paths::reserved_scope_path(resolved.strip_prefix(&canonical_root)?) {
        bail!("reserved-path")
    };
    let name = resolved.file_name().and_then(|v| v.to_str()).unwrap_or("file").to_owned();
    Ok((resolved, name))
}

/// X-Accel offload hands the path to the front end, which opens the file as its
/// own worker user. When that user cannot read the file the front end answers
/// 403 and the application never learns about it, so an unreadable target must
/// fall back to streaming through the application instead of being offloaded.
/// The check is a cheap in-process permission probe against the configured
/// offload identity; no file is opened here.
pub fn offload_viable(path: &Path, meta: &fs::Metadata) -> bool {
    offload_viable_for(path, meta, offload_identity().as_ref().map(|(uid, gids)| (*uid, gids.as_slice())))
}

/// Pure form of the offload probe: the caller supplies the front-end identity
/// instead of the process environment. Tests drive this directly so they never
/// mutate global state, which is what made the env-based variants race against
/// each other under the parallel test runner.
pub fn offload_viable_for(path: &Path, meta: &fs::Metadata, identity: Option<(u32, &[u32])>) -> bool {
    let Some((uid, gids)) = identity else { return true };
    if uid == 0 {
        return true;
    }
    if !readable_by(meta, uid, gids) {
        return false;
    }
    let mut cursor = path.parent();
    while let Some(dir) = cursor {
        let Ok(dir_meta) = fs::symlink_metadata(dir) else { return false };
        if !searchable_by(&dir_meta, uid, gids) {
            return false;
        }
        if dir.parent() == Some(dir) {
            break;
        }
        cursor = dir.parent();
    }
    true
}

/// Configured front-end identity as (uid, gids). None disables the probe so
/// deployments that do not offload keep the previous behaviour exactly.
fn offload_identity() -> Option<(u32, Vec<u32>)> {
    let raw = std::env::var("NAS_HTTP_OFFLOAD_UID").ok()?;
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let uid = raw.parse::<u32>().ok()?;
    let gids = std::env::var("NAS_HTTP_OFFLOAD_GIDS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|part| part.trim().parse::<u32>().ok())
        .collect();
    Some((uid, gids))
}

fn readable_by(meta: &fs::Metadata, uid: u32, gids: &[u32]) -> bool {
    permitted(meta, uid, gids, 0o400, 0o040, 0o004)
}
fn searchable_by(meta: &fs::Metadata, uid: u32, gids: &[u32]) -> bool {
    permitted(meta, uid, gids, 0o100, 0o010, 0o001)
}

fn permitted(meta: &fs::Metadata, uid: u32, gids: &[u32], owner: u32, group: u32, other: u32) -> bool {
    let mode = meta.permissions().mode();
    if meta.uid() == uid {
        return mode & owner != 0;
    }
    if gids.contains(&meta.gid()) {
        return mode & group != 0;
    }
    mode & other != 0
}

pub fn accel_resolved_response(config: &Config, resolved: &Path, name: &str, download: bool) -> Result<Response> {
    let canonical_root = fs::canonicalize(&config.root)?;
    let resolved = fs::canonicalize(resolved)?;
    if resolved != canonical_root && !resolved.starts_with(&canonical_root) {
        bail!("path-outside-root")
    };
    let meta = fs::symlink_metadata(&resolved)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        bail!("not-found")
    };
    if !offload_viable(&resolved, &meta) {
        bail!("offload-unreadable")
    };
    let relative = resolved.strip_prefix(&canonical_root)?;
    let rel = relative
        .components()
        .map(|c| utf8_percent_encode(&c.as_os_str().to_string_lossy(), URL_QUOTE_SET).to_string())
        .collect::<Vec<_>>()
        .join("/");
    let disposition = if download { "attachment" } else { "inline" };
    let encoded = utf8_percent_encode(name, URL_QUOTE_SET).to_string();
    let etag = sync_catalog::metadata_etag(&meta);
    perf::x_accel();
    let mut response = StatusCode::OK.into_response();
    auth::apply_common_headers(response.headers_mut());
    response.headers_mut().insert("content-type", HeaderValue::from_str(&mime_for(name))?);
    response.headers_mut().insert("accept-ranges", HeaderValue::from_static("bytes"));
    response.headers_mut().insert("etag", HeaderValue::from_str(&etag)?);
    response
        .headers_mut()
        .insert("content-disposition", HeaderValue::from_str(&format!("{disposition}; filename*=UTF-8''{encoded}"))?);
    response.headers_mut().insert("x-accel-redirect", HeaderValue::from_str(&format!("/__shnas_data__/{rel}"))?);
    Ok(response)
}

pub fn accel_response(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    raw_path: &str,
    download: bool,
) -> Result<Response> {
    let (resolved, name) = transfer_target(config, user, scope, raw_path)?;
    accel_resolved_response(config, &resolved, &name, download)
}

pub fn capabilities_me(config: &Config, user: &SessionUser) -> Result<Value> {
    // A guest session is deliberately a shared-only principal. Returning
    // `home` here made the client briefly render a private scope before the
    // subsequent scope guard corrected it, and exposed an unnecessary
    // capability to API consumers.
    let resources = if user.guest { json!(["shared"]) } else { json!(["home", "shared"]) };
    let usage = if user.guest {
        json!({"bytes":null,"observation":{"state":"not-applicable"}})
    } else {
        display_namespace_usage(config, &format!("home:{}", user.id))
    };
    Ok(
        json!({"user":{"id":user.id,"username":user.username,"role":user.role,"state":user.state,"must_change_password":user.must_change_password,"quota_bytes":user.quota_bytes,"usage_bytes":usage["bytes"],"usage_observation":usage["observation"],"profile":{"display_name":user.display_name,"email":user.email,"timezone":user.timezone,"locale":user.locale},"guest":user.guest,"created":user.created,"password_changed":user.password_changed,"privacy_mode":user.privacy_mode,"device_id":user.device_id},"csrf":user.csrf,"resources":resources,"capabilities":auth::capabilities(config)?}),
    )
}

pub fn total_usage_with_connection(config: &Config, conn: &Connection) -> Result<u64> {
    let reserved: i64 = conn.query_row("SELECT COALESCE(SUM(bytes),0) FROM quota_reservations", [], |r| r.get(0))?;
    Ok(quota_usage(&config.root).saturating_add(reserved.max(0) as u64))
}

/// Fresh logical bytes plus outstanding reservations. The private backup batch
/// staging area contains duplicate encrypted chunks, not user payload. Physical
/// capacity is checked separately, so staging cannot consume the disk unchecked.
pub fn enforcement_total_usage_with_connection(config: &Config, conn: &Connection) -> Result<u64> {
    let reserved: i64 = conn.query_row("SELECT COALESCE(SUM(bytes),0) FROM quota_reservations", [], |r| r.get(0))?;
    Ok(checked_usage_tree(&config.root, QuotaTree::Appliance)?.saturating_add(reserved.max(0) as u64))
}

pub fn total_usage(config: &Config) -> Result<u64> {
    let conn = db::open(&config.db)?;
    total_usage_with_connection(config, &conn)
}

pub fn shared_quota_limit_with_connection(conn: &Connection) -> Result<u64> {
    let raw = conn
        .query_row("SELECT value FROM settings WHERE name='quota:shared_bytes'", [], |r| r.get::<_, String>(0))
        .optional()?;
    let Some(raw) = raw else { return Ok(0) };
    let value = raw.parse::<u64>().context("invalid-shared-quota-setting")?;
    if value > (1u64 << 50) {
        bail!("invalid-shared-quota-setting")
    };
    Ok(value)
}

pub fn shared_quota_limit(config: &Config) -> Result<u64> {
    let conn = db::open(&config.db)?;
    shared_quota_limit_with_connection(&conn)
}

fn team_folder_quota(config: &Config, scope: &str) -> Result<u64> {
    let Some(folder) = scope.strip_prefix("team:") else { return Ok(0) };
    let conn = db::open(&config.db)?;
    Ok(conn
        .query_row("SELECT quota_bytes FROM team_folders WHERE id=?", params![folder], |r| r.get::<_, i64>(0))
        .optional()?
        .unwrap_or(0)
        .max(0) as u64)
}

fn home_quota(config: &Config, user: &SessionUser, scope: &str) -> Result<(String, u64)> {
    let owner = scope.strip_prefix("home:").unwrap_or(&user.id);
    let conn = db::open(&config.db)?;
    let quota = conn
        .query_row("SELECT quota_bytes FROM users WHERE id=?", params![owner], |r| r.get::<_, i64>(0))
        .optional()?
        .context("user-not-found")?;
    Ok((owner.to_owned(), quota.max(0) as u64))
}

#[derive(Clone, Debug)]
struct UsageObservation {
    bytes: Option<u64>,
    state: String,
    checked_at: i64,
    sequence: i64,
    policy: String,
}
impl UsageObservation {
    fn value(&self) -> Value {
        json!({"state":self.state,"as_of":self.checked_at,"observed_seq":self.sequence,"policy":self.policy,"admission":"fresh-scan","native_enforcement":false})
    }
}
fn usage_policy(namespace: &str) -> Result<&'static str> {
    if namespace == "appliance" {
        Ok("appliance-v1")
    } else if namespace == "shared" {
        Ok("shared-v1")
    } else if namespace.starts_with("home:") || namespace.starts_with("team:") {
        Ok("scope-v1")
    } else {
        bail!("invalid-quota-namespace")
    }
}
fn usage_root_in(conn: &Connection, config: &Config, namespace: &str) -> Result<PathBuf> {
    if namespace == "appliance" {
        Ok(config.root.clone())
    } else {
        crate::namespace_move::namespace_root_in(conn, config, namespace, false)
    }
}
fn usage_root(config: &Config, namespace: &str) -> Result<PathBuf> {
    let conn = db::open_readonly(&config.db)?;
    usage_root_in(&conn, config, namespace)
}
/// Display estimates may be unavailable while a root activates. Never fall
/// back to the retained source or turn an unavailable observation into zero.
/// Namespace authorization remains the calling endpoint's responsibility.
pub fn display_namespace_usage(config: &Config, namespace: &str) -> Value {
    match usage_observation(config, namespace) {
        Ok(observed) => json!({"bytes":observed.bytes,"observation":observed.value()}),
        Err(_) => {
            json!({"bytes":null,"observation":{"state":"unavailable","as_of":null,"admission":"fresh-scan","native_enforcement":false}})
        }
    }
}
fn usage_sequence(conn: &Connection, namespace: &str) -> Result<i64> {
    Ok(if namespace == "appliance" {
        conn.query_row("SELECT COALESCE(MAX(seq),0) FROM core_events", [], |row| row.get(0))?
    } else {
        conn.query_row("SELECT change_seq FROM catalog_state WHERE namespace=?", params![namespace], |row| row.get(0))
            .optional()?
            .unwrap_or(0)
    })
}
fn usage_age() -> i64 {
    std::env::var("NAS_USAGE_OBSERVATION_SECONDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(60)
        .clamp(10, 3600)
}
fn usage_observation(config: &Config, namespace: &str) -> Result<UsageObservation> {
    let policy = usage_policy(namespace)?;
    let root = usage_root(config, namespace)?;
    let metadata = fs::symlink_metadata(&root)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        bail!("quota-source-unavailable")
    }
    let now = auth::now();
    let conn = db::open_readonly(&config.db)?;
    let sequence = usage_sequence(&conn, namespace)?;
    let row=conn.query_row("SELECT used_bytes,state,checked_at,observed_seq,root_device,root_inode,attempted_at FROM quota_shadow WHERE namespace=? AND kind=? AND policy_version=1",params![namespace,policy],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?,row.get::<_,i64>(2)?,row.get::<_,i64>(3)?,row.get::<_,i64>(4)?,row.get::<_,i64>(5)?,row.get::<_,i64>(6)?))).optional()?;
    let key = format!("{namespace}:{policy}");
    // Every /me and listing of a stale namespace reaches the queueing step below. Once the
    // observation is queued, learning that here keeps those requests off SQLite's write lock.
    let already_queued=row.is_some()&&conn.query_row("SELECT EXISTS(SELECT 1 FROM core_jobs WHERE kind='quota.observe' AND dedupe_key=? AND state IN ('queued','running'))",params![key],|r|r.get::<_,bool>(0))?;
    drop(conn);
    let same_root = row.as_ref().is_some_and(|row| row.4 == metadata.dev() as i64 && row.5 == metadata.ino() as i64);
    let mut result =
        UsageObservation { bytes: None, state: "unknown".into(), checked_at: 0, sequence: 0, policy: policy.into() };
    if let Some(row) = row.as_ref().filter(|_| same_root) {
        result.checked_at = row.2;
        result.sequence = row.3;
        if row.2 > 0 {
            result.bytes = Some(row.0.max(0) as u64);
        }
        result.state = if row.1 == "fresh" && (row.3 != sequence || row.2 < now - usage_age()) {
            "stale".into()
        } else {
            row.1.clone()
        };
    }
    if !same_root && row.as_ref().is_some_and(|row| row.1 == "error") {
        result.state = "error".into();
    }
    let should_queue =
        result.state != "fresh" && !row.as_ref().is_some_and(|row| row.1 == "error" && row.6 > now - usage_age());
    if should_queue && !already_queued {
        let mut conn = db::open(&config.db)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO quota_shadow(namespace,kind,state) VALUES(?,?,'unknown') ON CONFLICT(namespace,kind) DO NOTHING",params![namespace,policy])?;
        let queued = crate::jobs::enqueue_in(
            &tx,
            "quota.observe",
            Some(&key),
            &json!({"v":1,"namespace":namespace,"policy":policy}),
            3,
        )?;
        tx.commit()?;
        if queued {
            perf::job_enqueued();
            crate::jobs::wake(config);
        }
    }
    Ok(result)
}
fn usage_lease(tx: &rusqlite::Transaction<'_>, job: &crate::jobs::Job, owner: &str) -> Result<()> {
    let owns:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM core_jobs WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>MAX(?,CAST(strftime('%s','now') AS INTEGER)))",params![job.id,owner,job.fence,auth::now()],|row|row.get(0))?;
    if !owns {
        bail!("quota-observation-lease-lost")
    }
    Ok(())
}
fn observe_usage(
    config: &Config,
    namespace: &str,
    policy: &str,
    job: &crate::jobs::Job,
    owner: &str,
    mut observed: impl FnMut() -> Result<()>,
) -> Result<u64> {
    if usage_policy(namespace)? != policy {
        bail!("invalid-quota-job")
    }
    let (root, before, sequence, root_revision) = {
        let conn = db::open_readonly(&config.db)?;
        let tx = conn.unchecked_transaction()?;
        let root = usage_root_in(&tx, config, namespace)?;
        let before = fs::symlink_metadata(&root)?;
        let sequence = usage_sequence(&tx, namespace)?;
        let revision = if namespace == "appliance" {
            None
        } else {
            Some(crate::namespace_move::root_observation_token(&tx, config, namespace)?)
        };
        tx.commit()?;
        (root, before, sequence, revision)
    };
    let tree = match policy {
        "appliance-v1" => QuotaTree::Appliance,
        "shared-v1" => QuotaTree::Shared,
        "scope-v1" => QuotaTree::Scope,
        _ => bail!("invalid-quota-job"),
    };
    let mut heartbeat = Instant::now();
    let mut lease_lost = false;
    let mut tick = |_: &Path| {
        if heartbeat.elapsed().as_secs() >= 1 {
            if crate::jobs::heartbeat(config, job, owner, 300).ok() != Some(true) {
                lease_lost = true;
            }
            heartbeat = Instant::now();
        }
    };
    // This reuses the admission accounting rules, but never the admission
    // decision. No DB transaction or reservation lock is held during the walk.
    let mut bytes = checked_usage_tree_observed(&root, tree, &mut tick)?;
    if let Some(user) = namespace.strip_prefix("home:") {
        let vault = config.root.join(".vaults").join(user);
        match fs::symlink_metadata(&vault) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                bytes = bytes
                    .checked_add(checked_usage_tree_observed(&vault, QuotaTree::VaultOwner, &mut tick)?)
                    .context("quota-size-overflow")?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => bail!("quota-source-unavailable"),
        }
    }
    if lease_lost {
        bail!("quota-observation-lease-lost")
    };
    observed()?;
    let after = fs::symlink_metadata(&root)?;
    if !crate::content_identity::same_metadata(&before, &after) {
        bail!("quota-observation-changed")
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    usage_lease(&tx, job, owner)?;
    if usage_sequence(&tx, namespace)? != sequence {
        bail!("quota-observation-changed")
    }
    if let Some(before) = root_revision {
        if crate::namespace_move::root_observation_token(&tx, config, namespace)? != before {
            bail!("quota-observation-changed")
        }
    }
    tx.execute("INSERT INTO quota_shadow(namespace,kind,root_device,root_inode,used_bytes,observed_seq,state,policy_version,checked_at,error_code) VALUES(?,?,?,?,?,?,'fresh',1,?,'') ON CONFLICT(namespace,kind) DO UPDATE SET root_device=excluded.root_device,root_inode=excluded.root_inode,used_bytes=excluded.used_bytes,observed_seq=excluded.observed_seq,state='fresh',policy_version=1,checked_at=excluded.checked_at,attempted_at=excluded.checked_at,error_code=''",params![namespace,policy,before.dev() as i64,before.ino() as i64,i64::try_from(bytes)?,sequence,auth::now()])?;
    tx.commit()?;
    Ok(bytes)
}
/// Durable display observations. Every writer still uses checked fresh scans
/// for quota admission until a verified kernel quota covers that whole scope.
pub fn process_usage_observations(config: &Config, owner: &str, limit: usize) -> Result<usize> {
    let _ = crate::jobs::recover(config)?;
    let mut processed = 0;
    for _ in 0..limit {
        let Some(job) = crate::jobs::claim(config, "quota.observe", owner, 300)? else { break };
        let namespace = job.payload.get("namespace").and_then(Value::as_str).unwrap_or("");
        let policy = job.payload.get("policy").and_then(Value::as_str).unwrap_or("");
        let valid = job
            .payload
            .as_object()
            .is_some_and(|object| object.len() == 3 && object.get("v").and_then(Value::as_i64) == Some(1));
        let result = if valid {
            observe_usage(config, namespace, policy, &job, owner, || Ok(()))
        } else {
            Err(anyhow::anyhow!("invalid-quota-job"))
        };
        match result {
            Ok(bytes) => {
                let _ = crate::jobs::succeed_with_result(
                    config,
                    &job,
                    owner,
                    Some(&json!({"bytes":bytes,"admission":"fresh-scan"})),
                )?;
            }
            Err(error) => {
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                if usage_lease(&tx, &job, owner).is_ok() {
                    let changed = error.to_string() == "quota-observation-changed";
                    tx.execute(
                        "UPDATE quota_shadow SET state=?,attempted_at=?,error_code=? WHERE namespace=? AND kind=?",
                        params![
                            if changed { "dirty" } else { "error" },
                            auth::now(),
                            if changed { "observation-changed" } else { "source-unavailable" },
                            namespace,
                            policy
                        ],
                    )?;
                    tx.commit()?;
                } else {
                    drop(tx);
                }
                drop(conn);
                let _ = crate::jobs::fail(config, &job, owner, &error.to_string())?;
            }
        }
        processed += 1;
    }
    Ok(processed)
}

pub fn storage_summary(config: &Config, user: &SessionUser, scope: &str) -> Result<Value> {
    let root = auth::scope_root(config, user, scope)?;
    let (physical_total, physical_free) = statvfs(&root)?;
    let physical_used = physical_total.saturating_sub(physical_free);
    let namespace = catalog::namespace(user, scope);
    let observation = usage_observation(config, &namespace)?;
    let appliance_observation =
        if config.total_quota_bytes > 0 { Some(usage_observation(config, "appliance")?) } else { None };
    let conn = db::open_readonly(&config.db)?;
    let now = auth::now();
    let all_reserved = conn
        .query_row(
            "SELECT COALESCE(SUM(bytes),0) FROM quota_reservations WHERE expires=0 OR expires>?",
            params![now],
            |row| row.get::<_, i64>(0),
        )?
        .max(0) as u64;
    let reservation_owner = if scope == "home" { Some(user.id.as_str()) } else { scope.strip_prefix("home:") };
    let reserved_bytes = if scope == "shared" || scope.starts_with("team:") {
        conn.query_row(
            "SELECT COALESCE(SUM(bytes),0) FROM quota_reservations WHERE scope=? AND (expires=0 OR expires>?)",
            params![scope, now],
            |row| row.get::<_, i64>(0),
        )?
        .max(0) as u64
    } else if let Some(owner) = reservation_owner {
        conn.query_row(
            "SELECT COALESCE(SUM(bytes),0) FROM quota_reservations WHERE user_id=? AND (expires=0 OR expires>?)",
            params![owner, now],
            |row| row.get::<_, i64>(0),
        )?
        .max(0) as u64
    } else {
        0
    };
    let appliance_total =
        if config.total_quota_bytes > 0 { physical_total.min(config.total_quota_bytes) } else { physical_total };
    let appliance_used = if let Some(observation) = &appliance_observation {
        observation.bytes.map(|bytes| bytes.saturating_add(all_reserved))
    } else {
        Some(physical_used)
    };
    let appliance_free = appliance_used.map(|used| appliance_total.saturating_sub(used).min(physical_free));
    let (quota_bytes, metered, policy) = if scope == "shared" {
        let quota = shared_quota_limit_with_connection(&conn)?;
        (quota, quota > 0, if quota > 0 { "shared-quota" } else { "shared-unmetered" })
    } else if scope.starts_with("team:") {
        let quota = team_folder_quota(config, scope)?;
        (quota, quota > 0, if quota > 0 { "team-quota" } else { "team-unmetered" })
    } else {
        let (_, quota) = home_quota(config, user, scope)?;
        (quota, true, "per-user-quota")
    };
    let used = observation.bytes;
    let quota_free = if metered { used.map(|used| quota_bytes.saturating_sub(used)) } else { None };
    let total = if metered { quota_bytes } else { appliance_total };
    let free = if metered {
        quota_free.zip(appliance_free).map(|(quota, appliance)| quota.min(appliance))
    } else {
        appliance_free
    };
    let upload_free = if metered {
        quota_free.zip(appliance_free).map(|(quota, appliance)| quota.saturating_sub(reserved_bytes).min(appliance))
    } else {
        appliance_free
    };
    Ok(
        json!({"v":1,"scope":scope,"total":total,"used":used,"free":free,"upload_free_bytes":upload_free.unwrap_or(0),"reserved_bytes":reserved_bytes,"quota_bytes":quota_bytes,"quota_metered":metered,"quota_free_bytes":quota_free,"over_quota":used.map(|used|metered&&used>quota_bytes),"policy":policy,"usage_observation":observation.value(),"physical_total":physical_total,"physical_used":physical_used,"physical_free":physical_free,"appliance":{"total":appliance_total,"used":appliance_used,"free":appliance_free,"policy":if config.total_quota_bytes>0{"global-quota"}else{"physical"},"usage_observation":appliance_observation.map(|observation|observation.value()),"reserved_bytes":all_reserved}}),
    )
}

fn statvfs(path: &Path) -> Result<(u64, u64)> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c = CString::new(path.as_os_str().as_bytes())?;
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    let rc = unsafe { libc::statvfs(c.as_ptr(), s.as_mut_ptr()) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error().into());
    };
    let s = unsafe { s.assume_init() };
    Ok(((s.f_blocks as u64) * (s.f_frsize as u64), (s.f_bavail as u64) * (s.f_frsize as u64)))
}

pub fn ensure_cooperative_mode(path: &Path, is_dir: bool) -> Result<()> {
    let mode = if is_dir { 0o770 } else { 0o660 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforcement_usage_observes_other_writer_without_waiting_for_ttl() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("a.bin"), vec![0u8; 1000]).unwrap();
        assert_eq!(enforcement_quota_usage(root), 1000);
        // Simulate another process publishing without a local cache hook.
        fs::write(root.join("b.bin"), vec![0u8; 500]).unwrap();
        assert_eq!(enforcement_quota_usage(root), 1500, "a different writer must be visible immediately");
        // Committed writes report their delta, so enforcement stays aligned.
        note_enforcement_usage_delta(root, 500);
        assert_eq!(enforcement_quota_usage(root), 1500);
        // Explicit invalidation forces a true walk.
        invalidate_enforcement_usage(root);
        assert_eq!(enforcement_quota_usage(root), 1500);
        assert_eq!(quota_usage(root), 1500, "cache must agree with a full scan");
    }

    #[test]
    fn appliance_enforcement_total_is_fresh_and_counts_reservations() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        db::initialize(&config).unwrap();
        let home = config.root.join("homes").join("u1");
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("a.bin"), vec![0u8; 4000]).unwrap();
        invalidate_enforcement_usage(&config.root);
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('u1','u1','user','x',0,'active',1)",[]).unwrap();
        let first = enforcement_total_usage_with_connection(&config, &conn).unwrap();
        assert!(first >= 4000, "the first call walks the appliance tree");
        // Another process may publish and release its reservation before us.
        fs::write(home.join("b.bin"), vec![0u8; 7000]).unwrap();
        assert_eq!(
            enforcement_total_usage_with_connection(&config, &conn).unwrap(),
            first + 7000,
            "a completed external write is immediately visible"
        );
        // Committed writes fold their delta in, so enforcement tracks the tree.
        note_enforcement_usage_delta(&config.root, 7000);
        assert_eq!(enforcement_total_usage_with_connection(&config, &conn).unwrap(), first + 7000);
        // Outstanding reservations still count on top of the cached total, so an
        // in-flight upload cannot be admitted twice against the appliance cap.
        conn.execute(
            "INSERT INTO quota_reservations(id,user_id,scope,bytes,created,expires) VALUES('r1','u1','home',9000,1,0)",
            [],
        )
        .unwrap();
        assert_eq!(
            enforcement_total_usage_with_connection(&config, &conn).unwrap(),
            checked_quota_usage(&config.root).unwrap() + 9000,
            "reservations are added to fresh usage including SQLite growth"
        );
        invalidate_enforcement_usage(&config.root);
        let rescanned = enforcement_total_usage_with_connection(&config, &conn).unwrap();
        assert_eq!(rescanned, quota_usage(&config.root) + 9000, "a rescan agrees with a full walk plus reservations");
    }

    #[test]
    fn enforcement_usage_delta_cannot_underflow() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("a.bin"), vec![0u8; 10]).unwrap();
        assert_eq!(enforcement_quota_usage(root), 10);
        note_enforcement_usage_delta(root, -1_000_000);
        assert_eq!(enforcement_quota_usage(root), 10, "a hint may not lower authoritative usage");
        invalidate_enforcement_usage(root);
    }

    fn list_kind(name: &str) -> u8 {
        match Path::new(name).extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "webp" => 1,
            "txt" | "md" | "log" | "csv" | "json" => 5,
            _ => 8,
        }
    }
    fn list_names_ordered(directory: &Path) -> Result<(Vec<String>, usize)> {
        let mut entries = Vec::new();
        let mut folders = 0;
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || entry.file_type()?.is_symlink() {
                continue;
            };
            let dir = entry.file_type()?.is_dir();
            if dir {
                folders += 1
            };
            entries.push((!dir, if dir { 0 } else { list_kind(&name) }, name.to_lowercase(), name));
        }
        entries.sort();
        Ok((entries.into_iter().map(|(_, _, _, name)| name).collect(), folders))
    }

    #[test]
    fn paged_listing_skips_child_directory_scan() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("child.txt"), b"child").unwrap();

        let detailed = item(&folder, temp.path()).unwrap();
        let paged = listing_item(&folder, temp.path()).unwrap();
        assert_eq!(detailed["entries"], json!(1));
        assert!(paged["entries"].is_null());
    }

    #[test]
    fn ordered_list_keeps_folders_first_and_groups_file_kinds() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("folder")).unwrap();
        fs::write(temp.path().join("notes.txt"), b"text").unwrap();
        fs::write(temp.path().join("photo.jpg"), b"image").unwrap();
        fs::write(temp.path().join("unknown.bin"), b"other").unwrap();

        let (names, folders) = list_names_ordered(temp.path()).unwrap();
        assert_eq!(folders, 1);
        assert_eq!(names, ["folder", "photo.jpg", "notes.txt", "unknown.bin"]);
    }

    #[test]
    fn logical_scope_usage_counts_dotfiles_but_skips_only_internal_root_trees() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("visible.bin"), b"abc").unwrap();
        fs::write(temp.path().join(".user-hidden.bin"), b"1234").unwrap();
        for name in [".uploads", ".trash", ".versions", ".thumbs", ".previews"] {
            let dir = temp.path().join(name);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("internal.bin"), vec![0u8; 100]).unwrap();
        }
        let nested = temp.path().join("folder/.uploads");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("user.bin"), b"12345").unwrap();
        assert_eq!(logical_scope_usage(temp.path()), 12, "3 visible + 4 dotfile + 5 nested user payload bytes");
    }

    /// Front-end identity used by the pure probe tests. 65534 is nobody on the
    /// deployment image, and the test process never runs as that user, so an
    /// owner-only file is genuinely unreadable for it.
    const FRONT_END: (u32, &[u32]) = (65534, &[65534]);

    #[test]
    fn offload_is_viable_when_no_front_end_identity_is_configured() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("payload.bin");
        fs::write(&file, b"bytes").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let meta = fs::symlink_metadata(&file).unwrap();
        assert!(offload_viable_for(&file, &meta, None), "unconfigured probe must not change behaviour");
    }

    #[test]
    fn offload_is_refused_when_front_end_user_cannot_read_the_file() {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let file = temp.path().join("private.bin");
        fs::write(&file, b"bytes").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let meta = fs::symlink_metadata(&file).unwrap();
        assert!(!offload_viable_for(&file, &meta, Some(FRONT_END)), "owner-only file is unreadable by the front end");
    }

    #[test]
    fn offload_is_allowed_for_world_readable_files() {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let file = temp.path().join("public.bin");
        fs::write(&file, b"bytes").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        let meta = fs::symlink_metadata(&file).unwrap();
        assert!(offload_viable_for(&file, &meta, Some(FRONT_END)), "world-readable file is offloadable");
    }

    #[test]
    fn offload_is_refused_when_a_parent_directory_blocks_traversal() {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let closed = temp.path().join("closed");
        fs::create_dir(&closed).unwrap();
        let file = closed.join("public.bin");
        fs::write(&file, b"bytes").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        let meta = fs::symlink_metadata(&file).unwrap();
        let refused = !offload_viable_for(&file, &meta, Some(FRONT_END));
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(refused, "a 0700 ancestor blocks the front end even for a readable file");
    }

    #[test]
    fn offload_probe_trusts_a_root_front_end() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("private.bin");
        fs::write(&file, b"bytes").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let meta = fs::symlink_metadata(&file).unwrap();
        assert!(offload_viable_for(&file, &meta, Some((0, &[0]))), "root front end can read any path");
    }

    /// The env-reading wrapper must agree with the pure probe. This is the one
    /// place that touches the process environment, and it is serialised behind
    /// a mutex shared with any other env-sensitive test in this module.
    #[test]
    fn the_environment_wrapper_matches_the_pure_probe() {
        let _serial = ENV_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous_uid = std::env::var("NAS_HTTP_OFFLOAD_UID").ok();
        let previous_gids = std::env::var("NAS_HTTP_OFFLOAD_GIDS").ok();
        unsafe {
            std::env::set_var("NAS_HTTP_OFFLOAD_UID", "65534");
            std::env::set_var("NAS_HTTP_OFFLOAD_GIDS", "65534");
        }
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let private = temp.path().join("private.bin");
        fs::write(&private, b"bytes").unwrap();
        fs::set_permissions(&private, fs::Permissions::from_mode(0o600)).unwrap();
        let public = temp.path().join("public.bin");
        fs::write(&public, b"bytes").unwrap();
        fs::set_permissions(&public, fs::Permissions::from_mode(0o644)).unwrap();
        let private_meta = fs::symlink_metadata(&private).unwrap();
        let public_meta = fs::symlink_metadata(&public).unwrap();
        let refused = offload_viable(&private, &private_meta);
        let allowed = offload_viable(&public, &public_meta);
        unsafe {
            match previous_uid {
                Some(value) => std::env::set_var("NAS_HTTP_OFFLOAD_UID", value),
                None => std::env::remove_var("NAS_HTTP_OFFLOAD_UID"),
            }
            match previous_gids {
                Some(value) => std::env::set_var("NAS_HTTP_OFFLOAD_GIDS", value),
                None => std::env::remove_var("NAS_HTTP_OFFLOAD_GIDS"),
            }
        }
        assert!(!refused, "wrapper must refuse the owner-only file");
        assert!(allowed, "wrapper must allow the world-readable file");
    }

    /// Serialises the few tests that must read or write the real process
    /// environment, since std::env is global to the whole test binary.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
}

#[cfg(test)]
mod quota_publish_race_tests {
    use super::*;
    fn io_failure(kind: std::io::ErrorKind) -> anyhow::Error {
        anyhow::Error::new(std::io::Error::from(kind)).context("quota-stat-failed")
    }
    #[test]
    fn old_single_pass_reproduces_atomic_publish_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let part = root.join(".upload.part");
        let final_path = root.join("payload.bin");
        fs::write(&part, b"1234567").unwrap();
        let error = checked_usage_tree_once(root, QuotaTree::Scope, &mut |path| {
            if path == part {
                fs::rename(&part, &final_path).unwrap();
            }
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "quota-stat-failed");
        assert!(quota_scan_disappeared(&error));
    }
    #[test]
    fn atomic_publish_restarts_without_losing_or_double_counting_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let part = root.join(".upload.part");
        let final_path = root.join("payload.bin");
        fs::write(&part, b"1234567").unwrap();
        fs::write(root.join("existing.bin"), b"123").unwrap();
        let mut renamed = false;
        let used = checked_usage_tree_observed(root, QuotaTree::Scope, |path| {
            if !renamed && path == part {
                fs::rename(&part, &final_path).unwrap();
                renamed = true;
            }
        })
        .unwrap();
        assert!(renamed);
        assert_eq!(used, 10);
        assert_eq!(checked_quota_usage(root).unwrap(), 10);
    }
    #[test]
    fn persistent_disappearance_fails_closed_after_three_attempts() {
        let mut calls = 0;
        let result = retry_quota_scan(|| {
            calls += 1;
            Err(io_failure(std::io::ErrorKind::NotFound))
        });
        assert!(result.is_err());
        assert_eq!(calls, 3);
    }
    #[test]
    fn permission_denied_is_not_retried_or_treated_as_zero() {
        let mut calls = 0;
        let result = retry_quota_scan(|| {
            calls += 1;
            Err(io_failure(std::io::ErrorKind::PermissionDenied))
        });
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }
    #[test]
    fn missing_root_is_not_a_transient_child() {
        let mut calls = 0;
        let result = retry_quota_scan(|| {
            calls += 1;
            Err(anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::NotFound))
                .context("quota-source-unavailable"))
        });
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }
    #[test]
    fn last_complete_scan_replaces_failed_attempt_not_accumulates() {
        let mut calls = 0;
        let used = retry_quota_scan(|| {
            calls += 1;
            if calls == 1 { Err(io_failure(std::io::ErrorKind::NotFound)) } else { Ok(41) }
        })
        .unwrap();
        assert_eq!(used, 41);
        assert_eq!(calls, 2);
    }
    #[test]
    fn absent_vault_is_zero_but_a_file_or_symlink_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        let config = Config::test(tmp.path());
        assert_eq!(checked_enforcement_vault_usage(&config, "owner").unwrap(), 0);
        fs::create_dir(tmp.path().join(".vaults")).unwrap();
        fs::write(tmp.path().join(".vaults/owner"), b"not a folder").unwrap();
        assert!(checked_enforcement_vault_usage(&config, "owner").is_err());
    }
}

#[cfg(test)]
mod usage_observation_tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Config, SessionUser, PathBuf) {
        let temporary = tempfile::tempdir().unwrap();
        let config = Config::test(temporary.path());
        db::initialize(&config).unwrap();
        db::open(&config.db).unwrap().execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES('u1','usage-user','user','x',1000,'active',0,0,1)",[]).unwrap();
        let user = crate::public_files::principal(&config, "u1", Some(0)).unwrap();
        let root = config.root.join("homes/u1");
        fs::create_dir_all(&root).unwrap();
        (temporary, config, user, root)
    }
    #[test]
    fn cold_display_is_unknown_then_uses_a_durable_observation_without_a_scan() {
        let (_temporary, config, user, root) = fixture();
        fs::write(root.join("file.bin"), vec![0; 25]).unwrap();
        let cold = storage_summary(&config, &user, "home").unwrap();
        assert!(cold["used"].is_null());
        assert_eq!(cold["usage_observation"]["state"], "unknown");
        assert_eq!(cold["upload_free_bytes"], 0);
        assert_eq!(process_usage_observations(&config, "usage", 4).unwrap(), 1);
        let warm = storage_summary(&config, &user, "home").unwrap();
        assert_eq!(warm["used"], 25);
        assert_eq!(warm["usage_observation"]["state"], "fresh");
        // An undelivered external event has explicit as-of semantics. Display
        // remains the last observation; admission still sees the fresh bytes.
        fs::write(root.join("file.bin"), vec![0; 75]).unwrap();
        assert_eq!(storage_summary(&config, &user, "home").unwrap()["used"], 25);
        assert_eq!(checked_enforcement_usage(&root).unwrap(), 75);
        catalog::mark_dirty(&config, "home:u1", "file.bin", "file.updated", None).unwrap();
        let stale = storage_summary(&config, &user, "home").unwrap();
        assert_eq!(stale["used"], 25);
        assert_eq!(stale["usage_observation"]["state"], "dirty");
        assert_eq!(process_usage_observations(&config, "usage", 4).unwrap(), 1);
        assert_eq!(storage_summary(&config, &user, "home").unwrap()["used"], 75);
    }
    #[test]
    fn observation_matches_retention_hidden_files_vault_and_reservation_policy() {
        let (_temporary, config, user, root) = fixture();
        for (directory, size) in
            [("visible", 11), (".hidden", 13), (".trash", 17), (".versions", 19), (".uploads", 1000)]
        {
            fs::create_dir_all(root.join(directory)).unwrap();
            fs::write(root.join(directory).join("data"), vec![0; size]).unwrap();
        }
        let vault = config.root.join(".vaults/u1");
        fs::create_dir_all(vault.join(".parts")).unwrap();
        fs::write(vault.join("entry"), vec![0; 23]).unwrap();
        fs::write(vault.join(".parts/staging"), vec![0; 1000]).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO quota_reservations(id,user_id,scope,bytes,created,expires) VALUES('pending','u1','home',29,1,0)",[]).unwrap();
        storage_summary(&config, &user, "home").unwrap();
        process_usage_observations(&config, "usage", 4).unwrap();
        let summary = storage_summary(&config, &user, "home").unwrap();
        assert_eq!(summary["used"], 83);
        assert_eq!(summary["reserved_bytes"], 29);
        assert_eq!(summary["upload_free_bytes"], 888);
        assert_eq!(checked_quota_usage(&root).unwrap() + checked_enforcement_vault_usage(&config, "u1").unwrap(), 83);
    }
    #[test]
    fn an_observed_new_commit_or_lost_lease_cannot_publish_a_stale_usage_total() {
        let (_temporary, config, user, root) = fixture();
        fs::write(root.join("file.bin"), b"before").unwrap();
        storage_summary(&config, &user, "home").unwrap();
        let job = crate::jobs::claim(&config, "quota.observe", "old", 300).unwrap().unwrap();
        let error = observe_usage(&config, "home:u1", "scope-v1", &job, "old", || {
            fs::write(root.join("file.bin"), b"after-longer")?;
            catalog::mark_dirty(&config, "home:u1", "file.bin", "file.updated", None)
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "quota-observation-changed");
        assert!(storage_summary(&config, &user, "home").unwrap()["used"].is_null());
        db::open(&config.db)
            .unwrap()
            .execute("UPDATE core_jobs SET lease_expires=0 WHERE id=?", params![job.id])
            .unwrap();
        assert_eq!(
            observe_usage(&config, "home:u1", "scope-v1", &job, "old", || Ok(())).unwrap_err().to_string(),
            "quota-observation-lease-lost"
        );
    }
    #[test]
    fn personal_zero_is_a_zero_byte_limit_and_shared_zero_is_unmetered() {
        let (_temporary, config, user, _root) = fixture();
        db::open(&config.db).unwrap().execute("UPDATE users SET quota_bytes=0 WHERE id='u1'", []).unwrap();
        let home = storage_summary(&config, &user, "home").unwrap();
        assert_eq!(home["quota_metered"], true);
        assert_eq!(home["total"], 0);
        fs::create_dir_all(config.root.join("shared")).unwrap();
        let shared = storage_summary(&config, &user, "shared").unwrap();
        assert_eq!(shared["quota_metered"], false);
        assert_eq!(shared["policy"], "shared-unmetered");
    }
}
