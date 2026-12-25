use crate::{
    antivirus::CleanArtifact, auth::SessionUser, config::Config, content_identity, files, http_clients, media,
    mutations, names, paths,
};
use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use futures_util::StreamExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;

const THUMB_EDGE: u32 = 320;
/// How large a finished picture may be.
const THUMB_MAX_IMAGE: u64 = 64 * 1024 * 1024;
const THUMB_MAX_VIDEO: u64 = 8 * 1024 * 1024 * 1024;
/// What the player reads at most.
const SUBTITLE_MAX: u64 = 4 * 1024 * 1024;
const DOC_MAX: u64 = 256 * 1024 * 1024;
const ARCHIVE_MAX_ENTRIES: usize = 20_000;
const ARCHIVE_MAX_BYTES: u64 = 20 * 1024 * 1024 * 1024;
const ARCHIVE_MEMBER_MAX: u64 = 2 * 1024 * 1024 * 1024;

fn office_suffixes() -> HashSet<&'static str> {
    [
        "doc", "docx", "odt", "rtf", "dot", "dotx", "wps", "pages", "xls", "xlsx", "ods", "xlsm", "csv", "tsv",
        "numbers", "ppt", "pptx", "odp", "pps", "ppsx", "key",
    ]
    .into_iter()
    .collect()
}
fn image_suffixes() -> HashSet<&'static str> {
    [
        "psd", "psb", "ai", "eps", "ps", "xps", "ttf", "otf", "dng", "cr2", "cr3", "nef", "arw", "orf", "rw2", "raf",
        "pef", "srw", "dcr", "x3f", "svg", "ico", "tga", "pcx", "xcf", "dds", "exr", "hdr", "jp2", "j2k", "tif",
        "tiff", "heic", "heif",
    ]
    .into_iter()
    .collect()
}
fn text_thumb_suffixes() -> HashSet<&'static str> {
    [
        "txt", "md", "log", "csv", "tsv", "json", "yml", "yaml", "xml", "ini", "conf", "toml", "sql", "js", "mjs",
        "ts", "py", "java", "c", "cc", "cpp", "h", "hpp", "go", "rs", "rb", "php", "sh", "bash", "css", "html", "htm",
        "tex",
    ]
    .into_iter()
    .collect()
}
fn archive_suffixes() -> HashSet<&'static str> {
    [
        "zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "iso", "cab", "lzh", "cbz", "cbr", "jar",
        "war", "apk", "lz4", "zst", "arj", "z",
    ]
    .into_iter()
    .collect()
}
fn local_archive_suffixes() -> HashSet<&'static str> {
    ["zip", "cbz", "jar", "war", "apk"].into_iter().collect()
}
/// Who makes the small picture of such a file: this server, or the document service. That one reads
/// more kinds of raw and layered pictures, so they go there when it is installed.
fn thumbnail_is_local(ext: &str) -> Result<bool> {
    let delegated = office_suffixes().contains(ext)
        || image_suffixes().contains(ext)
        || text_thumb_suffixes().contains(ext)
        || ext == "pdf";
    if media::makes_thumbnail(ext) && !(matches!(ext, "dng" | "tif" | "tiff") && docrender_enabled()) {
        return Ok(true);
    }
    if !delegated {
        bail!("unsupported-media")
    }
    Ok(false)
}
fn thumbnail_source_max(ext: &str) -> u64 {
    if media::is_video(ext) { THUMB_MAX_VIDEO } else { DOC_MAX }
}
/// Files no picture could be made of, by the name the picture would have had, which stands for this
/// version of the file, with the answer and how long it holds. A damaged film would otherwise be
/// tried again at every visit of its folder. A timeout may be the fault of a busy server.
type Unreadable = std::collections::HashMap<PathBuf, (std::time::Instant, &'static str)>;
static UNREADABLE: std::sync::LazyLock<std::sync::Mutex<Unreadable>> = std::sync::LazyLock::new(Default::default);
fn unreadable(cached: &Path) -> Option<&'static str> {
    let known = UNREADABLE.lock().unwrap_or_else(|e| e.into_inner());
    known.get(cached).filter(|(until, _)| *until > std::time::Instant::now()).map(|(_, answer)| *answer)
}
fn remember_unreadable(cached: &Path, error: &anyhow::Error) {
    let (answer, seconds) = match error.to_string().as_str() {
        "thumbnail-failed" => ("thumbnail-failed", 600),
        "render-timeout" => ("render-timeout", 60),
        _ => return,
    };
    let now = std::time::Instant::now();
    let mut known = UNREADABLE.lock().unwrap_or_else(|e| e.into_inner());
    if known.len() >= 4096 {
        known.retain(|_, (until, _)| *until > now);
        if known.len() >= 4096 {
            known.clear();
        }
    }
    known.insert(cached.to_path_buf(), (now + std::time::Duration::from_secs(seconds), answer));
}
/// Photos of a phone that few browsers show. This server converts them itself, so photos are whole
/// on a NAS without the document service.
fn phone_photo(ext: &str) -> bool {
    matches!(ext, "heic" | "heif")
}
const PHOTO_EDGE: u32 = 2048;
fn suffix(path: &Path) -> String {
    path.extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase()
}
// Preview is an optional capability. The base URL comes from an installed viewer
// app when one is present, and otherwise from the legacy environment variables so
// an appliance that predates the app store keeps working across the upgrade.
fn docrender_base() -> Option<String> {
    let config = crate::config::current();
    crate::apps::service_url(
        config.as_ref(),
        "documents.preview",
        "rhwp",
        &std::env::var("NAS_DOCRENDER_URL").unwrap_or_default(),
    )
}
pub fn docrender_enabled() -> bool {
    docrender_base().is_some() && std::env::var("NAS_DOCRENDER_SECRET").ok().is_some_and(|v| !v.is_empty())
}

