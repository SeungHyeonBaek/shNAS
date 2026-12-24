//! Scoped feeds keep the observed remote snapshot and its opaque cursor in one
//! durable checkpoint. Local baselines record completed work, never a later scan.
//! This module is also compiled by the portable official CLI.
use super::*;

const CHECKPOINT: &str = "checkpoint-v2.json";
const PENDING_FEED: &str = "feed-pending-v2.json";
const UPLOAD_STATE: &str = "upload-v2.json";
const MAX_PAGE_BYTES: usize = 4 * 1024 * 1024;
// Two valid 4096-byte paths can each double under JSON string escaping. Keep a
// normal page below the byte budget even when every event has both paths.
const MAX_PAGE_ITEMS: usize = 200;
const MAX_PAGES_PER_PASS: usize = 256;
const MAX_OBJECTS: usize = 200_000;
const DOWNLOAD_CHECKPOINT_BYTES: u64 = 4 * 1024 * 1024;

fn digest_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn valid_scope(scope: &str) -> bool {
    matches!(scope, "home" | "shared")
        || scope.strip_prefix("team:").is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 64
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
}
fn valid_cursor(cursor: &str) -> bool {
    let mut parts = cursor.split('.');
    parts.next() == Some("sc2")
        && parts.next().is_some_and(|p| {
            !p.is_empty() && p.len() <= 1900 && p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
        && parts
            .next()
            .is_some_and(|p| p.len() == 43 && p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
        && parts.next().is_none()
        && cursor.len() <= 2048
}
fn decimal(value: &Value, key: &str, minimum: i64) -> Result<i64> {
    let raw = value.get(key).and_then(Value::as_str).context("invalid sync v2 decimal integer")?;
    if raw.is_empty() || raw.len() > 20 || raw.starts_with('+') || raw.trim() != raw {
        bail!("invalid sync v2 decimal integer")
    }
    let digits = raw.strip_prefix('-').unwrap_or(raw);
    if digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || digits.len() > 1 && digits.starts_with('0')
        || raw == "-0"
    {
        bail!("invalid sync v2 decimal integer")
    }
    let parsed = raw.parse::<i64>().context("sync v2 integer overflow")?;
    if parsed < minimum {
        bail!("invalid sync v2 decimal integer")
    };
    Ok(parsed)
}
fn valid_file_id(scope: &str, id: &str) -> bool {
    if id.len() > 256 {
        return false;
    };
    let mut parts = id.split('.');
    if parts.next() != Some("sf2") {
        return false;
    }
    let Some(tag) = parts.next() else { return false };
    if tag.len() != 32 || !tag.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return false;
    }
    // Shared/team namespaces are derivable from scope. Home's account-specific
    // tag is additionally checked against the authenticated capabilities binding.
    if scope != "home" && tag != digest_hex(&Sha256::digest(scope.as_bytes())[..16]) {
        return false;
    }
    let Some(raw) = parts.next() else { return false };
    if parts.next().is_some() {
        return false;
    }
    let Ok(decoded) = B64URL.decode(raw) else { return false };
    !decoded.is_empty()
        && decoded.len() <= 64
        && decoded.iter().all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'-'))
        && B64URL.encode(decoded) == raw
}
pub(super) fn strict_path(raw: &str) -> Result<String> {
    let path = normalize_remote_path(raw)?;
    if path.is_empty()
        || path != raw
        || raw.len() > 4096
        || raw.chars().any(char::is_control)
        || client_state_path_collision(raw)
    {
        bail!("invalid sync v2 path")
    }
    Ok(path)
}
fn remote_object(value: &Value, scope: &str) -> Result<RemoteInfo> {
    if value["v"] != 2 || value["scope"].as_str() != Some(scope) {
        bail!("invalid sync v2 object scope")
    }
    let id = value["file_id"].as_str().filter(|id| valid_file_id(scope, id)).context("invalid sync v2 file id")?;
    let size = decimal(value, "size", 0)?;
    let modified = decimal(value, "mtime_ns", i64::MIN)?;
    decimal(value, "ctime_ns", i64::MIN)?;
    let revision = decimal(value, "revision", 1)?;
    let etag = value["etag"]
        .as_str()
        .filter(|s| {
            s.len() >= 2 && s.len() <= 256 && s.starts_with('"') && s.ends_with('"') && !s.chars().any(char::is_control)
        })
        .context("invalid sync v2 etag")?;
    Ok(RemoteInfo { size, modified, file_id: Some(id.into()), revision: Some(revision), etag: Some(etag.into()) })
}
fn validate_capabilities(value: &Value, scope: &str) -> Result<()> {
    let kind = if scope.starts_with("team:") { "team" } else { scope };
    if !valid_scope(scope)
        || value["v"] != 2
        || !value["feed_versions"].as_array().is_some_and(|v| v.iter().any(|n| n == 2))
        || !value["scopes"].as_array().is_some_and(|v| v.iter().any(|s| s.as_str() == Some(kind)))
        || value["integer_encoding"] != "decimal-string"
        || value["file_id"] != "namespace-qualified"
        || value["bootstrap"] != "fixed-checkpoint-with-lease"
        || value["maximum_page"].as_u64().is_none_or(|n| n == 0 || n > 1000)
    {
        bail!(
            "server does not support the required scoped sync v2 contract; no legacy listing or WebDAV fallback is allowed"
        )
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct LocalFingerprint {
    pub(super) size: i64,
    pub(super) mtime_ns: i64,
    pub(super) ctime_ns: Option<i64>,
    pub(super) device: Option<u64>,
    pub(super) inode: Option<u64>,
    pub(super) sha256: String,
}
fn fingerprint_meta(meta: &fs::Metadata) -> Result<LocalFingerprint> {
    if !meta.is_file() || meta.file_type().is_symlink() {
        bail!("sync local path is not a regular file")
    }
    let ns = match meta.modified()?.duration_since(UNIX_EPOCH) {
        Ok(value) => i64::try_from(value.as_nanos())?,
        Err(error) => i64::try_from(error.duration().as_nanos())?.checked_neg().context("invalid local mtime")?,
    };
    let mut value = LocalFingerprint {
        size: i64::try_from(meta.len())?,
        mtime_ns: ns,
        ctime_ns: None,
        device: None,
        inode: None,
        sha256: String::new(),
    };
    #[cfg(unix)]
    {
        value.ctime_ns = Some(
            meta.ctime()
                .checked_mul(1_000_000_000)
                .and_then(|v| v.checked_add(meta.ctime_nsec()))
                .context("invalid local ctime")?,
        );
        value.device = Some(meta.dev());
        value.inode = Some(meta.ino());
    }
    Ok(value)
}
fn same_metadata(a: &LocalFingerprint, b: &LocalFingerprint) -> bool {
    a.size == b.size
        && a.mtime_ns == b.mtime_ns
        && a.ctime_ns == b.ctime_ns
        && a.device == b.device
        && a.inode == b.inode
}
pub(super) fn same_content(a: &LocalFingerprint, b: &LocalFingerprint) -> bool {
    a.size == b.size && a.sha256 == b.sha256
}
pub(super) fn fingerprint(path: &Path, previous: Option<&LocalFingerprint>) -> Result<LocalFingerprint> {
    let mut current = fingerprint_meta(&fs::symlink_metadata(path)?)?;
    if let Some(previous) = previous.filter(|previous| {
        current.ctime_ns.is_some() && same_metadata(previous, &current) && previous.sha256.len() == 64
    }) {
        current.sha256 = previous.sha256.clone();
        return Ok(current);
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let mut file = options.open(path)?;
    if !same_metadata(&current, &fingerprint_meta(&file.metadata()?)?) {
        bail!("sync-local-file-changed")
    }
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 128 * 1024];
    let mut bytes = 0i64;
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        };
        bytes = bytes.checked_add(n as i64).context("local file too large")?;
        hash.update(&buffer[..n]);
    }
    if bytes != current.size
        || !same_metadata(&current, &fingerprint_meta(&file.metadata()?)?)
        || !same_metadata(&current, &fingerprint_meta(&fs::symlink_metadata(path)?)?)
    {
        bail!("sync-local-file-changed")
    }
    current.sha256 = digest_hex(&hash.finalize());
    Ok(current)
}
pub(super) fn local_target(root: &Path, relative: &str) -> Result<PathBuf> {
    let relative = strict_path(relative)?;
    let mut path = root.to_path_buf();
    for component in relative.split('/') {
        path.push(component);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => bail!("sync local path crosses a symlink"),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(path)
}
pub(super) fn ensure_local_parent(root: &Path, relative: &str) -> Result<PathBuf> {
    let destination = local_target(root, relative)?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    local_target(root, relative)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Baseline {
    local: Option<LocalFingerprint>,
    remote: Option<RemoteInfo>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    version: u8,
    generation: String,
    server: String,
    scope: String,
    remote_root: String,
    cursor: String,
    sequence: i64,
    remote: BTreeMap<String, RemoteInfo>,
    files: BTreeMap<String, Baseline>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingFeed {
    version: u8,
    base_generation: String,
    server: String,
    scope: String,
    remote_root: String,
    cursor: String,
    sequence: i64,
    bootstrap: bool,
    bootstrap_checkpoint: Option<i64>,
    remote: BTreeMap<String, RemoteInfo>,
}
fn load_checkpoint(path: &Path, server: &str, scope: &str, remote_root: &str) -> Result<Option<Checkpoint>> {
    let Some(bytes) = read_state(path, MAX_MANIFEST_BYTES)? else { return Ok(None) };
    let checkpoint: Checkpoint = serde_json::from_slice(&bytes).context("invalid scoped sync checkpoint")?;
    if checkpoint.version != 2
        || checkpoint.generation.is_empty()
        || checkpoint.server != server
        || checkpoint.scope != scope
        || checkpoint.remote_root != remote_root
        || !valid_cursor(&checkpoint.cursor)
        || checkpoint.sequence < 0
        || checkpoint.remote.len() > MAX_OBJECTS
        || checkpoint.files.len() > MAX_OBJECTS
    {
        bail!("scoped sync checkpoint identity mismatch")
    }
    for (path, info) in &checkpoint.remote {
        strict_path(path)?;
        validate_remote_info(info, scope)?;
    }
    for (path, record) in &checkpoint.files {
        strict_path(path)?;
        if let Some(info) = record.remote.as_ref() {
            validate_remote_info(info, scope)?;
        }
        if let Some(local) = record.local.as_ref() {
            if local.size < 0
                || local.sha256.len() != 64
                || !local.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                bail!("invalid scoped sync local baseline")
            }
        }
    }
    Ok(Some(checkpoint))
}
fn validate_remote_info(info: &RemoteInfo, scope: &str) -> Result<()> {
    if info.size < 0
        || info.revision.is_none_or(|n| n < 1)
        || info.file_id.as_deref().is_none_or(|id| !valid_file_id(scope, id))
        || info.etag.as_deref().is_none_or(|tag| {
            tag.len() > 256 || !tag.starts_with('"') || !tag.ends_with('"') || tag.chars().any(char::is_control)
        })
    {
        bail!("invalid scoped sync remote state")
    };
    Ok(())
}
fn save_json<T: Serialize>(path: &Path, value: &T, max: u64, prefix: &str) -> Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    write_state(path, &bytes, max, prefix)
}
fn clear_state(path: &Path, max: u64) -> Result<()> {
    if state_path_meta(path, max)?.is_some() {
        fs::remove_file(path)?;
        fsync_state_dir(path.parent().context("invalid sync state path")?)?;
    }
    Ok(())
}
fn load_pending(
    path: &Path,
    base_generation: &str,
    server: &str,
    scope: &str,
    remote_root: &str,
) -> Result<Option<PendingFeed>> {
    let Some(bytes) = read_state(path, MAX_MANIFEST_BYTES)? else { return Ok(None) };
    let pending: PendingFeed = serde_json::from_slice(&bytes).context("invalid scoped sync pending feed")?;
    if pending.version != 2 || pending.server != server || pending.scope != scope || pending.remote_root != remote_root
    {
        bail!("scoped sync pending identity mismatch")
    }
    if pending.base_generation != base_generation {
        clear_state(path, MAX_MANIFEST_BYTES)?;
        return Ok(None);
    }
    if !valid_cursor(&pending.cursor) || pending.sequence < 0 || pending.remote.len() > MAX_OBJECTS {
        bail!("invalid scoped sync pending cursor")
    }
    for (path, info) in &pending.remote {
        strict_path(path)?;
        validate_remote_info(info, scope)?;
    }
    Ok(Some(pending))
}

struct FeedPage {
    cursor: String,
    sequence: i64,
    has_more: bool,
    bootstrap: bool,
    checkpoint: i64,
    pending_observation: bool,
    items: Vec<SyncChange>,
}
fn parse_page(
    value: &Value,
    scope: &str,
    previous_sequence: i64,
    expected_bootstrap: bool,
    expected_checkpoint: Option<i64>,
) -> Result<FeedPage> {
    if value["v"] != 2 || value["scope"].as_str() != Some(scope) {
        bail!("invalid sync v2 feed scope")
    }
    let cursor = value["cursor"].as_str().filter(|s| valid_cursor(s)).context("invalid sync v2 cursor")?.to_owned();
    let checkpoint = decimal(value, "checkpoint", 0)?;
    let more = value["has_more"].as_bool().context("invalid sync v2 pagination")?;
    let bootstrap = value["bootstrap"].as_bool().context("invalid sync v2 bootstrap")?;
    let complete = value["bootstrap_complete"].as_bool().context("invalid sync v2 bootstrap")?;
    let pending_observation = value["pending_observation"].as_bool().context("invalid sync observation state")?;
    if bootstrap != expected_bootstrap
        || complete != (bootstrap && !more)
        || checkpoint < previous_sequence
        || bootstrap && expected_checkpoint.is_some_and(|n| n != checkpoint)
    {
        bail!("sync bootstrap checkpoint changed")
    }
    let source =
        value["items"].as_array().filter(|items| items.len() <= MAX_PAGE_ITEMS).context("invalid sync v2 items")?;
    let mut sequence = previous_sequence;
    let mut items = Vec::with_capacity(source.len());
    for raw in source {
        let info = remote_object(raw, scope)?;
        let seq = decimal(raw, "seq", 1)?;
        if seq <= sequence || seq > checkpoint {
            bail!("sync change sequence is not increasing")
        }
        sequence = seq;
        let kind = raw["kind"]
            .as_str()
            .filter(|kind| matches!(*kind, "create" | "update" | "rename" | "delete"))
            .context("invalid sync v2 change kind")?;
        let path = strict_path(raw["path"].as_str().context("invalid sync v2 path")?)?;
        let old_path = match raw.get("old_path") {
            Some(Value::Null) | None => None,
            Some(Value::String(path)) => Some(strict_path(path)?),
            _ => bail!("invalid sync v2 old path"),
        };
        if kind == "rename" && old_path.is_none() {
            bail!("invalid sync v2 rename")
        }
        items.push(SyncChange {
            file_id: info.file_id.unwrap(),
            kind: kind.into(),
            path,
            old_path,
            revision: info.revision.unwrap(),
            size: info.size,
            mtime_ns: info.modified,
            etag: info.etag.unwrap(),
        });
    }
    if more && items.is_empty() {
        bail!("sync cursor did not advance")
    }
    if !more {
        sequence = checkpoint
    }
    Ok(FeedPage { cursor, sequence, has_more: more, bootstrap, checkpoint, pending_observation, items })
}
fn apply_page(remote: &mut BTreeMap<String, RemoteInfo>, items: &[SyncChange], prefix: &str) -> Result<()> {
    apply_sync_changes(remote, items, prefix);
    if remote.len() > MAX_OBJECTS {
        bail!("scoped sync state capacity exceeded")
    }
    validate_remote_paths_for_client(remote)?;
    Ok(())
}

impl ShnasClient {
    fn check_namespace_id(&self, scope: &str, id: &str) -> Result<()> {
        if !valid_file_id(scope, id) {
            bail!("invalid scoped sync file id")
        }
        if let Some(binding) = self.sync_principal.as_ref() {
            binding.check_file_id(scope, id)?;
        } else if scope == "home" {
            bail!("home sync requires an authenticated namespace binding")
        }
        Ok(())
    }
    fn check_remote_namespace(&self, scope: &str, info: &RemoteInfo) -> Result<()> {
        validate_remote_info(info, scope)?;
        self.check_namespace_id(scope, info.file_id.as_deref().context("missing sync file id")?)
    }
    fn check_remote_map(&self, scope: &str, remote: &BTreeMap<String, RemoteInfo>) -> Result<()> {
        for info in remote.values() {
            self.check_remote_namespace(scope, info)?;
        }
        Ok(())
    }
    async fn v2_json(
        &mut self,
        method: Method,
        path: &str,
        payload: Option<&Value>,
        query: &[(&str, &str)],
    ) -> Result<Value> {
        let response = self.api_response(method, path, payload, query).await?;
        if response.content_length().is_some_and(|n| n > MAX_PAGE_BYTES as u64) {
            bail!("sync response too large")
        }
        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            if body.len().saturating_add(chunk.len()) > MAX_PAGE_BYTES {
                bail!("sync response too large")
            };
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body).context("invalid sync v2 JSON response")
    }
    async fn fetch_v2(
        &mut self,
        scope: &str,
        prefix: &str,
        checkpoint: Option<&Checkpoint>,
        pending_path: &Path,
        limit: usize,
    ) -> Result<PendingFeed> {
        if !(1..=MAX_PAGE_ITEMS).contains(&limit) {
            bail!("invalid sync page limit")
        }
        let limit_text = limit.to_string();
        let generation = checkpoint.map(|c| c.generation.as_str()).unwrap_or("");
        let initial = || PendingFeed {
            version: 2,
            base_generation: generation.into(),
            server: self.base.clone(),
            scope: scope.into(),
            remote_root: prefix.into(),
            cursor: checkpoint.map(|c| c.cursor.clone()).unwrap_or_default(),
            sequence: checkpoint.map(|c| c.sequence).unwrap_or(0),
            bootstrap: checkpoint.is_none(),
            bootstrap_checkpoint: None,
            remote: checkpoint.map(|c| c.remote.clone()).unwrap_or_default(),
        };
        let mut pending = load_pending(pending_path, generation, &self.base, scope, prefix)?.unwrap_or_else(initial);
        self.check_remote_map(scope, &pending.remote)?;
        let mut restarted = false;
        for _ in 0..MAX_PAGES_PER_PASS {
            let query = [
                ("v", "2"),
                ("scope", scope),
                ("path", prefix),
                ("cursor", pending.cursor.as_str()),
                ("limit", limit_text.as_str()),
            ];
            let value = match self.v2_json(Method::GET, "/api/v2/sync/changes", None, &query).await {
                Ok(value) => value,
                Err(error) if api_code(&error) == Some("sync-resync-required") && !restarted => {
                    clear_state(pending_path, MAX_MANIFEST_BYTES)?;
                    pending = PendingFeed {
                        version: 2,
                        base_generation: generation.into(),
                        server: self.base.clone(),
                        scope: scope.into(),
                        remote_root: prefix.into(),
                        cursor: String::new(),
                        sequence: 0,
                        bootstrap: true,
                        bootstrap_checkpoint: None,
                        remote: BTreeMap::new(),
                    };
                    restarted = true;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let page = parse_page(&value, scope, pending.sequence, pending.bootstrap, pending.bootstrap_checkpoint)?;
            for item in &page.items {
                self.check_namespace_id(scope, &item.file_id)?;
            }
            if page.items.len() > limit {
                bail!("sync server exceeded the requested page limit")
            }
            if page.has_more && page.cursor == pending.cursor {
                bail!("sync cursor did not advance")
            }
            apply_page(&mut pending.remote, &page.items, prefix)?;
            pending.cursor = page.cursor;
            pending.sequence = page.sequence;
            pending.bootstrap = page.bootstrap && page.has_more;
            pending.bootstrap_checkpoint = if pending.bootstrap { Some(page.checkpoint) } else { None };
            save_json(pending_path, &pending, MAX_MANIFEST_BYTES, ".feed.")?;
            if !page.has_more {
                if page.pending_observation {
                    return Err(ApiError {
                        status: 503,
                        code: "sync-catalog-building".into(),
                        message: "remote catalog observations are still pending; checkpoint retained".into(),
                    }
                    .into());
                }
                return Ok(pending);
            }
        }
        Err(ApiError {
            status: 503,
            code: "sync-feed-page-budget".into(),
            message: "feed page budget reached; durable progress will resume".into(),
        }
        .into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn cursor(label: &str) -> String {
        format!("sc2.{}.{}", B64URL.encode(label), "a".repeat(43))
    }
    fn qualified(scope: &str, id: &str) -> String {
        let namespace = if scope == "home" { "home:test-user" } else { scope };
        format!("sf2.{}.{}", digest_hex(&Sha256::digest(namespace.as_bytes())[..16]), B64URL.encode(id))
    }
    fn object(scope: &str, path: &str, seq: i64, revision: i64, size: i64) -> Value {
        json!({"v":2,"scope":scope,"seq":seq.to_string(),"file_id":qualified(scope,"stable_file"),"kind":"update","path":path,"old_path":null,"revision":revision.to_string(),"size":size.to_string(),"mtime_ns":"1000000000","ctime_ns":"2000000000","etag":format!("\"r{revision}\""),"deleted":false})
    }
    fn page(scope: &str, label: &str, checkpoint: i64, bootstrap: bool, more: bool, items: Vec<Value>) -> Value {
        json!({"v":2,"scope":scope,"cursor":cursor(label),"checkpoint":checkpoint.to_string(),"bootstrap":bootstrap,"bootstrap_complete":bootstrap&&!more,"has_more":more,"pending_observation":false,"items":items})
    }
    fn capabilities() -> Value {
        json!({"v":2,"feed_versions":[1,2],"scopes":["home","shared","team"],"integer_encoding":"decimal-string","file_id":"namespace-qualified","bootstrap":"fixed-checkpoint-with-lease","maximum_page":1000,"principal_id":"a".repeat(64),"home_namespace_tag":digest_hex(&Sha256::digest(b"home:test-user")[..16])})
    }
    fn feed_url(scope: &str, position: &str) -> String {
        let mut url = Url::parse("http://localhost/api/v2/sync/changes").unwrap();
        url.query_pairs_mut().extend_pairs([
            ("v", "2"),
            ("scope", scope),
            ("path", ""),
            ("cursor", position),
            ("limit", "200"),
        ]);
        format!("{}?{}", url.path(), url.query().unwrap())
    }
    fn download_url(scope: &str, revision: i64) -> String {
        let mut url =
            Url::parse(&format!("http://localhost/api/v2/sync/download/{}", qualified(scope, "stable_file"))).unwrap();
        url.query_pairs_mut().extend_pairs([
            ("v", "2"),
            ("scope", scope),
            ("expected_revision", revision.to_string().as_str()),
        ]);
        format!("{}?{}", url.path(), url.query().unwrap())
    }
    struct Step {
        method: &'static str,
        target: String,
        status: u16,
        headers: Vec<(&'static str, String)>,
        body: Vec<u8>,
        request_body: Option<Value>,
        request_headers: Vec<(&'static str, String)>,
        before_response: Option<Box<dyn FnOnce() + Send>>,
    }
    impl Step {
        fn json(method: &'static str, target: impl Into<String>, value: Value) -> Self {
            Self {
                method,
                target: target.into(),
                status: 200,
                headers: vec![("Content-Type", "application/json".into())],
                body: serde_json::to_vec(&value).unwrap(),
                request_body: None,
                request_headers: vec![],
                before_response: None,
            }
        }
        fn bytes(target: String, revision: i64, body: &[u8]) -> Self {
            Self {
                method: "GET",
                target,
                status: 200,
                headers: vec![("ETag", format!("\"r{revision}\""))],
                body: body.into(),
                request_body: None,
                request_headers: vec![],
                before_response: None,
            }
        }
        fn head(scope: &str, revision: i64, size: usize) -> Self {
            let mut step = Self::bytes(download_url(scope, revision), revision, &vec![0; size]);
            step.method = "HEAD";
            step.request_headers.push(("if-match", format!("\"r{revision}\"")));
            step
        }
    }
    fn mock(steps: Vec<Step>) -> (String, std::thread::JoinHandle<Vec<(String, Vec<u8>)>>) {
        mock_with_bearer(steps, "Bearer st2.test_token_id.test_token_secret")
    }
    fn mock_with_bearer(
        steps: Vec<Step>,
        expected_bearer: &'static str,
    ) -> (String, std::thread::JoinHandle<Vec<(String, Vec<u8>)>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            let mut recorded = Vec::new();
            for step in steps {
                let deadline = Instant::now() + Duration::from_secs(10);
                let mut connection = loop {
                    match listener.accept() {
                        Ok((connection, _)) => break connection,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "missing {} {}", step.method, step.target);
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        Err(error) => panic!("{error}"),
                    }
                };
                connection.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                connection.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut request = Vec::new();
                let mut buffer = [0u8; 4096];
                let header_end = loop {
                    let n = connection.read(&mut buffer).unwrap();
                    assert!(n > 0, "empty request");
                    request.extend_from_slice(&buffer[..n]);
                    assert!(request.len() < 64 * 1024);
                    if let Some(index) = request.windows(4).position(|b| b == b"\r\n\r\n") {
                        break index + 4;
                    }
                };
                let headers = String::from_utf8(request[..header_end].to_vec()).unwrap();
                let mut lines = headers.split("\r\n");
                assert_eq!(lines.next().unwrap(), format!("{} {} HTTP/1.1", step.method, step.target));
                let headers_map = lines
                    .filter_map(|line| line.split_once(':'))
                    .map(|(key, value)| (key.to_ascii_lowercase(), value.trim().to_owned()))
                    .collect::<BTreeMap<_, _>>();
                assert_eq!(headers_map.get("authorization").map(String::as_str), Some(expected_bearer));
                for (key, value) in step.request_headers {
                    assert_eq!(headers_map.get(key).map(String::as_str), Some(value.as_str()));
                }
                let length = headers_map.get("content-length").map(|s| s.parse::<usize>().unwrap()).unwrap_or(0);
                assert!(length < 8 * 1024 * 1024);
                while request.len() < header_end + length {
                    let n = connection.read(&mut buffer).unwrap();
                    assert!(n > 0);
                    request.extend_from_slice(&buffer[..n]);
                }
                let body = request[header_end..header_end + length].to_vec();
                if let Some(expected) = step.request_body {
                    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), expected);
                }
                if let Some(before) = step.before_response {
                    before();
                }
                recorded.push((step.target, body));
                if step.status == 0 {
                    continue;
                } // The server committed POST but its ACK was lost.
                let mut response = format!(
                    "HTTP/1.1 {} Test\r\nContent-Length: {}\r\nConnection: close\r\n",
                    step.status,
                    step.body.len()
                );
                for (key, value) in step.headers {
                    response.push_str(&format!("{key}: {value}\r\n"));
                }
                response.push_str("\r\n");
                connection.write_all(response.as_bytes()).unwrap();
                if step.method != "HEAD" {
                    connection.write_all(&step.body).unwrap();
                }
                connection.flush().unwrap();
            }
            recorded
        });
        (url, thread)
    }
    fn client(base: &str, state_dir: &Path) -> ShnasClient {
        let mut client = ShnasClient::new(
            base,
            String::new(),
            String::new(),
            Some("st2.test_token_id.test_token_secret".into()),
            false,
            0,
        )
        .unwrap();
        client.bind_pair_upload_state("test-pair", state_dir.join(UPLOAD_STATE_NAME));
        client
    }

    #[tokio::test]
    async fn legacy_home_credentials_use_v2_without_trusting_same_size_v1_baselines() {
        let root = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(root.path()).unwrap();
        let local = root.path().join("a");
        fs::write(&local, b"LOCL").unwrap();
        let legacy = BTreeMap::from([(
            "a".to_owned(),
            FileRecord {
                local_size: Some(4),
                local_mtime_ns: Some(local_state(&local).unwrap().mtime_ns),
                remote_size: Some(4),
                remote_modified: Some(1_000_000_000),
                remote_file_id: Some("stable_file".into()),
                remote_revision: Some(1),
                remote_etag: Some("\"r1\"".into()),
            },
        )]);
        save_manifest(&state.join(MANIFEST_NAME), &legacy).unwrap();
        let old_manifest = fs::read(state.join(MANIFEST_NAME)).unwrap();
        let mut changed_capabilities = capabilities();
        changed_capabilities["principal_id"] = json!("c".repeat(64));
        let (base, thread) = mock_with_bearer(
            vec![
                Step::json("GET", "/api/v2/sync/capabilities", capabilities()),
                Step::json(
                    "GET",
                    feed_url("home", ""),
                    page("home", "home-first", 1, true, false, vec![object("home", "a", 1, 1, 4)]),
                ),
                Step::bytes(download_url("home", 1), 1, b"RMTE"),
                Step::head("home", 1, 4),
                Step::json("GET", "/api/v2/sync/capabilities", changed_capabilities),
            ],
            "Bearer st1.test_token_id.test_token_secret",
        );
        save_cursor(&state.join(CURSOR_NAME), &base, "home", "", 17).unwrap();
        let old_cursor = fs::read(state.join(CURSOR_NAME)).unwrap();
        let mut client = client(&base, &state);
        client.bearer_token = Some("st1.test_token_id.test_token_secret".into());
        run_sync(&mut client, root.path(), "home", "two-way", Deletion::Careful, false, "", &[], &[]).await.unwrap();
        assert_eq!(fs::read(&local).unwrap(), b"RMTE");
        let conflicts = local_files(root.path())
            .unwrap()
            .into_iter()
            .filter(|(name, _)| name.contains(".conflict-"))
            .collect::<Vec<_>>();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(fs::read(&conflicts[0].1).unwrap(), b"LOCL");
        assert_eq!(fs::read(state.join(MANIFEST_NAME)).unwrap(), old_manifest);
        assert_eq!(fs::read(state.join(CURSOR_NAME)).unwrap(), old_cursor);
        let checkpoint = fs::read(state.join(CHECKPOINT)).unwrap();
        let current = load_checkpoint(&state.join(CHECKPOINT), &base, "home", "").unwrap().unwrap();
        assert_eq!(current.cursor, cursor("home-first"));
        assert_eq!(
            current.files["a"].remote.as_ref().unwrap().file_id.as_deref(),
            Some(qualified("home", "stable_file").as_str())
        );
        let error = run_sync(&mut client, root.path(), "home", "two-way", Deletion::Careful, false, "", &[], &[])
            .await
            .unwrap_err();
        assert!(error.to_string().contains("account or namespace changed"));
        assert_eq!(fs::read(state.join(CHECKPOINT)).unwrap(), checkpoint);
        assert_eq!(fs::read(&local).unwrap(), b"RMTE");
        assert_eq!(thread.join().unwrap().len(), 5);
    }

    #[test]
    fn a_few_deletions_are_normal_and_most_of_the_folder_is_not() {
        for (deletions, pairs, stops) in [
            (0, 0, false),
            (2, 2, false),
            (3, 3, true),
            (9, 10, false),
            (10, 20, false),
            (11, 20, true),
            (400, 1000, false),
            (501, 1000, true),
        ] {
            assert_eq!(mass_deletion(deletions, pairs), stops, "{deletions} of {pairs}");
        }
    }

    #[tokio::test]
    async fn an_emptied_folder_does_not_empty_the_server_until_that_is_asked_for() {
        let root = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(root.path()).unwrap();
        let names = ["a", "b", "c"];
        let as_file =
            |text: String, name: &str| text.replace(&qualified("home", "stable_file"), &qualified("home", name));
        let items = [("a", 1), ("b", 2), ("c", 3)].map(|(name, seq)| {
            serde_json::from_str::<Value>(&as_file(object("home", name, seq, 1, 4).to_string(), name)).unwrap()
        });
        let look = |position: &str, items: Vec<Value>| {
            [
                Step::json("GET", "/api/v2/sync/capabilities", capabilities()),
                Step::json(
                    "GET",
                    feed_url("home", position),
                    page("home", "same", 3, position.is_empty(), false, items),
                ),
            ]
        };
        let mut steps = Vec::from(look("", items.to_vec()));
        for name in names {
            let url = as_file(download_url("home", 1), name);
            let mut head = Step::head("home", 1, 4);
            head.target = url.clone();
            steps.extend([Step::bytes(url, 1, b"text"), head]);
        }
        steps.extend(look(&cursor("same"), vec![]));
        steps.extend(look(&cursor("same"), vec![]));
        let (base, thread) = mock(steps);
        let mut client = client(&base, &state);
        run_sync(&mut client, root.path(), "home", "two-way", Deletion::Careful, false, "", &[], &[]).await.unwrap();
        for name in names {
            assert_eq!(fs::read(root.path().join(name)).unwrap(), b"text");
            fs::remove_file(root.path().join(name)).unwrap();
        }
        let checkpoint = fs::read(state.join(CHECKPOINT)).unwrap();
        // A look at it lists them; a real run stops before the first one.
        run_sync(&mut client, root.path(), "home", "two-way", Deletion::Careful, true, "", &[], &[]).await.unwrap();
        let error = run_sync(&mut client, root.path(), "home", "two-way", Deletion::Careful, false, "", &[], &[])
            .await
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("sync-mass-deletion: 3 of 3"), "{error}");
        assert_eq!(fs::read(state.join(CHECKPOINT)).unwrap(), checkpoint);
        assert_eq!(thread.join().unwrap().len(), 12);
    }

    #[tokio::test]
    async fn another_home_namespace_is_rejected_before_feed_progress_or_user_mutation() {
        let root = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(root.path()).unwrap();
        fs::write(root.path().join("a"), b"KEEP").unwrap();
        let mut foreign = object("home", "a", 1, 1, 4);
        foreign["file_id"] = json!(qualified("team:other", "stable_file"));
        let (base, thread) = mock(vec![
            Step::json("GET", "/api/v2/sync/capabilities", capabilities()),
            Step::json("GET", feed_url("home", ""), page("home", "foreign", 1, true, false, vec![foreign])),
        ]);
        let mut client = client(&base, &state);
        assert!(
            run_sync(&mut client, root.path(), "home", "pull", Deletion::Careful, false, "", &[], &[])
                .await
                .unwrap_err()
                .to_string()
                .contains("another authenticated namespace")
        );
        assert_eq!(fs::read(root.path().join("a")).unwrap(), b"KEEP");
        assert!(!state.join(CHECKPOINT).exists());
        assert!(!state.join(PENDING_FEED).exists());
        assert_eq!(thread.join().unwrap().len(), 2);
    }

    #[test]
    fn decimal_contract_is_lossless_and_rejects_numeric_or_noncanonical_json() {
        assert_eq!(decimal(&json!({"revision":"9007199254740993"}), "revision", 1).unwrap(), 9_007_199_254_740_993);
        assert_eq!(decimal(&json!({"revision":i64::MAX.to_string()}), "revision", 1).unwrap(), i64::MAX);
        assert_eq!(decimal(&json!({"mtime_ns":i64::MIN.to_string()}), "mtime_ns", i64::MIN).unwrap(), i64::MIN);
        for invalid in [
            json!(9_007_199_254_740_993i64),
            json!("9223372036854775808"),
            json!("01"),
            json!("-0"),
            json!("+1"),
            json!(" 1"),
            json!("1.0"),
            json!("1e3"),
        ] {
            assert!(decimal(&json!({"n":invalid}), "n", 0).is_err());
        }
    }
    #[test]
    fn namespace_qualified_ids_cannot_cross_shared_or_team_boundaries() {
        let id = qualified("team:alpha", "stable_file");
        assert!(valid_file_id("team:alpha", &id));
        assert!(!valid_file_id("shared", &id));
        assert!(!valid_file_id("team:beta", &id));
        for bad in [
            format!("{id}.extra"),
            id.replace("sf2.", "sf1."),
            format!("sf2.{}.Li4", digest_hex(&Sha256::digest(b"team:alpha")[..16])),
        ] {
            assert!(!valid_file_id("team:alpha", &bad));
        }
    }
    #[test]
    fn feed_rejects_changed_bootstrap_checkpoint_nonmonotonic_sequence_and_scope() {
        let first = page("shared", "first", 4, true, true, vec![object("shared", "a", 2, 2, 1)]);
        assert!(parse_page(&first, "shared", 0, true, None).is_ok());
        assert!(parse_page(&first, "shared", 0, true, Some(3)).is_err());
        assert!(parse_page(&first, "shared", 2, true, None).is_err());
        assert!(parse_page(&first, "team:a", 0, true, None).is_err());
        let duplicate = page(
            "shared",
            "duplicate",
            4,
            true,
            false,
            vec![object("shared", "a", 2, 2, 1), object("shared", "b", 2, 2, 1)],
        );
        assert!(parse_page(&duplicate, "shared", 0, true, None).is_err());
        let mut wrong = first.clone();
        wrong["checkpoint"] = json!(4);
        assert!(parse_page(&wrong, "shared", 0, true, None).is_err());
    }
    #[test]
    fn maximum_length_escaped_rename_paths_fit_the_requested_page_budget() {
        let path = format!("{}{}", format!("{}/", "\"".repeat(254)).repeat(16), "\"".repeat(15));
        assert_eq!(path.len(), 4095);
        strict_path(&path).unwrap();
        let items = (1..=MAX_PAGE_ITEMS)
            .map(|index| {
                let mut item = object("shared", &path, index as i64, index as i64, 0);
                item["kind"] = json!("rename");
                item["old_path"] = json!(path);
                item
            })
            .collect::<Vec<_>>();
        let value = page("shared", "long-paths", MAX_PAGE_ITEMS as i64, true, false, items);
        assert!(serde_json::to_vec(&value).unwrap().len() < MAX_PAGE_BYTES);
        assert_eq!(parse_page(&value, "shared", 0, true, None).unwrap().items.len(), MAX_PAGE_ITEMS);
    }
    #[tokio::test]
    async fn feed_request_respects_a_smaller_advertised_page_limit() {
        let directory = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(directory.path()).unwrap();
        let mut supported = capabilities();
        supported["maximum_page"] = json!(5);
        let (base, thread) = mock(vec![
            Step::json("GET", "/api/v2/sync/capabilities", supported),
            Step::json(
                "GET",
                feed_url("shared", "").replace("limit=200", "limit=5"),
                page("shared", "empty", 0, true, false, vec![]),
            ),
        ]);
        let mut client = client(&base, &state);
        run(&mut client, directory.path(), "shared", "pull", Deletion::Never, false, "", &[], &[]).await.unwrap();
        assert_eq!(thread.join().unwrap().len(), 2);
        assert!(state.join(CHECKPOINT).is_file());
    }
    #[cfg(unix)]
    #[test]
    fn restored_mtime_same_size_edit_changes_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        fs::write(&path, b"same").unwrap();
        let old = fingerprint(&path, None).unwrap();
        let mtime = fs::metadata(&path).unwrap().modified().unwrap();
        fs::write(&path, b"edit").unwrap();
        File::options().write(true).open(&path).unwrap().set_times(FileTimes::new().set_modified(mtime)).unwrap();
        let new = fingerprint(&path, Some(&old)).unwrap();
        assert_eq!(old.size, new.size);
        assert_eq!(old.mtime_ns, new.mtime_ns);
        assert_ne!(old.sha256, new.sha256);
        assert!(!same_content(&old, &new));
    }
    #[cfg(unix)]
    #[test]
    fn local_paths_reject_symlink_ancestors_and_reserved_state() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), dir.path().join("alias")).unwrap();
        assert!(local_target(dir.path(), "alias/file").is_err());
        assert!(local_target(dir.path(), "../escape").is_err());
        assert!(local_target(dir.path(), ".shnas-sync-state/checkpoint-v2.json").is_err());
        assert!(local_target(dir.path(), "folder/.ordinary").is_ok());
    }
    #[test]
    fn pending_generation_cannot_overwrite_a_new_authoritative_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(dir.path()).unwrap();
        let path = state.join(PENDING_FEED);
        let pending = PendingFeed {
            version: 2,
            base_generation: "old".into(),
            server: "https://nas".into(),
            scope: "shared".into(),
            remote_root: String::new(),
            cursor: cursor("old"),
            sequence: 1,
            bootstrap: false,
            bootstrap_checkpoint: None,
            remote: BTreeMap::new(),
        };
        save_json(&path, &pending, MAX_MANIFEST_BYTES, ".feed.").unwrap();
        assert!(load_pending(&path, "new", "https://nas", "shared", "").unwrap().is_none());
        assert!(!path.exists());
    }
    #[tokio::test]
    async fn unsupported_scoped_capabilities_do_not_fall_back_to_list_or_webdav() {
        let dir = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(dir.path()).unwrap();
        fs::write(dir.path().join("local"), b"preserved").unwrap();
        let (base, thread) = mock(vec![Step::json("GET", "/api/v2/sync/capabilities", json!({"v":1}))]);
        let mut client = client(&base, &state);
        assert!(
            run(&mut client, dir.path(), "shared", "two-way", Deletion::Careful, false, "", &[], &[])
                .await
                .unwrap_err()
                .to_string()
                .contains("no legacy")
        );
        assert_eq!(thread.join().unwrap().len(), 1);
        assert_eq!(fs::read(dir.path().join("local")).unwrap(), b"preserved");
        assert!(!state.join(CHECKPOINT).exists());
    }
    #[tokio::test]
    async fn expired_partial_bootstrap_restarts_without_replacing_last_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(dir.path()).unwrap();
        let error = json!({"error":{"code":"sync-resync-required"}});
        let mut expired1 = Step::json("GET", feed_url("shared", &cursor("old")), error.clone());
        expired1.status = 409;
        let mut expired2 = Step::json("GET", feed_url("shared", &cursor("partial")), error.clone());
        expired2.status = 409;
        let mut expired3 = Step::json("GET", feed_url("shared", &cursor("partial")), error);
        expired3.status = 409;
        let (base, thread) = mock(vec![
            expired1,
            Step::json(
                "GET",
                feed_url("shared", ""),
                page("shared", "partial", 3, true, true, vec![object("shared", "partial", 2, 2, 1)]),
            ),
            expired2,
            expired3,
            Step::json(
                "GET",
                feed_url("shared", ""),
                page("shared", "complete", 4, true, false, vec![object("shared", "new", 4, 4, 1)]),
            ),
        ]);
        let checkpoint = Checkpoint {
            version: 2,
            generation: "committed".into(),
            server: base.clone(),
            scope: "shared".into(),
            remote_root: String::new(),
            cursor: cursor("old"),
            sequence: 1,
            remote: BTreeMap::from([(
                "old".into(),
                remote_object(&object("shared", "old", 1, 1, 1), "shared").unwrap(),
            )]),
            files: BTreeMap::new(),
        };
        save_json(&state.join(CHECKPOINT), &checkpoint, MAX_MANIFEST_BYTES, ".checkpoint.").unwrap();
        let original = fs::read(state.join(CHECKPOINT)).unwrap();
        let mut client = client(&base, &state);
        assert!(
            client.fetch_v2("shared", "", Some(&checkpoint), &state.join(PENDING_FEED), MAX_PAGE_ITEMS).await.is_err()
        );
        assert_eq!(fs::read(state.join(CHECKPOINT)).unwrap(), original);
        let fetched =
            client.fetch_v2("shared", "", Some(&checkpoint), &state.join(PENDING_FEED), MAX_PAGE_ITEMS).await.unwrap();
        assert_eq!(fetched.remote.keys().cloned().collect::<Vec<_>>(), vec!["new"]);
        assert_eq!(fs::read(state.join(CHECKPOINT)).unwrap(), original);
        assert_eq!(thread.join().unwrap().len(), 5);
    }
    #[tokio::test]
    async fn range_resume_truncates_uncommitted_tail_and_binds_scope_revision_etag() {
        let dir = tempfile::tempdir().unwrap();
        let state_dir = ensure_state_dir(dir.path()).unwrap();
        let info = remote_object(&object("shared", "a", 1, 1, 8), "shared").unwrap();
        let mut response = Step::bytes(download_url("shared", 1), 1, b"DATA");
        response.status = 206;
        response.headers.push(("Content-Range", "bytes 4-7/8".into()));
        response.request_headers =
            vec![("range", "bytes=4-".into()), ("if-match", "\"r1\"".into()), ("if-range", "\"r1\"".into())];
        let (base, thread) = mock(vec![response, Step::head("shared", 1, 8)]);
        let key = download_state_key(&base, "shared", "a", &info).unwrap();
        let partial = state_dir.join(format!("download-{key}.part"));
        fs::write(&partial, b"goodJUNK").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&partial, fs::Permissions::from_mode(0o600)).unwrap();
        let resume = DownloadResume {
            version: 2,
            server: base.clone(),
            scope: "shared".into(),
            relative: "a".into(),
            file_id: info.file_id.clone().unwrap(),
            revision: 1,
            size: 8,
            etag: "\"r1\"".into(),
            committed: 4,
            sha256: digest_hex(&Sha256::digest(b"good")),
            ready: false,
            expected_local: None,
            preserve: false,
            download_inode: None,
        };
        save_json(&state_dir.join(format!("download-{key}.json")), &resume, MAX_UPLOAD_STATE_BYTES, ".download.")
            .unwrap();
        let mut client = client(&base, &state_dir);
        let result = client.download_v2("shared", &info, dir.path(), "a", None, false, &state_dir).await.unwrap();
        assert_eq!(fs::read(dir.path().join("a")).unwrap(), b"goodDATA");
        assert_eq!(result.sha256, digest_hex(&Sha256::digest(b"goodDATA")));
        assert!(!partial.exists());
        assert_eq!(thread.join().unwrap().len(), 2);
    }
    #[tokio::test]
    async fn applied_cursor_never_consumes_a_later_remote_revision() {
        let dir = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(dir.path()).unwrap();
        let steps = vec![
            Step::json("GET", "/api/v2/sync/capabilities", capabilities()),
            Step::json(
                "GET",
                feed_url("shared", ""),
                page("shared", "first", 1, true, false, vec![object("shared", "a", 1, 1, 1)]),
            ),
            Step::bytes(download_url("shared", 1), 1, b"A"),
            Step::head("shared", 1, 1),
            Step::json("GET", "/api/v2/sync/capabilities", capabilities()),
            Step::json(
                "GET",
                feed_url("shared", &cursor("first")),
                page("shared", "second", 2, false, false, vec![object("shared", "a", 2, 2, 1)]),
            ),
            Step::bytes(download_url("shared", 2), 2, b"B"),
            Step::head("shared", 2, 1),
        ];
        let (base, thread) = mock(steps);
        let mut client = client(&base, &state);
        run(&mut client, dir.path(), "shared", "two-way", Deletion::Careful, false, "", &[], &[]).await.unwrap();
        let first = load_checkpoint(&state.join(CHECKPOINT), &base, "shared", "").unwrap().unwrap();
        assert_eq!(first.cursor, cursor("first"));
        assert_eq!(first.remote["a"].revision, Some(1));
        assert_eq!(first.files["a"].local.as_ref().unwrap().sha256, digest_hex(&Sha256::digest(b"A")));
        run(&mut client, dir.path(), "shared", "two-way", Deletion::Careful, false, "", &[], &[]).await.unwrap();
        let second = load_checkpoint(&state.join(CHECKPOINT), &base, "shared", "").unwrap().unwrap();
        assert_eq!(second.cursor, cursor("second"));
        assert_eq!(second.remote["a"].revision, Some(2));
        assert_eq!(fs::read(dir.path().join("a")).unwrap(), b"B");
        assert_eq!(thread.join().unwrap().len(), 8);
    }
    #[tokio::test]
    async fn remote_change_during_get_fails_final_probe_without_local_publication() {
        let dir = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(dir.path()).unwrap();
        let destination = dir.path().join("a");
        fs::write(&destination, b"KEEP").unwrap();
        let local = fingerprint(&destination, None).unwrap();
        let info = remote_object(&object("shared", "a", 1, 1, 4), "shared").unwrap();
        let mut failure =
            Step::json("HEAD", download_url("shared", 1), json!({"error":{"code":"sync-revision-conflict"}}));
        failure.status = 409;
        let (base, thread) = mock(vec![Step::bytes(download_url("shared", 1), 1, b"MIX!"), failure]);
        let mut client = client(&base, &state);
        let error =
            client.download_v2("shared", &info, dir.path(), "a", Some(&local), false, &state).await.unwrap_err();
        assert_eq!(api_status(&error), Some(409));
        assert_eq!(api_code(&error), Some("sync-revision-conflict"));
        assert!(retryable_error(&error));
        assert_eq!(fs::read(&destination).unwrap(), b"KEEP");
        assert!(!state.join(CHECKPOINT).exists());
        let key = download_state_key(&base, "shared", "a", &info).unwrap();
        let saved: DownloadResume =
            serde_json::from_slice(&fs::read(state.join(format!("download-{key}.json"))).unwrap()).unwrap();
        assert!(!saved.ready);
        assert_eq!(saved.committed, 4);
        assert_eq!(thread.join().unwrap().len(), 2);
    }
    #[tokio::test]
    async fn local_edit_during_get_is_preserved_from_actual_displaced_inode() {
        let dir = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(dir.path()).unwrap();
        let destination = dir.path().join("a");
        fs::write(&destination, b"OLD").unwrap();
        let local = fingerprint(&destination, None).unwrap();
        let info = remote_object(&object("shared", "a", 1, 1, 3), "shared").unwrap();
        let mut get = Step::bytes(download_url("shared", 1), 1, b"NEW");
        let changed = destination.clone();
        get.before_response = Some(Box::new(move || fs::write(changed, b"EDIT").unwrap()));
        let (base, thread) = mock(vec![get, Step::head("shared", 1, 3)]);
        let mut client = client(&base, &state);
        client.download_v2("shared", &info, dir.path(), "a", Some(&local), false, &state).await.unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"NEW");
        let conflicts = local_files(dir.path())
            .unwrap()
            .into_iter()
            .filter(|(name, _)| name.contains(".conflict-"))
            .collect::<Vec<_>>();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(fs::read(&conflicts[0].1).unwrap(), b"EDIT");
        assert_eq!(thread.join().unwrap().len(), 2);
    }
    #[tokio::test]
    async fn download_retains_late_writes_to_the_previous_open_inode() {
        use std::io::Seek;
        let directory = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(directory.path()).unwrap();
        let destination = directory.path().join("a");
        fs::write(&destination, b"OLD!").unwrap();
        let local = fingerprint(&destination, None).unwrap();
        let mut writer = File::options().write(true).open(&destination).unwrap();
        let info = remote_object(&object("shared", "a", 1, 1, 4), "shared").unwrap();
        let (base, thread) = mock(vec![Step::bytes(download_url("shared", 1), 1, b"NEW!"), Step::head("shared", 1, 4)]);
        let mut client = client(&base, &state);
        client.download_v2("shared", &info, directory.path(), "a", Some(&local), false, &state).await.unwrap();
        writer.seek(io::SeekFrom::Start(0)).unwrap();
        writer.write_all(b"LATE").unwrap();
        writer.sync_all().unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"NEW!");
        let report = retained_history::status(&state).unwrap();
        assert_eq!(report["count"], 1);
        let retained = report["entries"][0]["retained_file"].as_str().unwrap();
        assert_eq!(fs::read(state.join(retained)).unwrap(), b"LATE");
        assert_eq!(report["entries"][0]["mutable"], true);
        assert_eq!(local_files(directory.path()).unwrap().len(), 1);
        assert_eq!(thread.join().unwrap().len(), 2);
    }
    #[test]
    fn obsolete_staging_cleanup_keeps_current_downloads_and_every_ready_inode() {
        let directory = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(directory.path()).unwrap();
        let server = "https://nas";
        let mut remote = BTreeMap::new();
        let mut keys = Vec::new();
        for (name, ready, keep) in [("obsolete", false, false), ("current", false, true), ("displaced", true, false)] {
            let info = remote_object(&object("shared", name, 1, 1, 4), "shared").unwrap();
            let key = download_state_key(server, "shared", name, &info).unwrap();
            let partial = state.join(format!("download-{key}.part"));
            fs::write(&partial, b"KEEP").unwrap();
            #[cfg(unix)]
            fs::set_permissions(&partial, fs::Permissions::from_mode(0o600)).unwrap();
            let journal = DownloadResume {
                version: 2,
                server: server.into(),
                scope: "shared".into(),
                relative: name.into(),
                file_id: info.file_id.clone().unwrap(),
                revision: 1,
                size: 4,
                etag: "\"r1\"".into(),
                committed: 4,
                sha256: digest_hex(&Sha256::digest(b"DATA")),
                ready,
                expected_local: None,
                preserve: false,
                download_inode: None,
            };
            save_json(&state.join(format!("download-{key}.json")), &journal, MAX_UPLOAD_STATE_BYTES, ".download.")
                .unwrap();
            if keep {
                remote.insert(name.into(), info);
            }
            keys.push(key);
        }
        assert_eq!(discard_obsolete_downloads(&state, server, "shared", &remote).unwrap(), 1);
        assert!(!state.join(format!("download-{}.part", keys[0])).exists());
        assert!(!state.join(format!("download-{}.json", keys[0])).exists());
        for key in &keys[1..] {
            assert_eq!(fs::read(state.join(format!("download-{key}.part"))).unwrap(), b"KEEP");
            assert!(state.join(format!("download-{key}.json")).exists());
        }
    }
    #[tokio::test]
    async fn upload_uses_scoped_decimal_preconditions_and_keeps_observed_source() {
        let dir = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(dir.path()).unwrap();
        let source = dir.path().join("a");
        fs::write(&source, b"NEW").unwrap();
        let local = fingerprint(&source, None).unwrap();
        let revision = 9_007_199_254_740_993;
        let remote = remote_object(&object("team:alpha", "a", 1, revision, 3), "team:alpha").unwrap();
        let id = "upload_fixture_id";
        let mut complete = Step::json(
            "POST",
            "/api/v2/sync/upload/complete",
            json!({"v":2,"scope":"team:alpha","id":id,"state":"complete","object":object("team:alpha","a",2,revision+1,3)}),
        );
        complete.request_body = Some(
            json!({"v":2,"scope":"team:alpha","id":id,"expected_file_id":remote.file_id,"expected_revision":revision.to_string()}),
        );
        let edit = source.clone();
        complete.before_response = Some(Box::new(move || fs::write(edit, b"LATE").unwrap()));
        let steps = vec![
            Step::json(
                "POST",
                "/api/v2/uploads/resumable",
                json!({"v":1,"id":id,"expires":9999999999i64,"upload_url":format!("/api/v2/uploads/resumable/{id}")}),
            ),
            Step::json(
                "GET",
                format!("/api/v2/uploads/resumable/{id}"),
                json!({"v":1,"id":id,"total_bytes":3,"received_bytes":0,"state":"created","expires":9999999999i64}),
            ),
            Step::json(
                "PUT",
                format!("/api/v2/uploads/resumable/{id}"),
                json!({"v":1,"id":id,"total_bytes":3,"received_bytes":3,"state":"uploading","expires":9999999999i64}),
            ),
            complete,
        ];
        let (base, thread) = mock(steps);
        let mut client = client(&base, &state);
        let result = client
            .upload_v2("team:alpha", "a", &source, &local, Some(&remote), &state.join(UPLOAD_STATE))
            .await
            .unwrap();
        assert_eq!(result.revision, Some(revision + 1));
        assert_eq!(local.sha256, digest_hex(&Sha256::digest(b"NEW")));
        assert_ne!(fingerprint(&source, None).unwrap().sha256, local.sha256);
        assert!(!state.join(UPLOAD_STATE).exists());
        let recorded = thread.join().unwrap();
        assert_eq!(recorded[2].1, b"NEW");
        let create: Value = serde_json::from_slice(&recorded[0].1).unwrap();
        assert_eq!(create["scope"], "team:alpha");
        assert_eq!(create["v"], 1);
    }
    #[tokio::test]
    async fn expired_upload_rotates_attempt_but_lost_create_ack_reuses_it() {
        for kind in ["expired", "uploading", "missing"] {
            let directory = tempfile::tempdir().unwrap();
            let state = ensure_state_dir(directory.path()).unwrap();
            let source = directory.path().join("a");
            fs::write(&source, b"NEW").unwrap();
            let local = fingerprint(&source, None).unwrap();
            let create = |id: &str| {
                Step::json(
                    "POST",
                    "/api/v2/uploads/resumable",
                    json!({"v":1,"id":id,"expires":9999999999i64,"upload_url":format!("/api/v2/uploads/resumable/{id}")}),
                )
            };
            let mut terminal = Step::json(
                "GET",
                "/api/v2/uploads/resumable/old_id",
                json!({"v":1,"id":"old_id","total_bytes":3,"received_bytes":0,"state":kind,"expires":if kind=="uploading"{1}else{9999999999i64}}),
            );
            if kind == "missing" {
                terminal.status = 404;
                terminal.body = serde_json::to_vec(&json!({"error":{"code":"upload-session-not-found"}})).unwrap();
            }
            let mut lost = create("new_id");
            lost.status = 0;
            let steps = vec![
                create("old_id"),
                terminal,
                lost,
                create("new_id"),
                Step::json(
                    "GET",
                    "/api/v2/uploads/resumable/new_id",
                    json!({"v":1,"id":"new_id","total_bytes":3,"received_bytes":0,"state":"created","expires":9999999999i64}),
                ),
                Step::json(
                    "PUT",
                    "/api/v2/uploads/resumable/new_id",
                    json!({"v":1,"id":"new_id","total_bytes":3,"received_bytes":3,"state":"uploading","expires":9999999999i64}),
                ),
                Step::json(
                    "POST",
                    "/api/v2/sync/upload/complete",
                    json!({"v":2,"scope":"shared","id":"new_id","state":"complete","object":object("shared","a",1,1,3)}),
                ),
            ];
            let (base, thread) = mock(steps);
            let mut client = client(&base, &state);
            let journal = state.join(UPLOAD_STATE);
            let error = client.upload_v2("shared", "a", &source, &local, None, &journal).await.unwrap_err();
            assert_eq!(api_code(&error), Some("sync-upload-expired"));
            assert!(retryable_error(&error));
            let renewed: UploadV2 = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
            assert!(renewed.upload_id.is_empty());
            assert_eq!(renewed.attempt.len(), 32);
            assert!(client.upload_v2("shared", "a", &source, &local, None, &journal).await.is_err());
            let after_lost: UploadV2 = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
            assert_eq!(renewed, after_lost);
            let completed = client.upload_v2("shared", "a", &source, &local, None, &journal).await.unwrap();
            assert_eq!(completed.revision, Some(1));
            assert!(!journal.exists());
            let requests = thread.join().unwrap();
            let keys = requests
                .iter()
                .filter(|(path, _)| path == "/api/v2/uploads/resumable")
                .map(|(_, body)| {
                    serde_json::from_slice::<Value>(body).unwrap()["idempotency_key"].as_str().unwrap().to_owned()
                })
                .collect::<Vec<_>>();
            assert_eq!(keys.len(), 3);
            assert_ne!(keys[0], keys[1]);
            assert_eq!(keys[1], keys[2]);
            assert_eq!(keys[1], renewed.idempotency_key);
        }
    }
    #[test]
    fn local_edit_after_create_only_publication_is_not_an_applied_remote_baseline() {
        let directory = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(directory.path()).unwrap();
        let partial = state.join("partial");
        fs::write(&partial, b"NEW").unwrap();
        let downloaded = fingerprint(&partial, None).unwrap();
        let destination = directory.path().join("a");
        fs::hard_link(&partial, &destination).unwrap();
        fs::write(&destination, b"MOD").unwrap();
        let error = published_download_fingerprint(&destination, &downloaded).unwrap_err();
        assert_eq!(api_code(&error), Some("sync-local-file-changed"));
        assert_eq!(fs::read(&destination).unwrap(), b"MOD");
        assert!(!state.join(CHECKPOINT).exists());
    }
    fn ready_fixture(root: &Path, state_dir: &Path) -> (PathBuf, PathBuf, DownloadResume, LocalFingerprint) {
        let destination = root.join("a");
        fs::write(&destination, b"OLD!").unwrap();
        let before = fingerprint(&destination, None).unwrap();
        let info = remote_object(&object("shared", "a", 1, 1, 4), "shared").unwrap();
        let key = download_state_key("https://nas", "shared", "a", &info).unwrap();
        let partial = state_dir.join(format!("download-{key}.part"));
        fs::write(&partial, b"NEW!").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&partial, fs::Permissions::from_mode(0o600)).unwrap();
        let downloaded = fingerprint(&partial, None).unwrap();
        let state = DownloadResume {
            version: 2,
            server: "https://nas".into(),
            scope: "shared".into(),
            relative: "a".into(),
            file_id: info.file_id.clone().unwrap(),
            revision: 1,
            size: 4,
            etag: "\"r1\"".into(),
            committed: 4,
            sha256: downloaded.sha256.clone(),
            ready: true,
            expected_local: Some(before),
            preserve: false,
            download_inode: downloaded.device.zip(downloaded.inode),
        };
        let journal = state_dir.join(format!("download-{key}.json"));
        save_json(&journal, &state, MAX_UPLOAD_STATE_BYTES, ".download.").unwrap();
        (partial, journal, state, downloaded)
    }
    #[test]
    fn no_exchange_publication_retains_late_writes_without_overwrite_rename() {
        use std::io::Seek;
        let root = tempfile::tempdir().unwrap();
        let private = ensure_state_dir(root.path()).unwrap();
        let (partial, journal, state, _) = ready_fixture(root.path(), &private);
        let mut previous = File::options().write(true).open(root.path().join("a")).unwrap();
        publish_download_with_exchange(root.path(), &private, &partial, &journal, &state, |_, _| Ok(false)).unwrap();
        previous.seek(io::SeekFrom::Start(0)).unwrap();
        previous.write_all(b"LATE").unwrap();
        previous.sync_all().unwrap();
        assert_eq!(fs::read(root.path().join("a")).unwrap(), b"NEW!");
        let history = retained_history::status(&private).unwrap();
        assert_eq!(history["count"], 1);
        assert_eq!(fs::read(private.join(history["entries"][0]["retained_file"].as_str().unwrap())).unwrap(), b"LATE");
        assert!(!partial.exists());
        assert!(!journal.exists());
    }
    #[test]
    fn staged_replacement_gap_is_recovered_before_it_can_be_treated_as_a_user_delete() {
        let root = tempfile::tempdir().unwrap();
        let private = ensure_state_dir(root.path()).unwrap();
        let (partial, journal, state, _) = ready_fixture(root.path(), &private);
        local_deletion::delete(
            root.path(),
            &private,
            &state.server,
            &state.scope,
            &state.relative,
            state.expected_local.as_ref().unwrap(),
        )
        .unwrap();
        assert!(!root.path().join("a").exists());
        assert!(partial.exists());
        assert!(journal.exists());
        recover_displaced_downloads(root.path(), &private, &state.server, &state.scope).unwrap();
        assert_eq!(fs::read(root.path().join("a")).unwrap(), b"NEW!");
        assert!(!partial.exists());
        assert!(!journal.exists());
        let history = retained_history::status(&private).unwrap();
        assert_eq!(fs::read(private.join(history["entries"][0]["retained_file"].as_str().unwrap())).unwrap(), b"OLD!");
    }
    #[test]
    fn create_only_after_staging_retains_a_competing_destination_and_the_ready_download() {
        let root = tempfile::tempdir().unwrap();
        let private = ensure_state_dir(root.path()).unwrap();
        let (partial, journal, state, downloaded) = ready_fixture(root.path(), &private);
        local_deletion::delete(
            root.path(),
            &private,
            &state.server,
            &state.scope,
            &state.relative,
            state.expected_local.as_ref().unwrap(),
        )
        .unwrap();
        fs::write(root.path().join("a"), b"EDIT").unwrap();
        assert!(finish_create_only_download(&partial, &root.path().join("a"), &journal, &downloaded).is_err());
        assert_eq!(fs::read(root.path().join("a")).unwrap(), b"EDIT");
        assert_eq!(fs::read(&partial).unwrap(), b"NEW!");
        assert!(journal.exists());
        let history = retained_history::status(&private).unwrap();
        assert_eq!(fs::read(private.join(history["entries"][0]["retained_file"].as_str().unwrap())).unwrap(), b"OLD!");
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn exchange_recovery_retains_an_old_inode_even_when_its_bytes_equal_the_download() {
        use std::io::Seek;
        let root = tempfile::tempdir().unwrap();
        let private = ensure_state_dir(root.path()).unwrap();
        let (partial, journal, state, _) = ready_fixture(root.path(), &private);
        fs::write(root.path().join("a"), b"NEW!").unwrap();
        let mut previous = File::options().write(true).open(root.path().join("a")).unwrap();
        assert!(exchange_local(&partial, &root.path().join("a")).unwrap());
        recover_displaced_downloads(root.path(), &private, &state.server, &state.scope).unwrap();
        previous.seek(io::SeekFrom::Start(0)).unwrap();
        previous.write_all(b"LATE").unwrap();
        previous.sync_all().unwrap();
        assert_eq!(fs::read(root.path().join("a")).unwrap(), b"NEW!");
        let history = retained_history::status(&private).unwrap();
        assert_eq!(history["count"], 1);
        assert_eq!(fs::read(private.join(history["entries"][0]["retained_file"].as_str().unwrap())).unwrap(), b"LATE");
        assert!(!partial.exists());
        assert!(!journal.exists());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn exchange_crash_recovers_displaced_local_inode_before_newer_feed() {
        let dir = tempfile::tempdir().unwrap();
        let state_dir = ensure_state_dir(dir.path()).unwrap();
        let path = dir.path().join("a");
        fs::write(&path, b"EDIT").unwrap();
        let old = fingerprint(&path, None).unwrap();
        let info = remote_object(&object("shared", "a", 1, 1, 3), "shared").unwrap();
        let base = "https://nas";
        let key = download_state_key(base, "shared", "a", &info).unwrap();
        let partial = state_dir.join(format!("download-{key}.part"));
        fs::write(&partial, b"NEW").unwrap();
        fs::set_permissions(&partial, fs::Permissions::from_mode(0o600)).unwrap();
        let journal = DownloadResume {
            version: 2,
            server: base.into(),
            scope: "shared".into(),
            relative: "a".into(),
            file_id: info.file_id.clone().unwrap(),
            revision: 1,
            size: 3,
            etag: "\"r1\"".into(),
            committed: 3,
            sha256: digest_hex(&Sha256::digest(b"NEW")),
            ready: true,
            expected_local: Some(old),
            preserve: true,
            download_inode: None,
        };
        save_json(&state_dir.join(format!("download-{key}.json")), &journal, MAX_UPLOAD_STATE_BYTES, ".download.")
            .unwrap();
        assert!(exchange_local(&partial, &path).unwrap());
        recover_displaced_downloads(dir.path(), &state_dir, base, "shared").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"NEW");
        assert!(!partial.exists());
        let conflicts = local_files(dir.path())
            .unwrap()
            .into_iter()
            .filter(|(name, _)| name.contains(".conflict-"))
            .collect::<Vec<_>>();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(fs::read(&conflicts[0].1).unwrap(), b"EDIT");
    }
}

