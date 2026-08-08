use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use chrono::Local;
use futures_util::StreamExt;
use reqwest::{
    header::{ACCEPT, AUTHORIZATION, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, SET_COOKIE},
    Client, Method, Response,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    env,
    fs::{self, File, FileTimes},
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;
use url::Url;
use uuid::Uuid;
use walkdir::WalkDir;

const MANIFEST_NAME: &str = ".shnas-sync.json";
const MANIFEST_VERSION: i64 = 1;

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
}

impl FileRecord {
    fn truthy(&self) -> bool {
        self.local_size.is_some()
            || self.local_mtime_ns.is_some()
            || self.remote_size.is_some()
            || self.remote_modified.is_some()
    }
}

#[derive(Clone, Copy, Debug)]
struct LocalInfo {
    size: i64,
    mtime_ns: i64,
}

#[derive(Clone, Copy, Debug)]
struct RemoteInfo {
    size: i64,
    modified: i64,
}

#[derive(Debug)]
struct SyncArgs {
    server: String,
    username: String,
    password: Option<String>,
    totp: String,
    scope: String,
    remote_path: String,
    local: PathBuf,
    direction: String,
    delete: bool,
    dry_run: bool,
    insecure: bool,
    once: bool,
    interval: u64,
}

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
    let bytes = match fs::read(path) {
        Ok(v) => v,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => bail!("cannot read {}: {error}", path.display()),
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
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::Builder::new()
        .prefix(&format!(".{MANIFEST_NAME}."))
        .tempfile_in(parent)?;
    let value = json!({"version": MANIFEST_VERSION, "files": files});
    serde_json::to_writer_pretty(&mut temporary, &value)?;
    temporary.write_all(b"\n")?;
    temporary.flush()?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn local_files(root: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let root = root
        .canonicalize()
        .with_context(|| format!("local folder does not exist: {}", root.display()))?;
    if !root.is_dir() {
        bail!("local folder does not exist: {}", root.display());
    }
    let mut result = BTreeMap::new();
    for entry in WalkDir::new(&root).follow_links(false).into_iter() {
        let entry = entry?;
        if entry.depth() == 0 || entry.file_type().is_symlink() || !entry.file_type().is_file() {
            continue;
        }
        if entry.file_name() == MANIFEST_NAME {
            continue;
        }
        result.insert(local_relative(&root, entry.path())?, entry.path().to_path_buf());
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
    let Some(previous) = previous else { return true };
    previous.local_size != Some(current.size) || previous.local_mtime_ns != Some(current.mtime_ns)
}

fn remote_changed(previous: Option<&FileRecord>, current: RemoteInfo) -> bool {
    let Some(previous) = previous else { return true };
    previous.remote_size != Some(current.size)
        || previous.remote_modified != Some(current.modified)
}

fn copy_conflict(path: &Path) -> Result<PathBuf> {
    let destination = conflict_path(path, None);
    let metadata = fs::metadata(path)?;
    fs::copy(path, &destination)?;
    fs::set_permissions(&destination, metadata.permissions())?;
    let times = FileTimes::new()
        .set_accessed(metadata.accessed()?)
        .set_modified(metadata.modified()?);
    File::options().write(true).open(&destination)?.set_times(times)?;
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
    csrf: String,
    cookies: BTreeMap<String, String>,
    client: Client,
    dav_auth: String,
}

impl ShnasClient {
    fn new(base: &str, username: String, password: String, insecure: bool) -> Result<Self> {
        let base = base.trim_end_matches('/').to_owned();
        let parsed = Url::parse(&base).map_err(|_| anyhow!("--server must be an http(s) URL"))?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            bail!("--server must be an http(s) URL");
        }
        let client = Client::builder()
            .danger_accept_invalid_certs(insecure && parsed.scheme() == "https")
            .build()?;
        let token = B64.encode(format!("{username}:{password}"));
        Ok(Self {
            base,
            username,
            password,
            csrf: String::new(),
            cookies: BTreeMap::new(),
            client,
            dav_auth: format!("Basic {token}"),
        })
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
        if let Some(cookie) = self.cookie_header() {
            request = request.header(COOKIE, cookie);
        }
        if matches!(method, Method::POST | Method::PUT | Method::PATCH | Method::DELETE)
            && path.starts_with("/api/")
        {
            request = request.header("X-CSRF-Token", &self.csrf);
        }
        if let Some(payload) = payload {
            request = request.header(CONTENT_TYPE, "application/json").json(payload);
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
                let message = String::from_utf8_lossy(&payload[..payload.len().min(200)]).into_owned();
                return ApiError { status, code: "http-error".into(), message };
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
            ApiError { status, code, message }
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
        let body = self.api_response(method, path, payload, query).await?.bytes().await?;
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

    async fn remote_files(&mut self, scope: &str, path: &str) -> Result<BTreeMap<String, RemoteInfo>> {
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
                if item.get("directory").and_then(Value::as_bool).unwrap_or(false) {
                    pending.push(child);
                } else {
                    files.insert(
                        child,
                        RemoteInfo {
                            size: item.get("size").and_then(Value::as_i64).unwrap_or(0),
                            modified: item.get("modified").and_then(Value::as_i64).unwrap_or(0),
                        },
                    );
                }
            }
        }
        Ok(files)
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
            while let Some(chunk) = stream.next().await {
                output.write_all(&chunk?).await?;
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
        Ok(if path.is_empty() { prefix } else { format!("{prefix}/{path}") })
    }

    async fn dav_request(&self, method: Method, path: &str, source: Option<&Path>) -> Result<u16> {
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
        if let Some(source) = source {
            let file = tokio::fs::File::open(source).await?;
            request = request.body(reqwest::Body::wrap_stream(ReaderStream::new(file)));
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
            if let Err(error) = self.dav_request(Method::from_bytes(b"MKCOL")?, &resource, None).await {
                let status = error.downcast_ref::<ApiError>().map(|e| e.status);
                if !matches!(status, Some(405 | 409)) {
                    return Err(error);
                }
            }
            created.insert(marker);
        }
        Ok(())
    }

    async fn upload(
        &self,
        scope: &str,
        relative: &str,
        source: &Path,
        created: &mut HashSet<(String, String)>,
    ) -> Result<()> {
        let parent = relative.rsplit_once('/').map(|v| v.0).unwrap_or("");
        self.ensure_dav_folder(scope, parent, created).await?;
        let resource = Self::dav_resource(scope, relative)?;
        self.dav_request(Method::PUT, &resource, Some(source)).await?;
        Ok(())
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
) -> Result<()> {
    let root = root
        .canonicalize()
        .with_context(|| format!("local folder does not exist: {}", root.display()))?;
    if !root.is_dir() {
        bail!("local folder does not exist: {}", root.display());
    }
    let remote_root = normalize_remote_path(remote_root)?;
    let manifest_path = root.join(MANIFEST_NAME);
    let previous = load_manifest(&manifest_path)?;
    let local = local_files(&root)?;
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

    if !remote_root.is_empty() && matches!(direction, "push" | "two-way") && !dry_run {
        client
            .ensure_dav_folder(scope, &remote_root, &mut HashSet::new())
            .await?;
    }
    let remote = match client.remote_files(scope, &remote_root).await {
        Ok(files) => relative_remote(files, &remote_root),
        Err(error) if api_status(&error) == Some(404) && direction != "pull" => BTreeMap::new(),
        Err(error) => return Err(error),
    };
    let all_paths: BTreeSet<String> = local.keys().chain(remote.keys()).cloned().collect();
    let mut created_folders = HashSet::new();

    let announce = |action: &str, relative: &str| {
        println!("{action:>8} {relative}");
    };

    for relative in all_paths {
        let local_path = local.get(&relative);
        let remote_info = remote.get(&relative).copied();
        let old = previous.get(&relative);
        let old_truthy = old.is_some_and(FileRecord::truthy);
        let local_info = local_path.map(|path| local_state(path)).transpose()?;

        match (local_path, remote_info) {
            (Some(local_path), Some(remote_info)) => {
                let local_changed_now = file_changed(old, local_info.context("missing local state")?);
                let remote_changed_now = remote_changed(old, remote_info);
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
                            client.download(scope, &remote_name(&relative), local_path).await?;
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
                        client.download(scope, &remote_name(&relative), local_path).await?;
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
                            )
                            .await?;
                    }
                } else if old_truthy && remote_changed_now {
                    announce("DOWNLOAD", &relative);
                    if !dry_run {
                        client.download(scope, &remote_name(&relative), local_path).await?;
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
                        client.download(scope, &remote_name(&relative), local_path).await?;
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
                    && !remote_changed(old, remote_info)
                {
                    announce("DELETE", &relative);
                    if !dry_run {
                        client.delete_remote(scope, &remote_name(&relative)).await?;
                    }
                } else if matches!(direction, "pull" | "two-way") {
                    let destination = remote_path_to_local(&root, &relative)?;
                    announce("DOWNLOAD", &relative);
                    if !dry_run {
                        if let Some(parent) = destination.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        client
                            .download(scope, &remote_name(&relative), &destination)
                            .await?;
                    }
                } else if delete && old_truthy {
                    announce("DELETE", &relative);
                    if !dry_run {
                        client.delete_remote(scope, &remote_name(&relative)).await?;
                    }
                }
            }
            (None, None) => {}
        }
    }

    if dry_run {
        return Ok(());
    }

    let final_local = local_files(&root)?;
    let final_remote = relative_remote(client.remote_files(scope, &remote_root).await?, &remote_root);
    let mut files = BTreeMap::new();
    for relative in final_local.keys().filter(|name| final_remote.contains_key(*name)) {
        let local_info = local_state(&final_local[relative])?;
        let remote_info = final_remote[relative];
        files.insert(
            relative.clone(),
            FileRecord {
                local_size: Some(local_info.size),
                local_mtime_ns: Some(local_info.mtime_ns),
                remote_size: Some(remote_info.size),
                remote_modified: Some(remote_info.modified),
            },
        );
    }
    save_manifest(&manifest_path, &files)?;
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

fn option_value(args: &[String], index: &mut usize, raw: &str, name: &str) -> Result<Option<String>> {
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
    println!("usage: shnas sync --local FOLDER [--server URL] [--username USER] [--totp CODE]");
    println!("                  [--scope SCOPE] [--remote-path PATH]");
    println!("                  [--direction pull|push|two-way] [--delete] [--dry-run]");
    println!("                  [--insecure] [--once] [--interval SECONDS]");
}

fn parse_args(args: Vec<String>) -> Result<Option<SyncArgs>> {
    let mut parsed = SyncArgs {
        server: env::var("SHNAS_SERVER").unwrap_or_default(),
        username: env::var("SHNAS_USERNAME").unwrap_or_default(),
        password: None,
        totp: env::var("SHNAS_TOTP").unwrap_or_default(),
        scope: "home".into(),
        remote_path: String::new(),
        local: PathBuf::new(),
        direction: "two-way".into(),
        delete: false,
        dry_run: false,
        insecure: false,
        once: false,
        interval: 0,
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
        } else if let Some(value) = option_value(&args, &mut index, raw, "--password")? {
            parsed.password = Some(value);
        } else if let Some(value) = option_value(&args, &mut index, raw, "--totp")? {
            parsed.totp = value;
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
        } else if let Some(value) = option_value(&args, &mut index, raw, "--interval")? {
            parsed.interval = value.parse().map_err(|_| anyhow!("invalid --interval"))?;
        } else {
            match raw.as_str() {
                "--delete" => parsed.delete = true,
                "--dry-run" => parsed.dry_run = true,
                "--insecure" => parsed.insecure = true,
                "--once" => parsed.once = true,
                _ => bail!("unrecognized argument: {raw}"),
            }
        }
        index += 1;
    }
    if parsed.server.is_empty() {
        bail!("--server or SHNAS_SERVER is required");
    }
    if parsed.local.as_os_str().is_empty() {
        bail!("the following arguments are required: --local");
    }
    if parsed.interval > 0 && parsed.interval < 10 {
        bail!("--interval must be at least 10 seconds");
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

async fn run_inner(args: Vec<String>) -> Result<()> {
    let Some(mut args) = parse_args(args)? else { return Ok(()) };
    if args.username.is_empty() {
        args.username = prompt("shNAS username: ")?;
    }
    let password = match args.password.take() {
        Some(password) => password,
        None => match env::var("SHNAS_PASSWORD") {
            Ok(password) if !password.is_empty() => password,
            _ => prompt("shNAS password: ")?,
        },
    };
    let scope = if args.scope.starts_with("team:") {
        args.scope.clone()
    } else {
        normalize_remote_path(&args.scope)?
    };
    loop {
        let mut client = ShnasClient::new(&args.server, args.username.clone(), password.clone(), args.insecure)?;
        client.login(&args.totp).await?;
        run_sync(
            &mut client,
            &args.local,
            &scope,
            &args.direction,
            args.delete,
            args.dry_run,
            &args.remote_path,
        )
        .await?;
        if args.interval == 0 || args.once {
            break;
        }
        tokio::time::sleep(Duration::from_secs(args.interval)).await;
    }
    Ok(())
}

pub async fn run(args: Vec<String>) -> Result<()> {
    run_inner(args).await
}