async fn docrender_response(endpoint: &str, source: &Path, extra: &[(&str, String)]) -> Result<reqwest::Response> {
    let file = open_regular_nofollow(source)?;
    docrender_open_response(endpoint, file, &suffix(source), extra).await
}
async fn docrender_open_response(
    endpoint: &str,
    file: File,
    file_suffix: &str,
    extra: &[(&str, String)],
) -> Result<reqwest::Response> {
    if !docrender_enabled() {
        bail!("preview-unavailable")
    }
    let url = docrender_base().context("preview-unavailable")? + endpoint;
    let secret = std::env::var("NAS_DOCRENDER_SECRET")?;
    let length = file.metadata()?.len();
    if length == 0 {
        bail!("preview-empty")
    }
    if file_suffix.is_empty() || file_suffix.len() > 12 || !file_suffix.bytes().all(|v| v.is_ascii_alphanumeric()) {
        bail!("unsupported-media")
    }
    let file = tokio::fs::File::from_std(file);
    let timeout = std::time::Duration::from_secs(
        std::env::var("NAS_DOCRENDER_TIMEOUT").ok().and_then(|v| v.parse().ok()).unwrap_or(120),
    );
    let stream = ReaderStream::new(file);
    let body = reqwest::Body::wrap_stream(stream);
    let mut req = http_clients::internal()
        .post(url)
        .timeout(timeout)
        .header("content-type", "application/octet-stream")
        .header("content-length", length)
        .header("x-docrender-auth", secret)
        .header("x-docrender-suffix", format!(".{file_suffix}"))
        .body(body);
    for (k, v) in extra {
        req = req.header(*k, v)
    }
    let res = req.send().await?;
    if res.status().is_success() {
        return Ok(res);
    }
    let status = res.status();
    let error_body = res.bytes().await.unwrap_or_default();
    if status.as_u16() == 504 {
        bail!("preview-timeout")
    };
    if matches!(status.as_u16(), 415 | 422) {
        let code = serde_json::from_slice::<Value>(&error_body)
            .ok()
            .and_then(|v| v["error"].as_str().map(ToOwned::to_owned))
            .unwrap_or_else(|| "preview-unsupported".into());
        bail!("{code}")
    };
    bail!("preview-unavailable")
}
pub async fn extract_text_from_open_file(
    file: File,
    file_suffix: &str,
    length: u64,
    ocr: &crate::document_extract::OcrOptions,
) -> Result<crate::document_extract::TextExtraction> {
    use crate::document_extract::TextExtraction;
    if !docrender_enabled() {
        bail!("fulltext-extractor-unavailable")
    }
    ocr.validate()?;
    if length == 0 {
        bail!("fulltext-empty")
    }
    let suffix = file_suffix.trim_start_matches('.').to_ascii_lowercase();
    if suffix.is_empty() || suffix.len() > 12 || !suffix.chars().all(|c| c.is_ascii_alphanumeric()) {
        bail!("fulltext-unsupported")
    }
    let url = docrender_base().context("fulltext-extractor-unavailable")? + "/render/text";
    let secret = std::env::var("NAS_DOCRENDER_SECRET")?;
    let timeout = std::time::Duration::from_secs(
        std::env::var("NAS_DOCRENDER_TIMEOUT").ok().and_then(|v| v.parse().ok()).unwrap_or(120).clamp(1, 600),
    );
    let max = std::env::var("NAS_FULLTEXT_RESULT_MAX_BYTES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(4 * 1024 * 1024)
        .clamp(64 * 1024, 16 * 1024 * 1024);
    let stream = ReaderStream::new(tokio::fs::File::from_std(file));
    let response = http_clients::internal()
        .post(url)
        .timeout(timeout)
        .header("content-type", "application/octet-stream")
        .header("content-length", length)
        .header("x-docrender-auth", secret)
        .header("x-docrender-suffix", format!(".{suffix}"))
        .header("x-docrender-ocr", if ocr.enabled { "1" } else { "0" })
        .header("x-docrender-ocr-languages", &ocr.languages)
        .header("x-docrender-text-max", max)
        .body(reqwest::Body::wrap_stream(stream))
        .send()
        .await
        .map_err(|error| {
            anyhow::anyhow!(if error.is_timeout() {
                "fulltext-extraction-timeout"
            } else {
                "fulltext-extractor-unavailable"
            })
        })?;
    let status = response.status();
    let response_max = if status.is_success() { TextExtraction::json_limit(max) } else { 8192 };
    let mut data = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(|_| anyhow::anyhow!("fulltext-extractor-unavailable"))?;
        if chunk.len() > response_max.saturating_sub(data.len()) {
            bail!("fulltext-result-too-large")
        }
        data.extend_from_slice(&chunk)
    }
    if !status.is_success() {
        if status.as_u16() == 504 {
            bail!("fulltext-extraction-timeout")
        }
        if status.as_u16() == 503 {
            bail!("fulltext-extractor-unavailable")
        }
        if status.as_u16() == 413 {
            bail!("document-budget-exceeded")
        }
        let value: Value = serde_json::from_slice(&data).unwrap_or(Value::Null);
        let code = value["error"]
            .as_str()
            .filter(|code| {
                matches!(
                    *code,
                    "document-encrypted"
                        | "ocr-disabled"
                        | "document-format-unsupported"
                        | "document-budget-exceeded"
                        | "document-invalid"
                        | "ocr-extract-failed"
                        | "extract-timeout"
                )
            })
            .unwrap_or("fulltext-extraction-failed");
        bail!("{code}")
    }
    let extracted: TextExtraction = serde_json::from_slice(&data).context("fulltext-invalid-response")?;
    extracted.validate(max)?;
    Ok(extracted)
}

async fn docrender_call(endpoint: &str, source: &Path, extra: &[(&str, String)]) -> Result<(String, Vec<u8>)> {
    let res = docrender_response(endpoint, source, extra).await?;
    let ct = res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    let body = res.bytes().await?.to_vec();
    Ok((ct, body))
}
async fn docrender_to_cache(
    endpoint: &str,
    source: &Path,
    extra: &[(&str, String)],
    target: &Path,
    max_bytes: u64,
) -> Result<String> {
    if target.is_file() {
        return Ok(String::new());
    }
    let res = docrender_response(endpoint, source, extra).await?;
    cache_response(res, target, max_bytes).await
}
async fn cache_response(res: reqwest::Response, target: &Path, max_bytes: u64) -> Result<String> {
    let ct = res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    let parent = target.parent().context("preview-cache-parent")?;
    fs::create_dir_all(parent)?;
    let (file, temp) = tempfile::NamedTempFile::new_in(parent)?.into_parts();
    let mut file = tokio::fs::File::from_std(file);
    let mut total = 0u64;
    let mut stream = res.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        total = total.checked_add(chunk.len() as u64).context("preview-result-too-large")?;
        if total > max_bytes {
            bail!("preview-result-too-large")
        }
        file.write_all(&chunk).await?;
    }
    file.sync_all().await?;
    drop(file);
    tokio::fs::rename(&temp, target).await?;
    let parent = parent.to_path_buf();
    tokio::task::spawn_blocking(move || File::open(parent)?.sync_all()).await??;
    Ok(ct)
}

fn cache_path(
    root: &Path,
    prefix: &str,
    relative: &str,
    meta: &fs::Metadata,
    extra: &str,
    suffix: &str,
    content_sha256: Option<&str>,
) -> Result<PathBuf> {
    let identity = content_sha256.map(|digest| format!("sha256:{digest}")).unwrap_or_else(|| {
        format!(
            "path:{relative}\0{}\0{}",
            meta.len(),
            meta.modified()
                .ok()
                .and_then(|v| v.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|v| v.as_nanos())
                .unwrap_or(0)
        )
    });
    let key = hex::encode(Sha256::digest(format!("{prefix}\0{identity}\0{extra}").as_bytes()));
    Ok(mutations::internal_dir(root, if prefix == "thumb" { ".thumbs" } else { ".previews" })?
        .join(format!("{key}.{suffix}")))
}
fn write_reader_cached<R: Read>(target: &Path, reader: &mut R, expected: u64, max_bytes: u64) -> Result<()> {
    if target.is_file() {
        return Ok(());
    }
    if expected > max_bytes {
        bail!("archive-member-too-large")
    }
    let parent = target.parent().context("preview-cache-parent")?;
    fs::create_dir_all(parent)?;
    let tmp = target.with_file_name(format!(
        ".{}.{}.tmp",
        target.file_name().unwrap_or_default().to_string_lossy(),
        crate::security::random_token(8)
    ));
    let mut f = OpenOptions::new().write(true).create_new(true).mode(0o640).open(&tmp)?;
    let copied = std::io::copy(&mut reader.take(max_bytes.saturating_add(1)), &mut f)?;
    if copied > max_bytes || copied != expected {
        let _ = fs::remove_file(&tmp);
        bail!("archive-member-size-mismatch")
    }
    f.sync_data()?;
    drop(f);
    if let Err(error) = fs::rename(&tmp, target) {
        if target.is_file() {
            let _ = fs::remove_file(&tmp);
        } else {
            return Err(error.into());
        }
    }
    File::open(parent)?.sync_all()?;
    Ok(())
}