fn local_optional(root: &Path, relative: &str, old: Option<&LocalFingerprint>) -> Result<Option<LocalFingerprint>> {
    let path = local_target(root, relative)?;
    match fs::symlink_metadata(&path) {
        Ok(_) => fingerprint(&path, old).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}
fn move_local(root: &Path, old: &str, new: &str, expected: &LocalFingerprint) -> Result<LocalFingerprint> {
    let source = local_target(root, old)?;
    let destination = ensure_local_parent(root, new)?;
    verify_local(&source, expected)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        let a = std::ffi::CString::new(source.as_os_str().as_bytes())?;
        let b = std::ffi::CString::new(destination.as_os_str().as_bytes())?;
        let result = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                a.as_ptr(),
                libc::AT_FDCWD,
                b.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result == 0 {
            fsync_state_dir(source.parent().unwrap())?;
            fsync_state_dir(destination.parent().unwrap())?;
            return fingerprint(&destination, None);
        }
        let error = io::Error::last_os_error();
        if !matches!(error.raw_os_error(), Some(libc::ENOSYS) | Some(libc::EINVAL) | Some(libc::EOPNOTSUPP)) {
            return Err(error.into());
        }
    }
    // No-clobber fallback. A crash leaves both names, never neither name.
    fs::hard_link(&source, &destination)?;
    fsync_state_dir(destination.parent().unwrap())?;
    let actual = fingerprint(&source, None)?;
    if !same_content(&actual, expected) || actual.device != expected.device || actual.inode != expected.inode {
        return Err(changed_local());
    }
    fs::remove_file(&source)?;
    fsync_state_dir(source.parent().unwrap())?;
    fingerprint(&destination, None)
}
fn recover_displaced_downloads(root: &Path, state_dir: &Path, server: &str, scope: &str) -> Result<()> {
    for entry in fs::read_dir(state_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(key) = name.strip_prefix("download-").and_then(|s| s.strip_suffix(".json")) else { continue };
        if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            continue;
        }
        let Some(bytes) = read_state(&entry.path(), MAX_UPLOAD_STATE_BYTES)? else { continue };
        let state: DownloadResume = serde_json::from_slice(&bytes).context("invalid sync download recovery journal")?;
        validate_download_record(&state, server, scope)?;
        if !state.ready {
            continue;
        }
        let partial = state_dir.join(format!("download-{key}.part"));
        match fs::symlink_metadata(&partial) {
            Ok(_) => {
                // Finish a durable ready replacement before any later pass can
                // interpret the temporary path absence as a user's deletion.
                publish_download(root, state_dir, &partial, &entry.path(), &state)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let destination = local_target(root, &state.relative)?;
                let current = fingerprint(&destination, None)
                    .context("ready sync download has no staging or verifiable published file; checkpoint retained")?;
                if current.size != state.size as i64 || current.sha256 != state.sha256 {
                    bail!("ready sync download has no verifiable publication; existing files and journal retained")
                }
                clear_state(&entry.path(), MAX_UPLOAD_STATE_BYTES)?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn discard_obsolete_downloads(
    state_dir: &Path,
    server: &str,
    scope: &str,
    remote: &BTreeMap<String, RemoteInfo>,
) -> Result<usize> {
    let mut removed = 0usize;
    let mut inspected = 0usize;
    for entry in fs::read_dir(state_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(key) = name.strip_prefix("download-").and_then(|value| value.strip_suffix(".json")) else { continue };
        if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            continue;
        }
        inspected += 1;
        if inspected > MAX_OBJECTS {
            bail!("scoped download staging capacity exceeded")
        }
        let Some(bytes) = read_state(&entry.path(), MAX_UPLOAD_STATE_BYTES)? else { continue };
        let state: DownloadResume =
            serde_json::from_slice(&bytes).context("invalid scoped download staging journal")?;
        validate_download_record(&state, server, scope)?;
        // Ready journals can refer to a displaced user inode after exchange.
        // Recovery owns them; this cleanup handles only uncommitted downloads.
        if state.ready {
            continue;
        }
        if remote
            .get(&state.relative)
            .map(|info| download_state_key(server, scope, &state.relative, info))
            .transpose()?
            .as_deref()
            == Some(key)
        {
            continue;
        }
        let partial = state_dir.join(format!("download-{key}.part"));
        if state_path_meta(&partial, state.size)?.is_some() {
            fs::remove_file(&partial)?;
            fsync_state_dir(state_dir)?;
        }
        clear_state(&entry.path(), MAX_UPLOAD_STATE_BYTES)?;
        removed += 1;
    }
    Ok(removed)
}

// Validate every resumable file ID before any recovery can change a user path.
// The account binding must already have been checked and durably stored.
fn check_bound_resume_states(client: &ShnasClient, state_dir: &Path, scope: &str) -> Result<()> {
    let mut count = 0usize;
    for entry in fs::read_dir(state_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(key) = name.strip_prefix("download-").and_then(|name| name.strip_suffix(".json")) else { continue };
        if key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) {
            continue;
        }
        count += 1;
        if count > MAX_OBJECTS {
            bail!("scoped download staging capacity exceeded")
        }
        let Some(bytes) = read_state(&entry.path(), MAX_UPLOAD_STATE_BYTES)? else { continue };
        let state: DownloadResume = serde_json::from_slice(&bytes).context("invalid scoped download journal")?;
        validate_download_record(&state, &client.base, scope)?;
        client.check_namespace_id(scope, &state.file_id)?;
    }
    if let Some(bytes) = read_state(&state_dir.join(UPLOAD_STATE), MAX_UPLOAD_STATE_BYTES)? {
        let state: UploadV2 = serde_json::from_slice(&bytes).context("invalid scoped upload journal")?;
        if state.version != 2 || state.server != client.base || state.scope != scope {
            bail!("scoped upload resume identity mismatch")
        }
        if let Some(id) = state.expected_file_id.as_deref() {
            client.check_namespace_id(scope, id)?;
        }
    }
    Ok(())
}

/// An unplugged disk or a folder emptied by mistake looks as if everybody had deleted everything.
fn mass_deletion(deletions: usize, pairs: usize) -> bool {
    deletions >= 3 && deletions == pairs || deletions >= 10 && deletions * 2 > pairs
}

/// How many files `--delete` would delete, and how many are in step now.
fn planned_deletions(
    baselines: &BTreeMap<String, Baseline>,
    local: &BTreeMap<String, LocalFingerprint>,
    remote: &BTreeMap<String, RemoteInfo>,
    direction: &str,
    counted: impl Fn(&str) -> bool,
) -> (usize, usize) {
    let (mut deletions, mut pairs) = (0, 0);
    for (name, old) in baselines {
        let (Some(old_local), Some(old_remote)) = (old.local.as_ref(), old.remote.as_ref()) else { continue };
        if !counted(name) {
            continue;
        }
        pairs += 1;
        deletions += usize::from(match (local.get(name), remote.get(name)) {
            (Some(local), None) => direction != "push" && same_content(old_local, local),
            (None, Some(remote)) => direction != "pull" && remote == old_remote,
            _ => false,
        });
    }
    (deletions, pairs)
}

pub(super) async fn run(
    client: &mut ShnasClient,
    root: &Path,
    scope: &str,
    direction: &str,
    deletion: Deletion,
    dry_run: bool,
    remote_root: &str,
    includes: &[String],
    ignores: &[String],
) -> Result<()> {
    if !valid_scope(scope) || !matches!(direction, "pull" | "push" | "two-way") {
        bail!("invalid scoped sync configuration")
    }
    let root = root.canonicalize().context("local sync folder does not exist")?;
    if !root.is_dir() {
        bail!("local sync folder is not a directory")
    }
    let delete = deletion != Deletion::Never;
    let remote_root = normalize_remote_path(remote_root)?;
    if !remote_root.is_empty() {
        strict_path(&remote_root)?;
    }
    let state_dir = ensure_state_dir(&root)?;
    let checkpoint_path = state_dir.join(CHECKPOINT);
    let pending_path = state_dir.join(PENDING_FEED);
    let upload_path = state_dir.join(UPLOAD_STATE);
    let capabilities = match client.v2_json(Method::GET, "/api/v2/sync/capabilities", None, &[]).await {
        Ok(value) => value,
        Err(error) if matches!(api_status(&error), Some(404) | Some(501)) => bail!(
            "server does not support authenticated sync v2; update the server before synchronizing this folder; existing files and legacy state were retained"
        ),
        Err(error) => return Err(error),
    };
    validate_capabilities(&capabilities, scope)?;
    client.sync_principal =
        Some(principal_binding::bind(&state_dir, &client.base, scope, &remote_root, &capabilities)?);
    let previous = load_checkpoint(&checkpoint_path, &client.base, scope, &remote_root)?;
    if let Some(checkpoint) = previous.as_ref() {
        client.check_remote_map(scope, &checkpoint.remote)?;
        for baseline in checkpoint.files.values() {
            if let Some(info) = baseline.remote.as_ref() {
                client.check_remote_namespace(scope, info)?;
            }
        }
    }
    let generation = previous.as_ref().map(|checkpoint| checkpoint.generation.as_str()).unwrap_or("");
    if let Some(pending) = load_pending(&pending_path, generation, &client.base, scope, &remote_root)? {
        client.check_remote_map(scope, &pending.remote)?;
    }
    check_bound_resume_states(client, &state_dir, scope)?;
    let legacy_exclusions: BTreeSet<String> = if dry_run {
        let planned = legacy_migration::preflight(&root, &state_dir, &client.base, scope, &remote_root)?;
        for relative in &planned {
            println!("{:>8} {} (legacy download partial)", "RETAIN", relative);
        }
        planned.into_iter().collect()
    } else {
        BTreeSet::new()
    };
    if !dry_run {
        local_deletion::recover(&root, &state_dir, &client.base, scope)?;
        recover_displaced_downloads(&root, &state_dir, &client.base, scope)?;
        legacy_migration::migrate(&root, &state_dir, &client.base, scope, &remote_root)?;
    }
    let page_limit = MAX_PAGE_ITEMS.min(capabilities["maximum_page"].as_u64().unwrap() as usize);
    let fetched = client.fetch_v2(scope, &remote_root, previous.as_ref(), &pending_path, page_limit).await?;
    // This immutable map is the state represented by fetched.cursor. Mutations
    // below update only the working map and completed per-path baselines.
    let observed_remote = fetched.remote;
    if !dry_run {
        discard_obsolete_downloads(&state_dir, &client.base, scope, &observed_remote)?;
    }
    let mut remote = observed_remote.clone();
    remote.retain(|name, _| selected_path(name, includes, ignores));
    let mut paths = local_files(&root)?;
    paths.retain(|name, _| selected_path(name, includes, ignores) && !legacy_exclusions.contains(name));
    let mut baselines = previous.as_ref().map(|old| old.files.clone()).unwrap_or_default();
    let mut local = BTreeMap::new();
    for name in paths.keys() {
        strict_path(name)?;
        let old = baselines.get(name).and_then(|b| b.local.as_ref());
        if let Some(info) = local_optional(&root, name, old)? {
            local.insert(name.clone(), info);
        }
    }
    if local.len() > MAX_OBJECTS {
        bail!("scoped local state capacity exceeded")
    }
    #[cfg(windows)]
    validate_windows_path_set(local.keys().chain(remote.keys()).map(String::as_str))?;
    let remote_name =
        |relative: &str| if remote_root.is_empty() { relative.to_owned() } else { format!("{remote_root}/{relative}") };

    // What a dry run only says, so that it is not counted as deleted below.
    let mut renamed_away = BTreeSet::new();
    // Apply unambiguous remote renames by stable ID, independent of --delete.
    // Moving locally edited bytes is safe; the normal conflict rules below then
    // preserve them if the remote object also changed contents/revision.
    if matches!(direction, "pull" | "two-way") {
        let mut moves = Vec::new();
        for (old_name, old) in &baselines {
            if !selected_path(old_name, includes, ignores)
                || remote.contains_key(old_name)
                || !local.contains_key(old_name)
            {
                continue;
            }
            let Some(id) = old.remote.as_ref().and_then(|r| r.file_id.as_ref()) else { continue };
            let mut candidates =
                remote.iter().filter(|(name, info)| *name != old_name && info.file_id.as_ref() == Some(id));
            let Some((new_name, _)) = candidates.next() else { continue };
            if candidates.next().is_none() && !local.contains_key(new_name) {
                moves.push((old_name.clone(), new_name.clone(), old.clone()));
            }
        }
        for (old_name, new_name, old) in moves {
            let Some(info) = local.get(&old_name).cloned() else { continue };
            println!("{:>8} {} -> {}", "RENAME", old_name, new_name);
            renamed_away.insert(old_name.clone());
            if !dry_run {
                let moved = move_local(&root, &old_name, &new_name, &info)?;
                local.remove(&old_name);
                local.insert(new_name.clone(), moved);
                baselines.remove(&old_name);
                baselines.insert(new_name, old);
            }
        }
    }

    // A content digest makes same-size/restored-mtime edits distinguishable from
    // renames. Multiple equal-content candidates remain ordinary file transfers.
    if matches!(direction, "push" | "two-way") {
        let mut candidates = Vec::new();
        for (old_name, old) in &baselines {
            if !selected_path(old_name, includes, ignores) || local.contains_key(old_name) {
                continue;
            }
            let (Some(old_local), Some(old_remote)) = (old.local.as_ref(), old.remote.as_ref()) else { continue };
            if remote.get(old_name) != Some(old_remote) {
                continue;
            }
            let matches = local
                .iter()
                .filter(|(name, info)| {
                    !remote.contains_key(*name) && !baselines.contains_key(*name) && same_content(info, old_local)
                })
                .map(|(name, _)| name.clone())
                .collect::<Vec<_>>();
            if matches.len() == 1 {
                candidates.push((old_name.clone(), matches[0].clone(), old_remote.clone()));
            }
        }
        let mut counts = BTreeMap::<String, usize>::new();
        for (_, new, _) in &candidates {
            *counts.entry(new.clone()).or_default() += 1;
        }
        for (old_name, new_name, old_remote) in candidates {
            if counts.get(&new_name) != Some(&1) {
                continue;
            }
            println!("{:>8} {} -> {}", "RENAME", old_name, new_name);
            renamed_away.insert(old_name.clone());
            if !dry_run {
                let original = local.get(&new_name).context("local rename source disappeared")?.clone();
                verify_local(&local_target(&root, &new_name)?, &original)?;
                let renamed = client.rename_v2(scope, &old_remote, &remote_name(&new_name)).await?;
                remote.remove(&old_name);
                remote.insert(new_name.clone(), renamed.clone());
                baselines.remove(&old_name);
                baselines.insert(new_name, Baseline { local: Some(original), remote: Some(renamed) });
            }
        }
    }
    if deletion == Deletion::Careful {
        let (deletions, pairs) = planned_deletions(&baselines, &local, &remote, direction, |name| {
            selected_path(name, includes, ignores) && !renamed_away.contains(name)
        });
        if mass_deletion(deletions, pairs) {
            let said = format!(
                "sync-mass-deletion: {deletions} of {pairs} files would be deleted. Nothing was deleted. Check that the disk is plugged in and the folder is the right one; --allow-mass-delete deletes them"
            );
            if !dry_run {
                bail!(said)
            }
            println!("{:>8} {said}", "STOP");
        }
    }
    let all: BTreeSet<String> = local
        .keys()
        .chain(remote.keys())
        .chain(baselines.keys().filter(|name| selected_path(name, includes, ignores)))
        .cloned()
        .collect();
    for relative in all {
        let old = baselines.get(&relative).cloned().unwrap_or_default();
        // Refresh one path immediately before deciding; never refresh it again at
        // the end and accidentally acknowledge an edit made during a transfer.
        let current_local = local_optional(&root, &relative, local.get(&relative))?;
        let current_remote = remote.get(&relative).cloned();
        let mut resulting = Baseline { local: current_local.clone(), remote: current_remote.clone() };
        match (current_local.as_ref(), current_remote.as_ref()) {
            (Some(local_info), Some(remote_info)) => {
                let local_changed =
                    old.remote.is_none() || old.local.as_ref().is_none_or(|old| !same_content(old, local_info));
                let remote_changed = old.local.is_none() || old.remote.as_ref() != Some(remote_info);
                let upload = direction == "push" && (local_changed || remote_changed)
                    || direction == "two-way" && local_changed && !remote_changed;
                let download = direction == "pull" && (local_changed || remote_changed)
                    || direction == "two-way" && remote_changed;
                if upload {
                    println!("{:>8} {}", "UPLOAD", relative);
                    if !dry_run {
                        resulting.remote = Some(
                            client
                                .upload_v2(
                                    scope,
                                    &remote_name(&relative),
                                    &local_target(&root, &relative)?,
                                    local_info,
                                    Some(remote_info),
                                    &upload_path,
                                )
                                .await?,
                        );
                    }
                } else if download {
                    println!("{:>8} {}", "DOWNLOAD", relative);
                    if !dry_run {
                        resulting.local = Some(
                            client
                                .download_v2(
                                    scope,
                                    remote_info,
                                    &root,
                                    &relative,
                                    Some(local_info),
                                    local_changed,
                                    &state_dir,
                                )
                                .await?,
                        );
                    }
                }
            }
            (Some(local_info), None) => {
                let prior_pair = old.local.is_some() && old.remote.is_some();
                let unchanged = old.local.as_ref().is_some_and(|old| same_content(old, local_info));
                if delete && prior_pair && unchanged && direction != "push" {
                    println!("{:>8} {}", "DELETE", relative);
                    if !dry_run {
                        local_deletion::delete(&root, &state_dir, &client.base, scope, &relative, local_info)?;
                        resulting.local = None;
                    }
                } else if matches!(direction, "push" | "two-way") {
                    println!("{:>8} {}", "UPLOAD", relative);
                    if !dry_run {
                        resulting.remote = Some(
                            client
                                .upload_v2(
                                    scope,
                                    &remote_name(&relative),
                                    &local_target(&root, &relative)?,
                                    local_info,
                                    None,
                                    &upload_path,
                                )
                                .await?,
                        );
                    }
                } else if delete && prior_pair && !unchanged {
                    println!("{:>8} {} (local edit retained)", "CONFLICT", relative);
                }
            }
            (None, Some(remote_info)) => {
                let prior_pair = old.local.is_some() && old.remote.is_some();
                let unchanged = old.remote.as_ref() == Some(remote_info);
                if delete && prior_pair && unchanged && direction != "pull" {
                    println!("{:>8} {}", "DELETE", relative);
                    if !dry_run {
                        client.delete_v2(scope, remote_info).await?;
                        resulting.remote = None;
                    }
                } else if matches!(direction, "pull" | "two-way") {
                    println!("{:>8} {}", "DOWNLOAD", relative);
                    if !dry_run {
                        resulting.local = Some(
                            client.download_v2(scope, remote_info, &root, &relative, None, false, &state_dir).await?,
                        );
                    }
                } else if delete && prior_pair && !unchanged {
                    println!("{:>8} {} (remote edit retained)", "CONFLICT", relative);
                }
            }
            (None, None) => {}
        }
        if resulting.local.is_none() && resulting.remote.is_none() {
            baselines.remove(&relative);
        } else {
            baselines.insert(relative, resulting);
        }
        if baselines.len() > MAX_OBJECTS {
            bail!("scoped sync baseline capacity exceeded")
        }
    }
    if dry_run {
        return Ok(());
    }
    let completed = Checkpoint {
        version: 2,
        generation: Uuid::new_v4().simple().to_string(),
        server: client.base.clone(),
        scope: scope.into(),
        remote_root,
        cursor: fetched.cursor,
        sequence: fetched.sequence,
        remote: observed_remote,
        files: baselines,
    };
    save_json(&checkpoint_path, &completed, MAX_MANIFEST_BYTES, ".checkpoint-v2.")?;
    clear_state(&pending_path, MAX_MANIFEST_BYTES)?;
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct UploadV2 {
    version: u8,
    server: String,
    scope: String,
    remote_name: String,
    local: LocalFingerprint,
    expected_file_id: Option<String>,
    expected_revision: i64,
    idempotency_key: String,
    upload_id: String,
    #[serde(default)]
    attempt: String,
}
fn v2_upload_key(pair_id: &str, state: &UploadV2) -> Result<String> {
    let mut identity = serde_json::to_vec(&json!([
        "shnas-sync-upload-v2",
        pair_id,
        state.server,
        state.scope,
        state.remote_name,
        state.local,
        state.expected_file_id,
        state.expected_revision.to_string()
    ]))?;
    if !state.attempt.is_empty() {
        if state.attempt.len() != 32 || !state.attempt.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            bail!("invalid scoped upload attempt")
        }
        identity.extend_from_slice(b"\0attempt\0");
        identity.extend_from_slice(state.attempt.as_bytes());
    }
    Ok(digest_hex(&Sha256::digest(identity)))
}
fn renew_v2_upload(pair_id: &str, state: &UploadV2, path: &Path) -> Result<()> {
    let mut next = state.clone();
    next.upload_id.clear();
    next.attempt = Uuid::new_v4().simple().to_string();
    next.idempotency_key = v2_upload_key(pair_id, &next)?;
    // Only a confirmed inactive/missing reservation changes the key. Saving the
    // new attempt before the next POST preserves lost-create-ACK recovery.
    save_json(path, &next, MAX_UPLOAD_STATE_BYTES, ".upload-v2.")
}
fn valid_upload_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn transfer_precondition(info: Option<&RemoteInfo>, scope: &str) -> Result<(Option<String>, i64)> {
    match info {
        Some(info) => {
            validate_remote_info(info, scope)?;
            Ok((info.file_id.clone(), info.revision.unwrap()))
        }
        None => Ok((None, 0)),
    }
}
fn upload_status(value: &Value, id: &str, total: u64) -> Result<(String, u64)> {
    if value["v"] != 1 || value["id"].as_str() != Some(id) || value["total_bytes"].as_u64() != Some(total) {
        bail!("invalid scoped upload status")
    }
    let received = value["received_bytes"].as_u64().filter(|n| *n <= total).context("invalid scoped upload offset")?;
    let state = value["state"]
        .as_str()
        .filter(|state| {
            matches!(*state, "created" | "uploading" | "complete" | "cancelled" | "revoked" | "expired" | "failed")
        })
        .context("invalid scoped upload state")?;
    let expires = value["expires"].as_i64().filter(|n| *n > 0).context("invalid scoped upload expiry")?;
    if state != "complete" && expires <= now_epoch() {
        return Ok(("expired".into(), received));
    }
    Ok((state.into(), received))
}
pub(super) fn changed_local() -> anyhow::Error {
    ApiError {
        status: 409,
        code: "sync-local-file-changed".into(),
        message: "local file changed during transfer; its new contents were not marked synchronized".into(),
    }
    .into()
}
fn verify_local(path: &Path, expected: &LocalFingerprint) -> Result<()> {
    let current = fingerprint(path, Some(expected))?;
    if !same_metadata(&current, expected) || !same_content(&current, expected) {
        return Err(changed_local());
    };
    Ok(())
}
fn open_local(path: &Path, expected: &LocalFingerprint) -> Result<File> {
    verify_local(path, expected)?;
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let file = options.open(path)?;
    if !same_metadata(&fingerprint_meta(&file.metadata()?)?, expected) {
        return Err(changed_local());
    };
    Ok(file)
}

impl ShnasClient {
    async fn v2_upload_chunk(&mut self, id: &str, file: &File, start: u64, total: u64, count: u64) -> Result<Value> {
        if !valid_upload_id(id)
            || count == 0
            || start >= total
            || start.checked_add(count).is_none_or(|end| end > total)
        {
            bail!("invalid scoped upload chunk")
        }
        let url = self.api_url(&format!("/api/v2/uploads/resumable/{id}"), &[])?;
        let mut reader = tokio::fs::File::from_std(file.try_clone()?);
        reader.seek(io::SeekFrom::Start(start)).await?;
        let reader = reader.take(count);
        let mut request = self
            .client
            .request(Method::PUT, url)
            .header(ACCEPT, "application/json")
            .header(CONTENT_TYPE, "application/octet-stream")
            .header(CONTENT_LENGTH, count.to_string())
            .header("Content-Range", format!("bytes {start}-{}/{total}", start + count - 1))
            .header("X-CSRF-Token", &self.csrf)
            .timeout(Duration::from_secs(900));
        if let Some(token) = self.bearer_token.as_deref() {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(cookie) = self.cookie_header() {
            request = request.header(COOKIE, cookie);
        }
        if self.bandwidth_bps > 0 {
            let limit = self.bandwidth_bps;
            let mut stream = ReaderStream::new(reader);
            let body = async_stream::stream! {let started=Instant::now();let mut transferred=0u64;while let Some(chunk)=stream.next().await {match chunk {Ok(chunk)=>{transferred=transferred.saturating_add(chunk.len() as u64);throttle_transfer(limit,started,transferred).await;yield Result::<_,io::Error>::Ok(chunk)},Err(error)=>{yield Result::<_,io::Error>::Err(error);break}}}};
            request = request.body(reqwest::Body::wrap_stream(body));
        } else {
            request = request.body(reqwest::Body::wrap_stream(ReaderStream::new(reader)));
        }
        let response = request.send().await.map_err(|error| anyhow!("network error: {error}"))?;
        self.absorb_cookies(&response);
        if !response.status().is_success() {
            return Err(Self::decode_error(response).await.into());
        }
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            if bytes.len().saturating_add(chunk.len()) > 64 * 1024 {
                bail!("scoped upload response too large")
            };
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).context("invalid scoped upload chunk response")
    }

    async fn abandon_v2_upload(&mut self, state: &UploadV2, state_path: &Path) -> Result<()> {
        if !state.upload_id.is_empty() {
            if !valid_upload_id(&state.upload_id) {
                bail!("invalid scoped upload state")
            }
            // Cancelling a completed upload never removes its published file.
            match self
                .api_response(Method::DELETE, &format!("/api/v2/uploads/resumable/{}", state.upload_id), None, &[])
                .await
            {
                Ok(_) => {}
                Err(error) if api_status(&error) == Some(404) => {}
                Err(error) => return Err(error),
            }
        }
        clear_state(state_path, MAX_UPLOAD_STATE_BYTES)
    }

    async fn upload_v2(
        &mut self,
        scope: &str,
        relative: &str,
        source: &Path,
        local: &LocalFingerprint,
        remote: Option<&RemoteInfo>,
        state_path: &Path,
    ) -> Result<RemoteInfo> {
        strict_path(relative)?;
        if self.pair_id.is_empty() {
            bail!("sync upload pair not bound")
        }
        if let Some(remote) = remote {
            self.check_remote_namespace(scope, remote)?;
        }
        let (expected_file_id, expected_revision) = transfer_precondition(remote, scope)?;
        let mut desired = UploadV2 {
            version: 2,
            server: self.base.clone(),
            scope: scope.into(),
            remote_name: relative.into(),
            local: local.clone(),
            expected_file_id,
            expected_revision,
            idempotency_key: String::new(),
            upload_id: String::new(),
            attempt: String::new(),
        };
        desired.idempotency_key = v2_upload_key(&self.pair_id, &desired)?;
        if let Some(bytes) = read_state(state_path, MAX_UPLOAD_STATE_BYTES)? {
            let existing: UploadV2 = serde_json::from_slice(&bytes).context("invalid scoped upload resume state")?;
            if existing.version != 2 || existing.server != self.base || existing.scope != scope {
                bail!("scoped upload resume identity mismatch")
            }
            if let Some(id) = existing.expected_file_id.as_deref() {
                self.check_namespace_id(scope, id)?;
            }
            if existing.idempotency_key != v2_upload_key(&self.pair_id, &existing)? {
                bail!("scoped upload idempotency key mismatch")
            }
            let mut comparable = existing.clone();
            comparable.upload_id.clear();
            comparable.attempt.clear();
            comparable.idempotency_key = desired.idempotency_key.clone();
            if comparable == desired {
                desired = existing;
            } else {
                self.abandon_v2_upload(&existing, state_path).await?;
            }
        }
        // Save the deterministic key before POST so a lost create response can be
        // recovered without allocating an unrelated upload reservation.
        save_json(state_path, &desired, MAX_UPLOAD_STATE_BYTES, ".upload-v2.")?;
        let file = open_local(source, local)?;
        let total = u64::try_from(local.size)?;
        if desired.upload_id.is_empty() {
            let (parent, name) = relative.rsplit_once('/').unwrap_or(("", relative));
            let value=self.v2_json(Method::POST,"/api/v2/uploads/resumable",Some(&json!({"v":1,"scope":scope,"path":parent,"name":name,"total_bytes":total,"idempotency_key":desired.idempotency_key})),&[]).await?;
            desired.upload_id = value["id"]
                .as_str()
                .filter(|id| valid_upload_id(id))
                .context("invalid scoped upload create response")?
                .into();
            if value["v"] != 1 {
                bail!("invalid scoped upload create response")
            }
            save_json(state_path, &desired, MAX_UPLOAD_STATE_BYTES, ".upload-v2.")?;
        }
        if !valid_upload_id(&desired.upload_id) {
            bail!("invalid scoped upload resume id")
        }
        let status_path = format!("/api/v2/uploads/resumable/{}", desired.upload_id);
        let status = match self.v2_json(Method::GET, &status_path, None, &[]).await {
            Ok(value) => value,
            Err(error) if api_status(&error) == Some(404) => {
                renew_v2_upload(&self.pair_id, &desired, state_path)?;
                return Err(ApiError {
                    status: 503,
                    code: "sync-upload-expired".into(),
                    message:
                        "missing upload reservation replaced with a durable new attempt; retry will create a new one"
                            .into(),
                }
                .into());
            }
            Err(error) => return Err(error),
        };
        let (state, mut offset) = upload_status(&status, &desired.upload_id, total)?;
        if !matches!(state.as_str(), "created" | "uploading" | "complete") {
            renew_v2_upload(&self.pair_id, &desired, state_path)?;
            return Err(ApiError {
                status: 503,
                code: "sync-upload-expired".into(),
                message: "inactive upload reservation replaced with a durable new attempt; retry will restart safely"
                    .into(),
            }
            .into());
        }
        if state != "complete" {
            while offset < total {
                if verify_local(source, local).is_err() || !same_metadata(&fingerprint_meta(&file.metadata()?)?, local)
                {
                    self.abandon_v2_upload(&desired, state_path).await?;
                    return Err(changed_local());
                }
                let count = RESUMABLE_CHUNK_BYTES.min(total - offset);
                let value = self.v2_upload_chunk(&desired.upload_id, &file, offset, total, count).await?;
                let (chunk_state, next) = upload_status(&value, &desired.upload_id, total)?;
                if next != offset + count {
                    bail!("scoped upload offset did not match the acknowledged bytes")
                };
                offset = next;
                if !matches!(chunk_state.as_str(), "created" | "uploading" | "complete") {
                    renew_v2_upload(&self.pair_id, &desired, state_path)?;
                    return Err(ApiError {
                        status: 503,
                        code: "sync-upload-expired".into(),
                        message: "upload expired during transfer; a new durable attempt is ready".into(),
                    }
                    .into());
                }
            }
        }
        if verify_local(source, local).is_err() || !same_metadata(&fingerprint_meta(&file.metadata()?)?, local) {
            self.abandon_v2_upload(&desired, state_path).await?;
            return Err(changed_local());
        }
        let payload = json!({"v":2,"scope":scope,"id":desired.upload_id,"expected_file_id":desired.expected_file_id,"expected_revision":desired.expected_revision.to_string()});
        let value = match self.v2_json(Method::POST, "/api/v2/sync/upload/complete", Some(&payload), &[]).await {
            Ok(value) => value,
            Err(error) if api_code(&error) == Some("sync-revision-conflict") => {
                self.abandon_v2_upload(&desired, state_path).await?;
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        if value["v"] != 2
            || value["scope"].as_str() != Some(scope)
            || value["id"].as_str() != Some(desired.upload_id.as_str())
            || value["state"] != "complete"
            || value["object"]["path"].as_str() != Some(relative)
            || value["object"]["deleted"].as_bool() == Some(true)
        {
            bail!("invalid scoped upload completion")
        }
        let published = remote_object(&value["object"], scope)?;
        self.check_remote_namespace(scope, &published)?;
        if published.size != local.size
            || desired.expected_file_id.as_ref().is_some_and(|id| {
                published.file_id.as_ref() != Some(id)
                    || published.revision.is_none_or(|revision| revision <= desired.expected_revision)
            })
        {
            bail!("scoped upload completion identity mismatch")
        }
        clear_state(state_path, MAX_UPLOAD_STATE_BYTES)?;
        // Return the source fingerprint captured before transfer, even if the user
        // edits it while the completion response is in flight.
        Ok(published)
    }

    async fn rename_v2(&mut self, scope: &str, info: &RemoteInfo, destination: &str) -> Result<RemoteInfo> {
        self.check_remote_namespace(scope, info)?;
        strict_path(destination)?;
        let (id, revision) = transfer_precondition(Some(info), scope)?;
        let value=self.v2_json(Method::POST,"/api/v2/sync/rename",Some(&json!({"v":2,"scope":scope,"file_id":id,"expected_revision":revision.to_string(),"new_path":destination})),&[]).await?;
        let result = remote_object(&value, scope)?;
        self.check_remote_namespace(scope, &result)?;
        if result.file_id != info.file_id
            || value["path"].as_str() != Some(destination)
            || value["deleted"].as_bool() == Some(true)
        {
            bail!("invalid scoped rename response")
        };
        Ok(result)
    }
    async fn delete_v2(&mut self, scope: &str, info: &RemoteInfo) -> Result<()> {
        self.check_remote_namespace(scope, info)?;
        let (id, revision) = transfer_precondition(Some(info), scope)?;
        let value = self
            .v2_json(
                Method::POST,
                "/api/v2/sync/delete",
                Some(&json!({"v":2,"scope":scope,"file_id":id,"expected_revision":revision.to_string()})),
                &[],
            )
            .await?;
        let result = remote_object(&value, scope)?;
        self.check_remote_namespace(scope, &result)?;
        if result.file_id != info.file_id || value["deleted"] != true {
            bail!("invalid scoped delete response")
        };
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DownloadResume {
    version: u8,
    server: String,
    scope: String,
    relative: String,
    file_id: String,
    revision: i64,
    size: u64,
    etag: String,
    committed: u64,
    sha256: String,
    ready: bool,
    expected_local: Option<LocalFingerprint>,
    preserve: bool,
    #[serde(default)]
    download_inode: Option<(u64, u64)>,
}
fn validate_download_record(state: &DownloadResume, server: &str, scope: &str) -> Result<()> {
    let digest =
        |value: &str| value.len() == 64 && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if state.version != 2
        || state.server != server
        || state.scope != scope
        || !valid_file_id(scope, &state.file_id)
        || state.revision < 1
        || state.size > i64::MAX as u64
        || state.committed > state.size
        || state.ready && state.committed != state.size
        || !digest(&state.sha256)
        || state.etag.len() < 2
        || state.etag.len() > 256
        || !state.etag.starts_with('"')
        || !state.etag.ends_with('"')
        || state.etag.chars().any(char::is_control)
        || state.expected_local.as_ref().is_some_and(|local| local.size < 0 || !digest(&local.sha256))
    {
        bail!("scoped download journal identity mismatch")
    }
    strict_path(&state.relative)?;
    Ok(())
}
fn download_state_key(server: &str, scope: &str, relative: &str, info: &RemoteInfo) -> Result<String> {
    Ok(digest_hex(&Sha256::digest(serde_json::to_vec(&(server, scope, relative, info))?)))
}
fn hash_prefix(file: &mut File, length: u64) -> Result<Sha256> {
    use std::io::Seek;
    file.seek(io::SeekFrom::Start(0))?;
    let mut hash = Sha256::new();
    let mut left = length;
    let mut bytes = vec![0u8; 128 * 1024];
    while left > 0 {
        let count = (left as usize).min(bytes.len());
        let n = file.read(&mut bytes[..count])?;
        if n == 0 {
            bail!("sync partial is shorter than its durable checkpoint")
        };
        hash.update(&bytes[..n]);
        left -= n as u64;
    }
    Ok(hash)
}
fn set_remote_mtime(file: &File, nanoseconds: i64) -> Result<()> {
    let delta = Duration::from_nanos(nanoseconds.unsigned_abs());
    let time = if nanoseconds < 0 { UNIX_EPOCH.checked_sub(delta) } else { UNIX_EPOCH.checked_add(delta) }
        .context("invalid remote mtime")?;
    file.set_times(FileTimes::new().set_modified(time))?;
    Ok(())
}
pub(super) fn preserve_local(source: &Path, destination: &Path) -> Result<PathBuf> {
    // A hard link preserves the displaced inode as well as its bytes. A writer
    // that still holds the old file open therefore writes to the conflict copy.
    for _ in 0..16 {
        let conflict = conflict_path(
            destination,
            Some(&format!("{}-{}", Local::now().format("%Y%m%d-%H%M%S"), &Uuid::new_v4().simple().to_string()[..8])),
        );
        match fs::hard_link(source, &conflict) {
            Ok(()) => {
                File::open(source)?.sync_all()?;
                fsync_state_dir(conflict.parent().context("invalid local conflict parent")?)?;
                return Ok(conflict);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error).context("could not preserve a concurrent local edit"),
        }
    }
    bail!("could not reserve local conflict path")
}
#[cfg(target_os = "linux")]
fn exchange_local(a: &Path, b: &Path) -> Result<bool> {
    use std::os::unix::ffi::OsStrExt;
    let a = std::ffi::CString::new(a.as_os_str().as_bytes())?;
    let b = std::ffi::CString::new(b.as_os_str().as_bytes())?;
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if result == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if matches!(error.raw_os_error(), Some(libc::ENOSYS) | Some(libc::EINVAL) | Some(libc::EOPNOTSUPP)) {
        return Ok(false);
    }
    Err(error.into())
}
#[cfg(not(target_os = "linux"))]
fn exchange_local(_a: &Path, _b: &Path) -> Result<bool> {
    Ok(false)
}
fn unlink_partial(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => fs::remove_file(path)?,
        Ok(_) => bail!("invalid sync partial"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    };
    fsync_state_dir(path.parent().context("invalid sync partial parent")?)
}
fn published_download_fingerprint(path: &Path, downloaded: &LocalFingerprint) -> Result<LocalFingerprint> {
    let published = fingerprint(path, Some(downloaded))?;
    if !same_content(&published, downloaded) {
        return Err(changed_local());
    };
    Ok(published)
}
fn finish_create_only_download(
    partial: &Path,
    destination: &Path,
    metadata_path: &Path,
    downloaded: &LocalFingerprint,
) -> Result<LocalFingerprint> {
    fs::hard_link(partial, destination)
        .context("local destination appeared during download; existing file and ready download retained")?;
    File::open(destination)?.sync_all()?;
    fsync_state_dir(destination.parent().context("invalid local destination parent")?)?;
    let published = published_download_fingerprint(destination, downloaded)?;
    unlink_partial(partial)?;
    clear_state(metadata_path, MAX_UPLOAD_STATE_BYTES)?;
    Ok(published)
}
fn publish_download(
    root: &Path,
    state_dir: &Path,
    partial: &Path,
    metadata_path: &Path,
    state: &DownloadResume,
) -> Result<LocalFingerprint> {
    publish_download_with_exchange(root, state_dir, partial, metadata_path, state, exchange_local)
}
fn publish_download_with_exchange(
    root: &Path,
    state_dir: &Path,
    partial: &Path,
    metadata_path: &Path,
    state: &DownloadResume,
    exchange: fn(&Path, &Path) -> Result<bool>,
) -> Result<LocalFingerprint> {
    let destination = ensure_local_parent(root, &state.relative)?;
    let downloaded = fingerprint(partial, None)?;
    // A displaced inode can coincidentally contain the exact downloaded bytes.
    // Its old descriptor still needs retention, so content equality alone is
    // insufficient evidence that the partial is the originally received file.
    #[cfg(target_os = "linux")]
    let original_partial = state
        .download_inode
        .is_some_and(|(device, inode)| downloaded.device == Some(device) && downloaded.inode == Some(inode));
    #[cfg(not(target_os = "linux"))]
    let original_partial = true; // This platform never exchanges the partial inode.
    if !original_partial || downloaded.size != state.size as i64 || downloaded.sha256 != state.sha256 {
        // The ready journal was durable before an atomic exchange. A different
        // inode at the partial path may be the displaced local file after a crash.
        let actual = fingerprint(&destination, None).ok();
        retained_history::retain(state_dir, &state.relative, partial)?;
        let conflict = preserve_local(partial, &destination)?;
        println!("{:>8} {}", "CONFLICT", local_relative(root, &conflict)?);
        unlink_partial(partial)?;
        clear_state(metadata_path, MAX_UPLOAD_STATE_BYTES)?;
        if let Some(actual) = actual.filter(|actual| actual.size == state.size as i64 && actual.sha256 == state.sha256)
        {
            return Ok(actual);
        }
        return Err(changed_local());
    }
    let existing = match fs::symlink_metadata(&destination) {
        Ok(_) => Some(fingerprint(&destination, state.expected_local.as_ref())?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    if existing.as_ref().is_some_and(|actual| same_content(actual, &downloaded)) {
        unlink_partial(partial)?;
        clear_state(metadata_path, MAX_UPLOAD_STATE_BYTES)?;
        return Ok(existing.unwrap());
    }
    if existing.is_none() {
        // Create-only publication prevents a file that appeared during the
        // download from being replaced without preserving it.
        return finish_create_only_download(partial, &destination, metadata_path, &downloaded);
    }
    let before = existing.unwrap();
    local_target(root, &state.relative)?;
    if exchange(partial, &destination)? {
        fsync_state_dir(destination.parent().unwrap())?;
        fsync_state_dir(state_dir)?;
        let displaced = fingerprint(partial, None)?;
        // Even an unchanged inode may have a writer holding it open. Give it a
        // durable private name before removing the former download staging name.
        retained_history::retain(state_dir, &state.relative, partial)?;
        let expected = state.expected_local.as_ref();
        if state.preserve || expected.is_none_or(|expected| !same_content(expected, &displaced)) {
            let conflict = preserve_local(partial, &destination)?;
            println!("{:>8} {}", "CONFLICT", local_relative(root, &conflict)?);
        }
        let published = published_download_fingerprint(&destination, &downloaded)?;
        unlink_partial(partial)?;
        clear_state(metadata_path, MAX_UPLOAD_STATE_BYTES)?;
        Ok(published)
    } else {
        // A durable no-replace staging operation preserves the actual prior
        // inode. Never use verify-then-overwrite rename on this fallback path.
        if state.preserve || state.expected_local.as_ref().is_none_or(|expected| !same_content(expected, &before)) {
            let conflict = preserve_local(&destination, &destination)?;
            println!("{:>8} {}", "CONFLICT", local_relative(root, &conflict)?);
        }
        local_deletion::delete(root, state_dir, &state.server, &state.scope, &state.relative, &before)?;
        // The ready journal was fsynced before staging. Recovery completes it
        // before the next feed, including a crash while the path is absent.
        finish_create_only_download(partial, &destination, metadata_path, &downloaded)
    }
}

impl ShnasClient {
    async fn download_v2(
        &mut self,
        scope: &str,
        info: &RemoteInfo,
        root: &Path,
        relative: &str,
        expected_local: Option<&LocalFingerprint>,
        preserve: bool,
        state_dir: &Path,
    ) -> Result<LocalFingerprint> {
        self.check_remote_namespace(scope, info)?;
        local_target(root, relative)?;
        let key = download_state_key(&self.base, scope, relative, info)?;
        let partial = state_dir.join(format!("download-{key}.part"));
        let metadata_path = state_dir.join(format!("download-{key}.json"));
        let file_id = info.file_id.as_deref().unwrap();
        let revision = info.revision.unwrap();
        let etag = info.etag.as_deref().unwrap();
        let total = info.size as u64;
        let mut state = DownloadResume {
            version: 2,
            server: self.base.clone(),
            scope: scope.into(),
            relative: relative.into(),
            file_id: file_id.into(),
            revision,
            size: total,
            etag: etag.into(),
            committed: 0,
            sha256: digest_hex(&Sha256::digest([])),
            ready: false,
            expected_local: expected_local.cloned(),
            preserve,
            download_inode: None,
        };
        if let Some(bytes) = read_state(&metadata_path, MAX_UPLOAD_STATE_BYTES)? {
            let saved: DownloadResume = serde_json::from_slice(&bytes).context("invalid sync download checkpoint")?;
            validate_download_record(&saved, &self.base, scope)?;
            self.check_namespace_id(scope, &saved.file_id)?;
            if saved.version != 2
                || saved.server != self.base
                || saved.scope != scope
                || saved.relative != relative
                || saved.file_id != file_id
                || saved.revision != revision
                || saved.size != total
                || saved.etag != etag
                || saved.committed > total
                || saved.sha256.len() != 64
                || !saved.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || saved.ready && saved.committed != total
            {
                bail!("scoped download identity mismatch")
            }
            state = saved;
        }
        if state.ready {
            // This includes a crash after exchange: finish preserving the actual
            // displaced inode before starting another transfer.
            if fs::symlink_metadata(&partial).is_ok() {
                return publish_download(root, state_dir, &partial, &metadata_path, &state);
            }
            let destination = local_target(root, relative)?;
            if let Ok(actual) = fingerprint(&destination, None) {
                if actual.size == total as i64 && actual.sha256 == state.sha256 {
                    clear_state(&metadata_path, MAX_UPLOAD_STATE_BYTES)?;
                    return Ok(actual);
                }
            }
            clear_state(&metadata_path, MAX_UPLOAD_STATE_BYTES)?;
            return Err(changed_local());
        }
        let before = state_path_meta(&partial, total)?;
        let mut options = File::options();
        options.read(true).write(true);
        if before.is_none() {
            options.create_new(true);
        }
        #[cfg(unix)]
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        let mut output = options.open(&partial)?;
        validate_state_file_meta(&output.metadata()?, total)?;
        #[cfg(unix)]
        if let Some(before) = before.as_ref() {
            let after = output.metadata()?;
            if before.dev() != after.dev() || before.ino() != after.ino() {
                bail!("sync partial identity changed")
            }
        }
        if output.metadata()?.len() < state.committed {
            bail!("sync partial is shorter than its durable checkpoint")
        }
        output.set_len(state.committed)?;
        let mut hash = hash_prefix(&mut output, state.committed)?;
        if digest_hex(&hash.clone().finalize()) != state.sha256 {
            bail!("sync partial checksum mismatch; authoritative checkpoint was not advanced")
        }
        let revision_text = revision.to_string();
        let query = [("v", "2"), ("scope", scope), ("expected_revision", revision_text.as_str())];
        let path = format!("/api/v2/sync/download/{file_id}");
        let head = state.committed == total && total > 0;
        let mut request = self
            .client
            .request(if head { Method::HEAD } else { Method::GET }, self.api_url(&path, &query)?)
            .header(ACCEPT, "application/octet-stream")
            .header("Accept-Encoding", "identity")
            .header(IF_MATCH, etag)
            .timeout(Duration::from_secs(900));
        if let Some(token) = self.bearer_token.as_deref() {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(cookie) = self.cookie_header() {
            request = request.header(COOKIE, cookie);
        }
        if !head && state.committed > 0 {
            request = request.header("Range", format!("bytes={}-", state.committed)).header("If-Range", etag);
        }
        let response = request.send().await.map_err(|error| anyhow!("network error: {error}"))?;
        self.absorb_cookies(&response);
        if !response.status().is_success() {
            return Err(scoped_download_error(response).await);
        }
        if response.headers().get("etag").and_then(|h| h.to_str().ok()) != Some(etag) {
            bail!("sync-revision-conflict")
        }
        if head {
            validate_download_head(&response, total, etag)?;
        } else {
            let expected_status =
                if state.committed > 0 { reqwest::StatusCode::PARTIAL_CONTENT } else { reqwest::StatusCode::OK };
            if response.status() != expected_status {
                bail!("server did not honor the scoped download range")
            }
            if state.committed > 0 {
                let expected = format!("bytes {}-{}/{total}", state.committed, total - 1);
                if response.headers().get("content-range").and_then(|h| h.to_str().ok()) != Some(expected.as_str()) {
                    bail!("invalid scoped download Content-Range")
                }
            }
            if response.content_length().is_some_and(|n| n != total - state.committed) {
                bail!("scoped download length mismatch")
            }
            save_json(&metadata_path, &state, MAX_UPLOAD_STATE_BYTES, ".download.")?;
            let mut stream = response.bytes_stream();
            let start = Instant::now();
            let initial = state.committed;
            let mut written = initial;
            let mut checkpoint = initial;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|error| anyhow!("network error: {error}"))?;
                if written.checked_add(chunk.len() as u64).is_none_or(|end| end > total) {
                    bail!("sync download exceeded the expected size")
                }
                output.write_all(&chunk)?;
                hash.update(&chunk);
                written += chunk.len() as u64;
                throttle_transfer(self.bandwidth_bps, start, written - initial).await;
                if written - checkpoint >= DOWNLOAD_CHECKPOINT_BYTES {
                    output.flush()?;
                    output.sync_all()?;
                    state.committed = written;
                    state.sha256 = digest_hex(&hash.clone().finalize());
                    save_json(&metadata_path, &state, MAX_UPLOAD_STATE_BYTES, ".download.")?;
                    checkpoint = written;
                }
            }
            if written != total {
                bail!("sync-download-incomplete")
            }
            output.flush()?;
            output.sync_all()?;
            state.committed = written;
            state.sha256 = digest_hex(&hash.finalize());
            save_json(&metadata_path, &state, MAX_UPLOAD_STATE_BYTES, ".download.")?;
            // A source can be modified in place while a GET is streaming. The
            // same revision must still describe its inode/mtime/ctime afterwards.
            let mut probe = self
                .client
                .request(Method::HEAD, self.api_url(&path, &query)?)
                .header(ACCEPT, "application/octet-stream")
                .header("Accept-Encoding", "identity")
                .header(IF_MATCH, etag)
                .timeout(Duration::from_secs(120));
            if let Some(token) = self.bearer_token.as_deref() {
                probe = probe.header(AUTHORIZATION, format!("Bearer {token}"));
            }
            if let Some(cookie) = self.cookie_header() {
                probe = probe.header(COOKIE, cookie);
            }
            let checked = probe.send().await.map_err(|error| anyhow!("network error: {error}"))?;
            self.absorb_cookies(&checked);
            if !checked.status().is_success() {
                return Err(scoped_download_error(checked).await);
            }
            validate_download_head(&checked, total, etag)?;
        }
        set_remote_mtime(&output, info.modified)?;
        output.sync_all()?;
        #[cfg(target_os = "linux")]
        {
            let metadata = output.metadata()?;
            state.download_inode = Some((metadata.dev(), metadata.ino()));
        }
        state.ready = true;
        save_json(&metadata_path, &state, MAX_UPLOAD_STATE_BYTES, ".download.")?;
        drop(output);
        publish_download(root, state_dir, &partial, &metadata_path, &state)
    }
}

fn validate_download_head(response: &Response, total: u64, etag: &str) -> Result<()> {
    // For HEAD, reqwest's body length is zero even when Content-Length describes
    // the complete representation. Validate the representation header directly.
    let length = response
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    if response.status() != reqwest::StatusCode::OK
        || length != Some(total)
        || response.headers().get("etag").and_then(|value| value.to_str().ok()) != Some(etag)
    {
        bail!("invalid sync download HEAD")
    };
    Ok(())
}

async fn scoped_download_error(response: Response) -> anyhow::Error {
    // HEAD has no JSON error body. These statuses mean the specifically named,
    // previously observed revision can no longer be served; refresh the feed.
    if matches!(response.status().as_u16(), 404 | 409 | 412) {
        return ApiError {
            status: 409,
            code: "sync-revision-conflict".into(),
            message: "remote file changed during download; refresh the feed before retrying".into(),
        }
        .into();
    }
    ShnasClient::decode_error(response).await.into()
}