// Guest caches are outside every SMB/user namespace. A content digest alone
// cannot make the historical, user-writable .thumbs/.previews cache trustworthy.
fn public_cache_path(
    config: &Config,
    prefix: &str,
    digest: &str,
    input_suffix: &str,
    extra: &str,
    output_suffix: &str,
) -> Result<PathBuf> {
    let root = crate::derivative_cache::root(config)?;
    let key = hex::encode(Sha256::digest(
        format!("public-derived-v1\0{prefix}\0{digest}\0{input_suffix}\0{extra}").as_bytes(),
    ));
    Ok(root.join(format!("{key}.{output_suffix}")))
}
async fn public_source(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    raw: &str,
) -> Result<(PathBuf, CleanArtifact)> {
    let root = crate::auth::scope_root(config, user, scope)?;
    let source = paths::user_path(&root, raw)?;
    let relative = files::rel(&source, &root)?;
    let namespace = content_identity::namespace(&user.id, scope);
    let cfg = config.clone();
    let artifact =
        tokio::task::spawn_blocking(move || crate::public_files::open(&cfg, &namespace, &relative)).await??;
    Ok((source, artifact))
}
async fn public_thumbnail(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    raw: &str,
) -> Result<(PathBuf, String, String)> {
    let (source, artifact) = public_source(config, user, scope, raw).await?;
    let ext = suffix(&source);
    let local = thumbnail_is_local(&ext)?;
    if artifact.size > thumbnail_source_max(&ext) {
        bail!("media-too-large")
    }
    let cached = public_cache_path(config, "thumb", &artifact.digest, &ext, &THUMB_EDGE.to_string(), "jpg")?;
    let fill = crate::derivative_cache::reserve(config, &cached, THUMB_MAX_IMAGE)?;
    if !fill.cached() {
        if local {
            let target = cached.clone();
            let extension = ext.clone();
            tokio::task::spawn_blocking(move || {
                media::build_thumbnail_from_open_file(artifact.file, &extension, &target, THUMB_EDGE)
            })
            .await??;
        } else {
            let response = docrender_open_response(
                "/render/thumbnail",
                artifact.file,
                &ext,
                &[("x-docrender-edge", THUMB_EDGE.to_string())],
            )
            .await?;
            cache_response(response, &cached, THUMB_MAX_IMAGE).await?;
        }
    }
    fill.commit()?;
    let etag = format!("\"{}\"", cached.file_stem().and_then(|v| v.to_str()).unwrap_or(""));
    Ok((cached, format!("{}.jpg", source.file_stem().and_then(|v| v.to_str()).unwrap_or("preview")), etag))
}
async fn public_document(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    raw: &str,
) -> Result<(PathBuf, String, String, String)> {
    let (source, artifact) = public_source(config, user, scope, raw).await?;
    let ext = suffix(&source);
    if artifact.size > DOC_MAX {
        bail!("media-too-large")
    }
    let (kind, endpoint, out_ext, ct) = if office_suffixes().contains(ext.as_str()) {
        ("pdf", "/render/pdf", "pdf", "application/pdf")
    } else if image_suffixes().contains(ext.as_str()) {
        ("image", "/render/image", "jpg", "image/jpeg")
    } else {
        bail!("unsupported-media")
    };
    let cached = public_cache_path(config, "document", &artifact.digest, &ext, kind, out_ext)?;
    let fill = crate::derivative_cache::reserve(config, &cached, DOC_MAX)?;
    if !fill.cached() && phone_photo(&ext) {
        let (target, ext) = (cached.clone(), ext.clone());
        tokio::task::spawn_blocking(move || {
            media::build_thumbnail_from_open_file(artifact.file, &ext, &target, PHOTO_EDGE)
        })
        .await??;
    } else if !fill.cached() {
        let response = docrender_open_response(endpoint, artifact.file, &ext, &[]).await?;
        cache_response(response, &cached, DOC_MAX).await?;
    }
    fill.commit()?;
    let etag = format!("\"{}\"", cached.file_stem().and_then(|v| v.to_str()).unwrap_or(""));
    Ok((
        cached,
        format!("{}.{}", source.file_stem().and_then(|v| v.to_str()).unwrap_or("preview"), out_ext),
        etag,
        ct.into(),
    ))
}
async fn public_archive_entries(artifact: CleanArtifact, ext: &str) -> Result<Vec<Value>> {
    if local_archive_suffixes().contains(ext) {
        return tokio::task::spawn_blocking(move || zip_entries_open(artifact.file)).await?;
    }
    let response = docrender_open_response("/render/archive", artifact.file, ext, &[]).await?;
    let mut body = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk?;
        if chunk.len() > 32usize.saturating_mul(1024 * 1024).saturating_sub(body.len()) {
            bail!("archive-too-many-entries")
        }
        body.extend_from_slice(&chunk);
    }
    let entries = serde_json::from_slice::<Value>(&body)?["entries"].as_array().cloned().unwrap_or_default();
    if entries.len() > ARCHIVE_MAX_ENTRIES {
        bail!("archive-too-many-entries")
    }
    Ok(entries)
}
async fn public_archive_list(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    raw: &str,
    inner: &str,
) -> Result<Value> {
    let (source, artifact) = public_source(config, user, scope, raw).await?;
    let ext = suffix(&source);
    if !archive_suffixes().contains(ext.as_str()) {
        bail!("unsupported-media")
    }
    let inner = if inner.is_empty() { String::new() } else { safe_member(inner)? };
    let entries = public_archive_entries(artifact, &ext).await?;
    Ok(json!({"v":1,"inner":inner,"total":entries.len(),"entries":archive_level(&entries,&inner)}))
}
async fn public_archive_member(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    raw: &str,
    member: &str,
) -> Result<(PathBuf, String)> {
    let (source, artifact) = public_source(config, user, scope, raw).await?;
    let ext = suffix(&source);
    if !archive_suffixes().contains(ext.as_str()) {
        bail!("unsupported-media")
    }
    let wanted = safe_member(member)?;
    let cached = public_cache_path(config, "archive-member", &artifact.digest, &ext, &wanted, "bin")?;
    let label = Path::new(&wanted).file_name().and_then(|v| v.to_str()).unwrap_or("member").to_owned();
    let fill = crate::derivative_cache::reserve(config, &cached, ARCHIVE_MEMBER_MAX)?;
    if fill.cached() {
        return Ok((cached, label));
    }
    if local_archive_suffixes().contains(ext.as_str()) {
        let target = cached.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut archive = zip::ZipArchive::new(artifact.file).map_err(|_| anyhow::anyhow!("invalid-archive"))?;
            let mut member = zip_member(&mut archive, &wanted)?;
            if member.is_dir() {
                bail!("archive-member-is-directory")
            }
            if member.encrypted() {
                bail!("archive-encrypted")
            }
            let expected = member.size();
            write_reader_cached(&target, &mut member, expected, ARCHIVE_MEMBER_MAX)
        })
        .await??;
    } else {
        let entries = public_archive_entries(artifact.independent_reader()?, &ext).await?;
        let row = entries
            .iter()
            .find(|entry| {
                entry["name"].as_str().map(|name| name.trim_matches('/')) == Some(wanted.trim_matches('/'))
                    && !entry["directory"].as_bool().unwrap_or(false)
            })
            .context("archive-member-missing")?;
        let expected = row["size"].as_u64().unwrap_or(0);
        if expected > ARCHIVE_MEMBER_MAX {
            bail!("archive-member-too-large")
        }
        let response = docrender_open_response(
            "/render/member",
            artifact.file,
            &ext,
            &[
                ("x-docrender-member", URL_SAFE_NO_PAD.encode(wanted.as_bytes())),
                ("x-docrender-member-size", expected.to_string()),
            ],
        )
        .await?;
        cache_response(response, &cached, ARCHIVE_MEMBER_MAX).await?;
        if fs::metadata(&cached)?.len() != expected {
            let _ = fs::remove_file(&cached);
            bail!("archive-member-size-mismatch")
        }
    }
    fill.commit()?;
    Ok((cached, label))
}

/// A file of a member and where its small picture belongs. Pictures this server makes are found by
/// the version of the file, those of the document service by its contents.
struct ThumbnailPlace {
    root: PathBuf,
    source: PathBuf,
    relative: String,
    meta: fs::Metadata,
    local: bool,
}
impl ThumbnailPlace {
    fn find(config: &Config, user: &SessionUser, scope: &str, raw: &str) -> Result<Self> {
        let root = crate::auth::scope_root(config, user, scope)?;
        let source = paths::user_path(&root, raw)?;
        let meta = fs::symlink_metadata(&source)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            bail!("not-found")
        };
        let ext = suffix(&source);
        let local = thumbnail_is_local(&ext)?;
        if meta.len() > thumbnail_source_max(&ext) {
            bail!("media-too-large")
        };
        let relative = files::rel(&source, &root)?;
        Ok(Self { root, source, relative, meta, local })
    }
    fn cached(&self, digest: Option<&str>) -> Result<PathBuf> {
        cache_path(&self.root, "thumb", &self.relative, &self.meta, &THUMB_EDGE.to_string(), "jpg", digest)
    }
    fn answer(&self, cached: PathBuf) -> (PathBuf, String, String) {
        let etag = format!("\"{}\"", cached.file_stem().and_then(|v| v.to_str()).unwrap_or(""));
        (cached, format!("{}.jpg", self.source.file_stem().and_then(|v| v.to_str()).unwrap_or("preview")), etag)
    }
}

/// The small picture if it was made before. Sending it needs none of the places for conversions, so
/// a folder one has seen is complete at once, however busy the server is.
pub async fn ready_thumbnail(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    raw: &str,
) -> Result<Option<(PathBuf, String, String)>> {
    if user.guest {
        return Ok(None);
    }
    let (config, user, scope, raw) = (config.clone(), user.clone(), scope.to_owned(), raw.to_owned());
    tokio::task::spawn_blocking(move || {
        let place = ThumbnailPlace::find(&config, &user, &scope, &raw)?;
        let digest = if place.local {
            None
        } else {
            let namespace = content_identity::namespace(&user.id, &scope);
            match content_identity::known(&config, &namespace, &place.relative, &place.source)? {
                Some(digest) => Some(digest),
                None => return Ok(None),
            }
        };
        let cached = place.cached(digest.as_deref())?;
        if cached.is_file() {
            return Ok(Some(place.answer(cached)));
        }
        if let Some(answer) = unreadable(&cached) {
            bail!(answer)
        }
        Ok(None)
    })
    .await?
}

pub async fn thumbnail(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    raw: &str,
) -> Result<(PathBuf, String, String)> {
    if user.guest {
        return public_thumbnail(config, user, scope, raw).await;
    }
    let place = ThumbnailPlace::find(config, user, scope, raw)?;
    let digest = if place.local {
        None
    } else {
        let cfg = config.clone();
        let namespace = content_identity::namespace(&user.id, scope);
        let (key, source) = (place.relative.clone(), place.source.clone());
        let identity =
            tokio::task::spawn_blocking(move || content_identity::get_or_hash(&cfg, &namespace, &key, &source))
                .await??;
        Some(identity.sha256)
    };
    let cached = place.cached(digest.as_deref())?;
    if !cached.is_file() {
        if place.local {
            let (source, target) = (place.source.clone(), cached.clone());
            tokio::task::spawn_blocking(move || {
                media::build_thumbnail(&source, &target, THUMB_EDGE)
                    .inspect_err(|error| remember_unreadable(&target, error))
            })
            .await??
        } else {
            docrender_to_cache(
                "/render/thumbnail",
                &place.source,
                &[("x-docrender-edge", THUMB_EDGE.to_string())],
                &cached,
                THUMB_MAX_IMAGE,
            )
            .await?;
        }
    }
    Ok(place.answer(cached))
}

/// The kinds of picture and sound in a film; `media::video_info` says what for.
pub async fn video_info(config: &Config, user: &SessionUser, scope: &str, raw: &str) -> Result<serde_json::Value> {
    let (source, file) = if user.guest {
        let (source, artifact) = public_source(config, user, scope, raw).await?;
        (source, artifact.file)
    } else {
        let source = paths::user_path(&crate::auth::scope_root(config, user, scope)?, raw)?;
        if !fs::symlink_metadata(&source)?.is_file() {
            bail!("not-found")
        }
        let file = media::open_media_input(&source)?;
        if !file.metadata()?.is_file() {
            bail!("not-found")
        }
        (source, file)
    };
    tokio::task::spawn_blocking(move || media::video_info(file, &suffix(&source))).await?
}

/// The subtitle files beside a film: those named like it, such as `film.srt` or `film.ko.forced.smi`, with the words between.
pub async fn subtitles(config: &Config, user: &SessionUser, scope: &str, raw: &str) -> Result<serde_json::Value> {
    if user.guest {
        bail!("not-found")
    }
    let source = paths::user_path(&crate::auth::scope_root(config, user, scope)?, raw)?;
    let names = tokio::task::spawn_blocking(move || subtitles_beside(&source)).await??;
    Ok(serde_json::json!({"v":1,"subtitles":names}))
}

fn subtitles_beside(film: &Path) -> Result<Vec<serde_json::Value>> {
    if !fs::symlink_metadata(film)?.is_file() {
        bail!("not-found")
    }
    let (Some(folder), Some(stem)) = (film.parent(), film.file_stem().and_then(|v| v.to_str())) else {
        bail!("not-found")
    };
    let stem = crate::names::composed(stem);
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)?.flatten() {
        let Ok(name) = entry.file_name().into_string() else { continue };
        // A Mac writes 한 as three characters.
        let usual = crate::names::composed(&name);
        let Some(rest) = usual.strip_prefix(&*stem).and_then(|rest| rest.strip_prefix('.')) else { continue };
        let (middle, end) = rest.rsplit_once('.').unwrap_or(("", rest));
        // Two words at most between the two: `film.part 2.srt` belongs to another film.
        let named = middle.split('.').count() <= 2
            && !middle.contains(' ')
            && ["srt", "smi", "vtt"].contains(&end.to_ascii_lowercase().as_str());
        // A link is not followed, as everywhere.
        if named && entry.metadata().is_ok_and(|meta| meta.is_file() && (1..=SUBTITLE_MAX).contains(&meta.len())) {
            found.push((name.len(), name.clone(), middle.to_owned()));
        }
    }
    found.sort();
    found.truncate(60);
    Ok(found.into_iter().map(|(_, name, words)| serde_json::json!({"name":name,"words":words})).collect())
}

pub async fn document(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    raw: &str,
) -> Result<(PathBuf, String, String, String)> {
    if user.guest {
        return public_document(config, user, scope, raw).await;
    }
    let root = crate::auth::scope_root(config, user, scope)?;
    let source = paths::user_path(&root, raw)?;
    if !phone_photo(&suffix(&source)) && !docrender_enabled() {
        bail!("preview-disabled")
    };
    let meta = fs::symlink_metadata(&source)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        bail!("not-found")
    };
    if meta.len() > DOC_MAX {
        bail!("media-too-large")
    };
    let ext = suffix(&source);
    let (kind, endpoint, out_ext, ct) = if office_suffixes().contains(ext.as_str()) {
        ("pdf", "/render/pdf", "pdf", "application/pdf")
    } else if image_suffixes().contains(ext.as_str()) {
        ("image", "/render/image", "jpg", "image/jpeg")
    } else {
        bail!("unsupported-media")
    };
    let relative = files::rel(&source, &root)?;
    let cfg = config.clone();
    let namespace = content_identity::namespace(&user.id, scope);
    let key = relative.clone();
    let source_for_hash = source.clone();
    let digest =
        tokio::task::spawn_blocking(move || content_identity::get_or_hash(&cfg, &namespace, &key, &source_for_hash))
            .await??
            .sha256;
    let cached = cache_path(&root, "docrender", &relative, &meta, kind, out_ext, Some(&digest))?;
    if !cached.is_file() && phone_photo(&ext) {
        let (source, target) = (source.clone(), cached.clone());
        tokio::task::spawn_blocking(move || media::build_thumbnail(&source, &target, PHOTO_EDGE)).await??;
    } else if !cached.is_file() {
        docrender_to_cache(endpoint, &source, &[], &cached, DOC_MAX).await?;
    }
    let etag = format!("\"{}\"", cached.file_stem().and_then(|v| v.to_str()).unwrap_or(""));
    Ok((
        cached,
        format!("{}.{}", source.file_stem().and_then(|v| v.to_str()).unwrap_or("preview"), out_ext),
        etag,
        ct.into(),
    ))
}

fn zip_modified(file: &zip::read::ZipFile<'_, File>) -> i64 {
    let Some(dt) = file.last_modified() else { return 0 };
    let d = NaiveDate::from_ymd_opt(dt.year().into(), dt.month().into(), dt.day().into());
    let t = NaiveTime::from_hms_opt(dt.hour().into(), dt.minute().into(), dt.second().into());
    match (d, t) {
        (Some(d), Some(t)) => NaiveDateTime::new(d, t).and_utc().timestamp(),
        _ => 0,
    }
}
fn safe_member(name: &str) -> Result<String> {
    if name.is_empty() || name.contains('\0') || name.starts_with('/') || name.contains('\\') {
        bail!("invalid-archive-member")
    };
    let p = Path::new(name);
    if p.components().any(|c| {
        matches!(c, std::path::Component::ParentDir | std::path::Component::RootDir | std::path::Component::Prefix(_))
    }) {
        bail!("invalid-archive-member")
    };
    Ok(p.to_string_lossy().replace('\\', "/"))
}
pub fn open_regular_nofollow(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        bail!("not-found")
    };
    Ok(file)
}
fn open_regular_verified(path: &Path, expected: &fs::Metadata) -> Result<File> {
    let file = open_regular_nofollow(path)?;
    let current = file.metadata()?;
    if current.dev() != expected.dev() || current.ino() != expected.ino() || current.len() != expected.len() {
        bail!("archive-source-changed")
    };
    Ok(file)
}
fn zip_entries(source: &Path) -> Result<Vec<Value>> {
    zip_entries_open(open_regular_nofollow(source)?)
}
fn zip_entries_open(source: File) -> Result<Vec<Value>> {
    let mut archive = zip::ZipArchive::new(source).map_err(|_| anyhow::anyhow!("invalid-archive"))?;
    let mut out = Vec::new();
    for i in 0..archive.len().min(ARCHIVE_MAX_ENTRIES) {
        let file = archive.by_index(i)?;
        let Ok(name) = names::in_zip(&file).and_then(|raw| safe_member(&raw)) else { continue };
        let directory = file.is_dir();
        let encrypted = file.encrypted();
        out.push(json!({"name":name.trim_end_matches('/'),"directory":directory,"size":if directory{0}else{file.size()},"modified":zip_modified(&file),"encrypted":encrypted}))
    }
    Ok(out)
}
fn zip_member<'a>(archive: &'a mut zip::ZipArchive<File>, wanted: &str) -> Result<zip::read::ZipFile<'a, File>> {
    let count = archive.len();
    let mut named = |at: usize| archive.by_index_raw(at).ok().and_then(|file| names::in_zip(&file).ok());
    let at = (0..count).find(|at| named(*at).as_deref() == Some(wanted)).context("archive-member-missing")?;
    Ok(archive.by_index(at)?)
}
async fn all_archive_entries(source: &Path) -> Result<Vec<Value>> {
    let ext = suffix(source);
    if local_archive_suffixes().contains(ext.as_str()) {
        zip_entries(source)
    } else {
        let (_, body) = docrender_call("/render/archive", source, &[]).await?;
        Ok(serde_json::from_slice::<Value>(&body)?["entries"].as_array().cloned().unwrap_or_default())
    }
}
fn archive_level(entries: &[Value], prefix: &str) -> Vec<Value> {
    let base = prefix.trim_matches('/');
    let base_parts = if base.is_empty() { Vec::<&str>::new() } else { base.split('/').collect() };
    let depth = base_parts.len();
    let mut folders: BTreeMap<String, Value> = BTreeMap::new();
    let mut files_map: BTreeMap<String, Value> = BTreeMap::new();
    for e in entries {
        let name = e["name"].as_str().unwrap_or("").trim_matches('/');
        let parts = name.split('/').filter(|p| !p.is_empty()).collect::<Vec<_>>();
        if parts.len() <= depth || (!base_parts.is_empty() && parts[..depth] != base_parts[..]) {
            continue;
        }
        let head = parts[depth].to_owned();
        if parts.len() == depth + 1 && !e["directory"].as_bool().unwrap_or(false) {
            files_map.insert(head.clone(),json!({"name":head,"path":parts.join("/"),"directory":false,"size":e["size"].as_u64().unwrap_or(0),"modified":e["modified"].as_i64().unwrap_or(0),"encrypted":e["encrypted"].as_bool().unwrap_or(false),"type":mime_guess::from_path(&head).first_raw().unwrap_or("application/octet-stream")}));
            continue;
        }
        let entry=folders.entry(head.clone()).or_insert_with(||json!({"name":head,"path":parts[..depth+1].join("/"),"directory":true,"size":0,"modified":0,"entries":0}));
        if !e["directory"].as_bool().unwrap_or(false) {
            entry["size"] = json!(entry["size"].as_u64().unwrap_or(0) + e["size"].as_u64().unwrap_or(0));
            entry["entries"] = json!(entry["entries"].as_u64().unwrap_or(0) + 1)
        }
        entry["modified"] = json!(entry["modified"].as_i64().unwrap_or(0).max(e["modified"].as_i64().unwrap_or(0)));
    }
    folders.into_values().chain(files_map.into_values()).collect()
}

pub async fn archive_list(config: &Config, user: &SessionUser, scope: &str, raw: &str, inner: &str) -> Result<Value> {
    if user.guest {
        return public_archive_list(config, user, scope, raw, inner).await;
    }
    let root = crate::auth::scope_root(config, user, scope)?;
    let source = paths::user_path(&root, raw)?;
    let meta = fs::symlink_metadata(&source)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        bail!("not-found")
    };
    if !archive_suffixes().contains(suffix(&source).as_str()) {
        bail!("unsupported-media")
    };
    let inner = if inner.is_empty() { String::new() } else { safe_member(inner)? };
    let entries = if local_archive_suffixes().contains(suffix(&source).as_str()) {
        let source_for_worker = source.clone();
        tokio::task::spawn_blocking(move || zip_entries(&source_for_worker)).await??
    } else {
        let (_, body) = docrender_call("/render/archive", &source, &[]).await?;
        serde_json::from_slice::<Value>(&body)?["entries"].as_array().cloned().unwrap_or_default()
    };
    Ok(json!({"v":1,"inner":inner,"total":entries.len(),"entries":archive_level(&entries,&inner)}))
}

pub async fn archive_member(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    raw: &str,
    member: &str,
) -> Result<(PathBuf, String)> {
    if user.guest {
        return public_archive_member(config, user, scope, raw, member).await;
    }
    let root = crate::auth::scope_root(config, user, scope)?;
    let source = paths::user_path(&root, raw)?;
    let meta = fs::symlink_metadata(&source)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        bail!("not-found")
    };
    let wanted = safe_member(member)?;
    let relative = files::rel(&source, &root)?;
    let cached = cache_path(&root, "archive-member", &relative, &meta, &wanted, "bin", None)?;
    let label = Path::new(&wanted).file_name().and_then(|v| v.to_str()).unwrap_or("member").to_owned();
    if local_archive_suffixes().contains(suffix(&source).as_str()) {
        if !cached.is_file() {
            let source_for_worker = source.clone();
            let wanted_for_worker = wanted.clone();
            let cached_for_worker = cached.clone();
            tokio::task::spawn_blocking(move || -> Result<()> {
                let mut archive = zip::ZipArchive::new(open_regular_nofollow(&source_for_worker)?)
                    .map_err(|_| anyhow::anyhow!("invalid-archive"))?;
                let mut f = zip_member(&mut archive, &wanted_for_worker)?;
                if f.is_dir() {
                    bail!("archive-member-is-directory")
                };
                if f.encrypted() {
                    bail!("archive-encrypted")
                };
                let expected = f.size();
                write_reader_cached(&cached_for_worker, &mut f, expected, ARCHIVE_MEMBER_MAX)
            })
            .await??
        }
        return Ok((cached, label));
    }
    let entries = all_archive_entries(&source).await?;
    let row = entries
        .iter()
        .find(|e| {
            e["name"].as_str().map(|s| s.trim_matches('/')) == Some(wanted.trim_matches('/'))
                && !e["directory"].as_bool().unwrap_or(false)
        })
        .context("archive-member-missing")?;
    let expected = row["size"].as_u64().unwrap_or(0);
    if expected > ARCHIVE_MEMBER_MAX {
        bail!("archive-member-too-large")
    }
    if !cached.is_file() {
        let encoded = URL_SAFE_NO_PAD.encode(wanted.as_bytes());
        docrender_to_cache(
            "/render/member",
            &source,
            &[("x-docrender-member", encoded), ("x-docrender-member-size", expected.to_string())],
            &cached,
            ARCHIVE_MEMBER_MAX,
        )
        .await?;
    }
    Ok((cached, label))
}

pub enum ArchiveKind {
    Zip,
    Other,
}
pub fn archive_kind(source: &Path) -> Option<ArchiveKind> {
    let suffix = suffix(source);
    if local_archive_suffixes().contains(suffix.as_str()) {
        return Some(ArchiveKind::Zip);
    }
    archive_suffixes().contains(suffix.as_str()).then_some(ArchiveKind::Other)
}
/// What everything else that makes files does, for a whole folder of them.
pub fn finish_unpacked(config: &Config, user: &SessionUser, scope: &str, root: &Path, folder: &Path) -> Result<()> {
    mutations::cooperative_permissions(folder)?;
    if scope == "shared" {
        for entry in walkdir::WalkDir::new(folder).follow_links(false).into_iter().filter_map(Result::ok) {
            mutations::register_shared_owner(config, &user.id, &files::rel(entry.path(), root)?)?
        }
    }
    Ok(())
}

/// The usual form, as Windows shows it, unless another file has that name already.
fn zip_name(path: &Path, seen: &std::collections::HashSet<String>) -> String {
    let own = path.to_string_lossy();
    let usual = names::composed(&own);
    if seen.contains(&*usual) { own.into_owned() } else { usual.into_owned() }
}
pub fn archive_bundle(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    selected: &[String],
) -> Result<(File, u64, String)> {
    archive_bundle_cancellable(config, user, scope, selected, None)
}
pub(crate) fn archive_bundle_cancellable(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    selected: &[String],
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<(File, u64, String)> {
    use std::io::{Seek, SeekFrom};
    let check = || -> Result<()> {
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
            bail!("archive-cancelled")
        }
        Ok(())
    };
    if selected.is_empty() || selected.len() > ARCHIVE_MAX_ENTRIES {
        bail!("invalid-archive-selection")
    }
    let root = crate::auth::scope_root(config, user, scope)?;
    let mut entries: Vec<(String, Option<PathBuf>)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut total = 0u64;
    // Names are relative to the selection's common parent, so equal basenames
    // from different folders (A/x, B/x) both survive in the archive.
    let targets = selected.iter().map(|raw| paths::user_path(&root, raw)).collect::<Result<Vec<_>>>()?;
    let mut common = targets[0].parent().context("invalid-archive-selection")?.to_path_buf();
    for target in &targets {
        while !target.starts_with(&common) {
            if !common.pop() {
                bail!("invalid-archive-selection")
            }
        }
    }
    let base = common.as_path();
    for target in targets {
        check()?;
        let meta = fs::symlink_metadata(&target).map_err(|_| anyhow::anyhow!("archive-entry-missing"))?;
        if meta.file_type().is_symlink() || (!meta.is_file() && !meta.is_dir()) {
            bail!("archive-entry-missing")
        };
        if meta.is_file() {
            let name = zip_name(target.strip_prefix(base)?, &seen);
            if seen.insert(name.clone()) {
                total = total.saturating_add(meta.len());
                if total > ARCHIVE_MAX_BYTES {
                    bail!("archive-too-large")
                };
                entries.push((name, Some(target.clone())));
            }
        } else {
            let marker = format!("{}/", zip_name(target.strip_prefix(base)?, &seen));
            if seen.insert(marker.clone()) {
                entries.push((marker, None));
            }
            for e in walkdir::WalkDir::new(&target)
                .min_depth(1)
                .follow_links(false)
                .sort_by_file_name()
                .into_iter()
                .filter_entry(|entry| {
                    entry.path().strip_prefix(&root).is_ok_and(|relative| !paths::reserved_scope_path(relative))
                })
            {
                check()?;
                let e = e?;
                if e.file_type().is_symlink() {
                    continue;
                }
                let rel = e.path().strip_prefix(base)?;
                if paths::reserved_scope_path(e.path().strip_prefix(&root)?) {
                    continue;
                }
                let mut name = zip_name(rel, &seen);
                if e.file_type().is_dir() {
                    name.push('/');
                    if seen.insert(name.clone()) {
                        entries.push((name, None));
                    }
                } else if e.file_type().is_file() {
                    if seen.insert(name.clone()) {
                        let size = e.metadata()?.len();
                        total = total.saturating_add(size);
                        if total > ARCHIVE_MAX_BYTES {
                            bail!("archive-too-large")
                        };
                        entries.push((name, Some(e.path().to_path_buf())));
                    }
                }
                if entries.len() > ARCHIVE_MAX_ENTRIES {
                    bail!("archive-too-many-entries")
                }
            }
        }
    }
    if entries.is_empty() {
        bail!("invalid-archive-selection")
    }
    // Spool on the data filesystem instead of a RAM-backed /tmp. The unlinked
    // temporary file releases its storage on every error and process exit.
    let staging = mutations::internal_dir(&config.root, ".archive-downloads")?;
    let disk = nix::sys::statvfs::statvfs(&staging)?;
    let free = disk.blocks_available().saturating_mul(disk.fragment_size());
    if total.saturating_add(total / 16).saturating_add(1024 * 1024 * 1024) > free {
        bail!("archive-insufficient-space")
    }
    let file = tempfile::tempfile_in(&staging)?;
    let mut zip = zip::ZipWriter::new(file);
    let dir_opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .unix_permissions(0o770);
    let mut actual_total = 0u64;
    let mut buffer = vec![0u8; 512 * 1024];
    for (name, path) in entries {
        check()?;
        if let Some(path) = path {
            let m = fs::symlink_metadata(&path)?;
            if m.file_type().is_symlink() || !m.is_file() {
                continue;
            }
            let mut input = if user.guest {
                let relative = files::rel(&path, &root)?;
                crate::public_files::open(config, &content_identity::namespace(&user.id, scope), &relative)?.file
            } else {
                open_regular_verified(&path, &m)?
            };
            let expected = input.metadata()?.len();
            actual_total = actual_total.checked_add(expected).context("archive-too-large")?;
            if actual_total > ARCHIVE_MAX_BYTES {
                bail!("archive-too-large")
            };
            // Already compressed media is stored; other files use fast deflate.
            let stored = matches!(
                suffix(&path).as_str(),
                "mp4"
                    | "mkv"
                    | "mov"
                    | "webm"
                    | "m4v"
                    | "mp3"
                    | "aac"
                    | "m4a"
                    | "flac"
                    | "ogg"
                    | "opus"
                    | "jpg"
                    | "jpeg"
                    | "png"
                    | "webp"
                    | "avif"
                    | "heic"
                    | "heif"
                    | "zip"
                    | "gz"
                    | "7z"
                    | "rar"
                    | "xz"
                    | "zst"
                    | "pdf"
                    | "docx"
                    | "xlsx"
                    | "pptx"
                    | "apk"
            );
            let mut opts = zip::write::SimpleFileOptions::default()
                .compression_method(if stored {
                    zip::CompressionMethod::Stored
                } else {
                    zip::CompressionMethod::Deflated
                })
                .unix_permissions(0o660)
                .large_file(expected >= u32::MAX as u64);
            if !stored {
                opts = opts.compression_level(Some(3));
            }
            zip.start_file(name, opts)?;
            let mut remaining = expected;
            while remaining > 0 {
                check()?;
                let n = input.read(&mut buffer[..remaining.min(512 * 1024) as usize])?;
                if n == 0 {
                    bail!("archive-entry-changed")
                }
                zip.write_all(&buffer[..n])?;
                remaining -= n as u64;
            }
            if input.read(&mut buffer[..1])? != 0 {
                bail!("archive-entry-changed")
            }
        } else {
            zip.add_directory(name, dir_opts)?;
        }
    }
    check()?;
    let mut file = zip.finish()?;
    file.sync_all()?;
    let size = file.metadata()?.len();
    file.seek(SeekFrom::Start(0))?;
    let safe_scope = scope
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_owned();
    let name = format!(
        "shnas-{}-{}.zip",
        if safe_scope.is_empty() { "files" } else { &safe_scope },
        chrono::Utc::now().format("%Y%m%d-%H%M%S")
    );
    Ok((file, size, name))
}

#[cfg(test)]
mod public_tests {
    use super::*;
    use crate::{antivirus, apps, db, public_files};
    use std::io::Cursor;

    fn fixture() -> (tempfile::TempDir, Config, SessionUser) {
        let temporary = tempfile::tempdir().unwrap();
        let config = Config::test(temporary.path());
        db::initialize(&config).unwrap();
        db::open(&config.db).unwrap().execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created,password_changed,guest) VALUES('g','guest','user','x',0,'active',0,0,1,1,1)",[]).unwrap();
        fs::create_dir_all(config.root.join("shared")).unwrap();
        db::open(&config.db).unwrap().execute("INSERT INTO settings(name,value) VALUES('guest_access','1') ON CONFLICT(name) DO UPDATE SET value=excluded.value",[]).unwrap();
        let user = public_files::principal(&config, "g", Some(0)).unwrap();
        (temporary, config, user)
    }
    fn zip_bytes(payload: &[u8]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("note.txt", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(payload).unwrap();
        zip.finish().unwrap().into_inner()
    }
    async fn clean(config: &Config, path: &str) {
        db::open(&config.db).unwrap().execute("DELETE FROM app_installs WHERE app_id='clamav'", []).unwrap();
        apps::install_for_test(config, "clamav", &antivirus::fake_clamd("stream: OK\0")).unwrap();
        assert_eq!(antivirus::scan_one(config, "shared", path).await.unwrap(), antivirus::Verdict::Clean);
    }
    #[tokio::test]
    async fn a_picture_made_before_is_found_without_a_conversion_and_never_for_a_guest() {
        let (_temporary, config, guest) = fixture();
        let member = SessionUser { guest: false, ..guest.clone() };
        db::open(&config.db).unwrap().execute("UPDATE users SET guest=0", []).unwrap();
        let source = config.root.join("shared/photo.jpg");
        fs::write(&source, b"first").unwrap();
        assert!(ready_thumbnail(&config, &member, "shared", "photo.jpg").await.unwrap().is_none());
        let place = ThumbnailPlace::find(&config, &member, "shared", "photo.jpg").unwrap();
        let made = place.cached(None).unwrap();
        fs::create_dir_all(made.parent().unwrap()).unwrap();
        fs::write(&made, b"small").unwrap();
        assert_eq!(ready_thumbnail(&config, &member, "shared", "photo.jpg").await.unwrap().unwrap().0, made);
        assert!(ready_thumbnail(&config, &guest, "shared", "photo.jpg").await.unwrap().is_none());
        fs::write(&source, b"the second version").unwrap();
        assert!(ready_thumbnail(&config, &member, "shared", "photo.jpg").await.unwrap().is_none());
        // This version could not be read, a later one may be.
        let missing = ThumbnailPlace::find(&config, &member, "shared", "photo.jpg").unwrap().cached(None).unwrap();
        remember_unreadable(&missing, &anyhow::anyhow!("render-sandbox-unavailable"));
        assert!(ready_thumbnail(&config, &member, "shared", "photo.jpg").await.unwrap().is_none());
        remember_unreadable(&missing, &anyhow::anyhow!("thumbnail-failed"));
        let again = ready_thumbnail(&config, &member, "shared", "photo.jpg").await.unwrap_err();
        assert_eq!(again.to_string(), "thumbnail-failed");
        fs::write(&source, b"and a third version").unwrap();
        assert!(ready_thumbnail(&config, &member, "shared", "photo.jpg").await.unwrap().is_none());
        std::os::unix::fs::symlink(&source, config.root.join("shared/link.jpg")).unwrap();
        assert!(ready_thumbnail(&config, &member, "shared", "link.jpg").await.is_err());
        // A document is known by its contents, which are not read only to look.
        fs::write(config.root.join("shared/letter.pdf"), b"%PDF").unwrap();
        assert!(ready_thumbnail(&config, &member, "shared", "letter.pdf").await.unwrap().is_none());
        assert!(ready_thumbnail(&config, &member, "shared", "missing.jpg").await.is_err());
        for (name, small) in
            [("mkv", true), ("m4v", true), ("avi", true), ("gif", true), ("avif", true), ("svg", false)]
        {
            assert_eq!(thumbnail_is_local(name).unwrap(), small, "{name}");
        }
        assert!(thumbnail_is_local("exe").is_err());
    }
    #[tokio::test]
    async fn every_guest_derivative_entry_point_requires_the_scanner() {
        let (_temporary, config, user) = fixture();
        for name in ["photo.jpg", "report.docx", "archive.zip", "note.txt"] {
            fs::write(config.root.join("shared").join(name), b"unscanned").unwrap();
        }
        assert_eq!(
            thumbnail(&config, &user, "shared", "photo.jpg").await.unwrap_err().to_string(),
            "antivirus-scan-unavailable"
        );
        assert_eq!(
            document(&config, &user, "shared", "report.docx").await.unwrap_err().to_string(),
            "antivirus-scan-unavailable"
        );
        assert_eq!(
            archive_list(&config, &user, "shared", "archive.zip", "").await.unwrap_err().to_string(),
            "antivirus-scan-unavailable"
        );
        assert_eq!(
            archive_member(&config, &user, "shared", "archive.zip", "note.txt").await.unwrap_err().to_string(),
            "antivirus-scan-unavailable"
        );
        assert_eq!(
            archive_bundle(&config, &user, "shared", &["note.txt".into()]).unwrap_err().to_string(),
            "antivirus-scan-unavailable"
        );
    }
    #[tokio::test]
    async fn reserved_namespace_files_are_refused_by_archive_and_preview_entry_points() {
        let (_temporary, config, guest) = fixture();
        db::open(&config.db).unwrap().execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('document-user','document-user','user','fixture',10485760,'active',1)",[]).unwrap();
        let private = public_files::principal(&config, "document-user", Some(0)).unwrap();
        fs::create_dir_all(config.root.join("homes/document-user")).unwrap();
        for (user, scope) in [(&guest, "shared"), (&private, "home")] {
            let root = crate::auth::scope_root(&config, user, scope).unwrap();
            for name in paths::RESERVED_SCOPE_COMPONENTS {
                fs::create_dir_all(root.join(name)).unwrap();
                let path = format!("{name}/private.zip");
                fs::write(root.join(&path), zip_bytes(b"internal sentinel")).unwrap();
                assert_eq!(
                    archive_list(&config, user, scope, &path, "").await.unwrap_err().to_string(),
                    "reserved-path"
                );
                assert_eq!(
                    archive_member(&config, user, scope, &path, "note.txt").await.unwrap_err().to_string(),
                    "reserved-path"
                );
                assert_eq!(
                    archive_bundle(&config, user, scope, &[path.clone()]).unwrap_err().to_string(),
                    "reserved-path"
                );
                assert_eq!(thumbnail(&config, user, scope, &path).await.unwrap_err().to_string(), "reserved-path");
                if !user.guest {
                    assert_eq!(
                        mutations::mutation_boundary(&config, user, scope, &path, false).unwrap_err().to_string(),
                        "reserved-path"
                    );
                }
            }
        }
        let root = crate::auth::scope_root(&config, &private, "home").unwrap();
        fs::create_dir_all(root.join("project/.uploads")).unwrap();
        fs::write(root.join("project/.uploads/user.zip"), zip_bytes(b"ordinary nested name")).unwrap();
        fs::write(root.join("project/.env"), b"ordinary user dotfile").unwrap();
        assert_eq!(archive_list(&config, &private, "home", "project/.uploads/user.zip", "").await.unwrap()["total"], 1);
        let (file, _, _) = archive_bundle(&config, &private, "home", &["project".into()]).unwrap();
        let mut bundle = zip::ZipArchive::new(file).unwrap();
        assert!(bundle.by_name("project/.uploads/user.zip").is_ok());
        let mut bytes = Vec::new();
        bundle.by_name("project/.env").unwrap().read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"ordinary user dotfile");
    }
    #[tokio::test]
    async fn guest_archive_member_cache_never_grants_a_changed_or_pending_source() {
        let (_temporary, config, user) = fixture();
        let source = config.root.join("shared/archive.zip");
        fs::write(&source, zip_bytes(b"clean member")).unwrap();
        clean(&config, "archive.zip").await;
        let entries = archive_list(&config, &user, "shared", "archive.zip", "").await.unwrap();
        assert_eq!(entries["entries"][0]["name"], "note.txt");
        let (cached, label) = archive_member(&config, &user, "shared", "archive.zip", "note.txt").await.unwrap();
        assert_eq!(label, "note.txt");
        assert_eq!(fs::read(&cached).unwrap(), b"clean member");
        assert!(cached.starts_with(config.root.join(".public-derivatives")));
        assert_eq!(fs::metadata(cached.parent().unwrap()).unwrap().mode() & 0o777, 0o700);
        fs::write(&source, zip_bytes(b"changed data")).unwrap();
        assert_eq!(
            archive_member(&config, &user, "shared", "archive.zip", "note.txt").await.unwrap_err().to_string(),
            "antivirus-source-changed"
        );
        assert_eq!(
            archive_member(&config, &user, "shared", "archive.zip", "note.txt").await.unwrap_err().to_string(),
            "antivirus-scan-pending"
        );
        let generation: i64 = db::open_readonly(&config.db)
            .unwrap()
            .query_row("SELECT generation FROM antivirus_queue WHERE path='archive.zip'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(generation, 1);
    }
    #[tokio::test]
    async fn archive_parser_retains_the_scanned_bytes_across_source_replacement() {
        let (_temporary, config, user) = fixture();
        let source = config.root.join("shared/archive.zip");
        fs::write(&source, zip_bytes(b"clean")).unwrap();
        clean(&config, "archive.zip").await;
        let (_, artifact) = public_source(&config, &user, "shared", "archive.zip").await.unwrap();
        fs::write(&source, b"not a zip").unwrap();
        let entries = public_archive_entries(artifact, "zip").await.unwrap();
        assert_eq!(entries[0]["name"], "note.txt");
        assert_eq!(entries[0]["size"], 5);
    }
    #[tokio::test]
    async fn guest_bundle_requires_every_member_and_copies_only_clean_artifacts() {
        let (_temporary, config, user) = fixture();
        let root = config.root.join("shared");
        fs::write(root.join("one.txt"), b"first clean").unwrap();
        fs::write(root.join("two.txt"), b"second clean").unwrap();
        clean(&config, "one.txt").await;
        let selected = vec!["one.txt".into(), "two.txt".into()];
        assert_eq!(
            archive_bundle(&config, &user, "shared", &selected).unwrap_err().to_string(),
            "antivirus-scan-pending"
        );
        clean(&config, "two.txt").await;
        let (file, _, _) = archive_bundle(&config, &user, "shared", &selected).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut bytes = Vec::new();
        archive.by_name("one.txt").unwrap().read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"first clean");
        bytes.clear();
        archive.by_name("two.txt").unwrap().read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"second clean");
    }
    #[test]
    fn subtitles_of_a_film_are_those_with_its_name() {
        let folder = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| fs::write(folder.path().join(name), text).unwrap();
        for name in [
            "영화.mkv",
            "영화.srt",
            "영화.en.sdh.srt",
            "영화.ko.SMI",
            "영화.en.vtt",
            "영화 2.srt",
            "영화.2 부.srt",
            "영화.txt",
            "다른.srt",
        ] {
            write(name, "x");
        }
        write("영화.empty.srt", "");
        fs::create_dir(folder.path().join("영화.dir.srt")).unwrap();
        std::os::unix::fs::symlink("다른.srt", folder.path().join("영화.link.srt")).unwrap();
        let named = |film: &str| {
            let found = subtitles_beside(&folder.path().join(film)).unwrap();
            found
                .iter()
                .map(|x| format!("{}|{}", x["name"].as_str().unwrap(), x["words"].as_str().unwrap()))
                .collect::<Vec<_>>()
        };
        assert_eq!(named("영화.mkv"), ["영화.srt|", "영화.en.vtt|en", "영화.ko.SMI|ko", "영화.en.sdh.srt|en.sdh"]);
        // The same name as a Mac writes it.
        write("\u{1112}\u{1161}\u{11ab}.ko.srt", "x");
        write("한.mkv", "x");
        assert_eq!(named("한.mkv"), ["\u{1112}\u{1161}\u{11ab}.ko.srt|ko"]);
        assert!(subtitles_beside(&folder.path().join("none.mkv")).is_err());
        assert!(subtitles_beside(folder.path()).is_err());
    }

    #[test]
    fn public_cache_rejects_a_link_into_a_user_writable_namespace() {
        let (_temporary, config, _user) = fixture();
        std::os::unix::fs::symlink(config.root.join("shared"), config.root.join(".public-derivatives")).unwrap();
        assert_eq!(
            public_cache_path(&config, "thumb", &"a".repeat(64), "jpg", "320", "jpg").unwrap_err().to_string(),
            "preview-cache-unavailable"
        );
    }
}
