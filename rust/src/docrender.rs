use crate::{
    document_extract::{self, OcrOptions, TextBuilder, TextExtraction},
    render_process,
};
use anyhow::{Context, Result, bail};
use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::timeout,
};

#[derive(Clone)]
struct RenderConfig {
    office_ready: bool,
    secret: String,
    max_body: u64,
    timeout: Duration,
    preview_edge: u32,
    archive_max_entries: usize,
    text_max: usize,
    text_pages: u32,
    ocr_page_pixels: u64,
    ocr_total_pixels: u64,
    max_output: usize,
    slots: Arc<tokio::sync::Semaphore>,
    text_slots: Arc<tokio::sync::Semaphore>,
}

fn office_suffixes() -> HashSet<&'static str> {
    [
        ".doc", ".docx", ".odt", ".rtf", ".dot", ".dotx", ".wps", ".pages", ".xls", ".xlsx", ".ods", ".xlsm", ".csv",
        ".tsv", ".numbers", ".ppt", ".pptx", ".odp", ".pps", ".ppsx", ".key",
    ]
    .into_iter()
    .collect()
}
fn image_suffixes() -> HashSet<&'static str> {
    [
        ".psd", ".psb", ".ai", ".eps", ".ps", ".xps", ".ttf", ".otf", ".dng", ".cr2", ".cr3", ".nef", ".arw", ".orf",
        ".rw2", ".raf", ".pef", ".srw", ".dcr", ".x3f", ".svg", ".ico", ".tga", ".pcx", ".xcf", ".dds", ".exr", ".hdr",
        ".jp2", ".j2k", ".tif", ".tiff", ".heic", ".heif",
    ]
    .into_iter()
    .collect()
}
fn text_thumb_suffixes() -> HashSet<&'static str> {
    [
        ".txt", ".md", ".log", ".csv", ".tsv", ".json", ".yml", ".yaml", ".xml", ".ini", ".conf", ".toml", ".sql",
        ".js", ".mjs", ".ts", ".py", ".java", ".c", ".cc", ".cpp", ".h", ".hpp", ".go", ".rs", ".rb", ".php", ".sh",
        ".bash", ".css", ".html", ".htm", ".tex",
    ]
    .into_iter()
    .collect()
}
fn archive_suffixes() -> HashSet<&'static str> {
    [
        ".zip", ".7z", ".rar", ".tar", ".gz", ".tgz", ".bz2", ".tbz2", ".xz", ".txz", ".iso", ".cab", ".lzh", ".cbz",
        ".cbr", ".jar", ".war", ".apk", ".lz4", ".zst", ".arj", ".z",
    ]
    .into_iter()
    .collect()
}

fn reply(status: StatusCode, body: impl Into<Body>, content_type: &'static str) -> Response {
    let mut r = Response::new(body.into());
    *r.status_mut() = status;
    r.headers_mut().insert("content-type", content_type.parse().unwrap());
    r.headers_mut().insert("cache-control", "no-store".parse().unwrap());
    r
}
fn json_reply(status: StatusCode, value: Value) -> Response {
    reply(status, serde_json::to_vec(&value).unwrap_or_default(), "application/json; charset=utf-8")
}
fn err(status: StatusCode, code: &str) -> Response {
    json_reply(status, json!({"error":code}))
}

fn tool_available(name: &str) -> bool {
    render_process::TOOL_PATH.split(':').any(|directory| {
        std::fs::metadata(Path::new(directory).join(name))
            .ok()
            .is_some_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    })
}
fn tessdata(languages: &str) -> Option<PathBuf> {
    ["/usr/share/tessdata", "/usr/share/tesseract-ocr/5/tessdata", "/usr/share/tesseract-ocr/4.00/tessdata"]
        .into_iter()
        .map(PathBuf::from)
        .find(|directory| {
            languages.split('+').all(|language| directory.join(format!("{language}.traineddata")).is_file())
        })
}
async fn health(State(cfg): State<Arc<RenderConfig>>) -> Response {
    let isolation = crate::renderer_sandbox::status();
    let office_available = cfg.office_ready && tool_available("shnas-office-convert");
    let ready = isolation["available"].as_bool() == Some(true) && office_available;
    json_reply(
        if ready { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE },
        json!({"status":if ready {"ok"}else{"unavailable"},"sandbox":isolation,"office":{"engine":"libreofficekit","available":office_available,"preflight":"synthetic-document-at-startup"},"tools":{"shnas-office-convert":office_available,"soffice":tool_available("soffice"),"magick":tool_available("magick"),"bsdtar":tool_available("bsdtar"),"gs":tool_available("gs"),"pdfinfo":tool_available("pdfinfo"),"pdftotext":tool_available("pdftotext"),"pdftoppm":tool_available("pdftoppm"),"tesseract":tool_available("tesseract")},"text":{"protocol":2,"native_formats":["hwp5","hwpx"],"locations":["page","rendered-page","image-frame","section-paragraph"],"ocr_default":false,"bounds":{"pages":cfg.text_pages,"text_bytes":cfg.text_max,"page_pixels":cfg.ocr_page_pixels,"total_pixels":cfg.ocr_total_pixels,"seconds":cfg.timeout.as_secs()},"ocr_languages":{"kor":tessdata("kor").is_some(),"eng":tessdata("eng").is_some()},"hwp_notice":"본 제품은 한글과컴퓨터의 한글 문서 파일(.hwp) 공개 문서를 참고하여 개발하였습니다."}}),
    )
}

async fn write_body(body: Body, target: &Path, limit: u64) -> Result<u64> {
    let mut stream = body.into_data_stream();
    let mut f = fs::OpenOptions::new().write(true).create_new(true).open(target).await?;
    let mut total = 0u64;
    while let Some(next) = stream.next().await {
        let chunk = next?;
        total = total.checked_add(chunk.len() as u64).context("body-too-large")?;
        if total > limit {
            bail!("body-too-large")
        }
        f.write_all(&chunk).await?;
    }
    f.flush().await?;
    f.set_permissions(std::fs::Permissions::from_mode(0o400)).await?;
    Ok(total)
}

async fn run_cmd(cmd: Command, duration: Duration) -> Result<std::process::Output> {
    render_process::run(cmd, duration, render_process::DIAGNOSTIC_STDOUT).await
}

// This policy removes network coders and programmable image input formats that
// shNAS does not advertise. It is defence in depth, not a filesystem/network
// sandbox for a compromised native decoder or all embedded file references.
const IMAGE_POLICY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<policymap>
  <policy domain="coder" rights="none" pattern="HTTP" />
  <policy domain="coder" rights="none" pattern="HTTPS" />
  <policy domain="coder" rights="none" pattern="FTP" />
  <policy domain="coder" rights="none" pattern="URL" />
  <policy domain="coder" rights="none" pattern="MSL" />
  <policy domain="coder" rights="none" pattern="MVG" />
</policymap>
"#;

// These LibreOffice configuration properties disable document-triggered scripts,
// OLE/DDE and untrusted linked content. Embedded document resources still render.
// converter_command applies the independent kernel filesystem/network policy.
const OFFICE_PROFILE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<oor:items xmlns:oor="http://openoffice.org/2001/registry" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
 <item oor:path="/org.openoffice.Office.Common/Security/Scripting">
  <prop oor:name="DisableMacrosExecution" oor:op="fuse"><value>true</value></prop>
  <prop oor:name="DisableActiveContent" oor:op="fuse"><value>true</value></prop>
  <prop oor:name="BlockUntrustedRefererLinks" oor:op="fuse"><value>true</value></prop>
  <prop oor:name="MacroSecurityLevel" oor:op="fuse"><value>3</value></prop>
 </item>
</oor:items>
"#;

async fn converter_command(program: &str, workspace: &Path) -> Result<Command> {
    let directory = workspace.join("magick-config");
    fs::create_dir_all(&directory).await?;
    fs::write(directory.join("policy.xml"), IMAGE_POLICY).await?;
    let mut command =
        render_process::isolated_command(program, workspace, workspace.parent().context("render-workspace-missing")?);
    command.env("MAGICK_CONFIGURE_PATH", &directory);
    Ok(command)
}

async fn read_rendered(path: &Path, max: usize) -> Result<Vec<u8>> {
    let mut options = fs::OpenOptions::new();
    options.read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    let file = options.open(path).await?;
    let meta = file.metadata().await?;
    if !meta.is_file() {
        bail!("render-invalid-output");
    }
    if meta.len() > max as u64 {
        bail!("render-output-too-large");
    }
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(65536));
    file.take(max as u64 + 1).read_to_end(&mut bytes).await?;
    if bytes.len() > max {
        bail!("render-output-too-large");
    }
    Ok(bytes)
}

async fn convert_office(source: &Path, workspace: &Path, target: &str, cfg: &RenderConfig) -> Result<PathBuf> {
    if !matches!(target, "pdf" | "pptx") {
        bail!("unsupported-office-format")
    }
    let out = workspace.join("out");
    fs::create_dir_all(&out).await?;
    let profile = workspace.join("profile");
    fs::create_dir_all(profile.join("user")).await?;
    fs::write(profile.join("user/registrymodifications.xcu"), OFFICE_PROFILE).await?;
    let produced = out.join(format!("{}.{}", source.file_stem().and_then(|v| v.to_str()).unwrap_or("input"), target));
    let mut cmd = converter_command("shnas-office-convert", workspace).await?;
    cmd.arg(source).arg(&produced).arg(target).arg(&profile);
    let output = run_cmd(cmd, cfg.timeout).await?;
    if output.status.code() == Some(69) {
        bail!("office-engine-unavailable")
    }
    if output.status.success() && fs::metadata(&produced).await.ok().is_some_and(|m| m.is_file() && m.len() > 0) {
        return Ok(produced);
    }
    bail!("office-convert-failed")
}

/// A presence check misses loader/ABI failures and a broken sandbox policy.
/// Validate the installed engine once before accepting requests, with a small
/// synthetic document under the exact same per-conversion isolation.
async fn office_preflight(cfg: &RenderConfig) -> bool {
    if !tool_available("shnas-office-convert") {
        return false;
    }
    let mut probe = cfg.clone();
    probe.timeout = probe.timeout.min(Duration::from_secs(10));
    timeout(probe.timeout, async {
        let private = crate::renderer_sandbox::private_workspace()?;
        let input_tree = fs::canonicalize(private.path()).await?;
        let workspace = input_tree.join("work");
        fs::create_dir(&workspace).await?;
        let source = input_tree.join("input.rtf");
        write_body(Body::from("{\\rtf1\\ansi shNAS office readiness}"), &source, 1024).await?;
        let output = convert_office(&source, &workspace, "pdf", &probe).await?;
        let bytes = read_rendered(&output, 1024 * 1024).await?;
        Ok::<bool, anyhow::Error>(bytes.starts_with(b"%PDF-"))
    })
    .await
    .is_ok_and(|result| result.unwrap_or(false))
}

async fn convert_image(source: &Path, workspace: &Path, cfg: &RenderConfig) -> Result<PathBuf> {
    let suffix = source.extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase();
    let mut raster = source.to_path_buf();
    if matches!(suffix.as_str(), "heic" | "heif") {
        raster = workspace.join("heif.jpg");
        let mut cmd = converter_command("heif-convert", workspace).await?;
        cmd.args(["--quiet", "-q", "84"]).arg(source).arg(&raster);
        let output = run_cmd(cmd, cfg.timeout).await?;
        if !output.status.success() || !fs::metadata(&raster).await.ok().is_some_and(|m| m.is_file() && m.len() > 0) {
            bail!("heif-convert-failed")
        }
    }
    let produced = workspace.join("preview.jpg");
    let mut cmd = converter_command("magick", workspace).await?;
    cmd.arg(format!("{}[0]", raster.display()))
        .args([
            "-auto-orient",
            "-background",
            "white",
            "-flatten",
            "-resize",
            &format!("{}x{}>", cfg.preview_edge, cfg.preview_edge),
            "-quality",
            "84",
        ])
        .arg(&produced);
    let output = run_cmd(cmd, cfg.timeout).await?;
    if output.status.success() && fs::metadata(&produced).await.ok().is_some_and(|m| m.is_file() && m.len() > 0) {
        return Ok(produced);
    }
    bail!("image-convert-failed")
}

async fn convert_thumbnail(
    source: &Path,
    workspace: &Path,
    suffix: &str,
    edge: u32,
    cfg: &RenderConfig,
) -> Result<PathBuf> {
    let mut raster = source.to_path_buf();
    if office_suffixes().contains(suffix) {
        raster = convert_office(source, workspace, "pdf", cfg).await?;
    }
    let produced = workspace.join("thumb.jpg");
    let mut cmd = converter_command("magick", workspace).await?;
    cmd.args(["-density", "110"])
        .arg(format!("{}[0]", raster.display()))
        .args([
            "-auto-orient",
            "-background",
            "white",
            "-flatten",
            "-alpha",
            "remove",
            "-resize",
            &format!("{edge}x{edge}>"),
            "-quality",
            "80",
        ])
        .arg(&produced);
    let output = run_cmd(cmd, cfg.timeout).await?;
    if output.status.success() && fs::metadata(&produced).await.ok().is_some_and(|m| m.is_file() && m.len() > 0) {
        return Ok(produced);
    }
    bail!("thumbnail-convert-failed")
}

async fn convert_text_thumbnail(source: &Path, workspace: &Path, edge: u32, cfg: &RenderConfig) -> Result<PathBuf> {
    let mut raw = Vec::with_capacity(4096);
    fs::File::open(source).await?.take(4096).read_to_end(&mut raw).await?;
    let text = String::from_utf8_lossy(&raw).replace('\t', "    ");
    let body = text.lines().take(14).map(|l| l.chars().take(64).collect::<String>()).collect::<Vec<_>>().join("\n");
    let caption = workspace.join("caption.txt");
    fs::write(&caption, if body.is_empty() { " ".as_bytes() } else { body.as_bytes() }).await?;
    let pango_caption = workspace.join("pango-caption.txt");
    let escaped = body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    fs::write(&pango_caption, if escaped.is_empty() { " ".as_bytes() } else { escaped.as_bytes() }).await?;
    let produced = workspace.join("thumb.jpg");
    for pango in [true, false] {
        let mut cmd = converter_command("magick", workspace).await?;
        cmd.args(["-background", "white", "-fill", "#252621"]);
        if pango {
            cmd.args(["-font", "Noto-Sans-CJK-KR", "-pointsize", "13"])
                .arg(format!("pango:@{}", pango_caption.display()));
        } else {
            cmd.args(["-pointsize", "13"]).arg(format!("text:{}", caption.display()));
        }
        cmd.args(["-bordercolor", "white", "-border", "10", "-resize", &format!("{edge}x{edge}>"), "-quality", "80"])
            .arg(&produced);
        let output = run_cmd(cmd, cfg.timeout.min(Duration::from_secs(45))).await?;
        if output.status.success() && fs::metadata(&produced).await.ok().is_some_and(|m| m.is_file() && m.len() > 0) {
            return Ok(produced);
        }
        let _ = fs::remove_file(&produced).await;
    }
    bail!("text-thumbnail-failed")
}

fn normalized_text(raw: &[u8], max: usize) -> (String, bool) {
    let decoded = String::from_utf8_lossy(raw);
    let mut out = String::with_capacity(decoded.len().min(max));
    let mut truncated = false;
    for c in decoded.chars() {
        let mapped = match c {
            '\r' => '\n',
            '\n' | '\t' => c,
            c if c.is_control() => ' ',
            _ => c,
        };
        if out.len().saturating_add(mapped.len_utf8()) > max {
            truncated = true;
            break;
        }
        out.push(mapped)
    }
    if raw.len() > max {
        truncated = true
    }
    (out, truncated)
}
async fn read_text_output(path: &Path, max: usize) -> Result<(String, bool)> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
        .await?;
    if !file.metadata().await?.is_file() {
        bail!("render-invalid-output")
    };
    let mut raw = Vec::with_capacity(max.saturating_add(1));
    file.take(max.saturating_add(1) as u64).read_to_end(&mut raw).await?;
    Ok(normalized_text(&raw, max))
}
fn parse_pdf_info(bytes: &[u8]) -> Result<u32> {
    let text = std::str::from_utf8(bytes).context("document-invalid-pdf")?;
    let mut pages = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("Encrypted:") {
            if value.trim_start().starts_with("yes") {
                bail!("document-encrypted")
            }
        }
        if let Some(value) = line.strip_prefix("Pages:") {
            if pages.is_some() {
                bail!("document-invalid-pdf")
            }
            pages = Some(value.trim().parse::<u32>().context("document-invalid-pdf")?);
        }
    }
    pages.filter(|pages| *pages > 0).context("document-invalid-pdf")
}
fn parse_image_sizes(bytes: &[u8]) -> Result<Vec<(u64, u64)>> {
    let text = std::str::from_utf8(bytes).context("ocr-invalid-image")?;
    let mut sizes = Vec::new();
    for line in text.lines() {
        let numbers = line.split_whitespace().collect::<Vec<_>>();
        if numbers.len() != 3 {
            bail!("ocr-invalid-image")
        }
        let width = numbers[0].parse::<u64>().context("ocr-invalid-image")?;
        let height = numbers[1].parse::<u64>().context("ocr-invalid-image")?;
        if width == 0 || height == 0 || width.checked_mul(height).is_none() {
            bail!("ocr-pixel-budget")
        }
        sizes.push((width, height));
        if sizes.len() > 500 {
            bail!("ocr-page-budget")
        }
    }
    if sizes.is_empty() {
        bail!("ocr-invalid-image")
    }
    Ok(sizes)
}
async fn png_pixels(path: &Path, max_bytes: u64, max_pixels: u64) -> Result<u64> {
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
        .await?;
    let metadata = file.metadata().await?;
    if !metadata.is_file() || metadata.len() > max_bytes {
        bail!("ocr-image-output-budget")
    }
    let mut header = [0u8; 24];
    file.read_exact(&mut header).await?;
    if &header[..8] != b"\x89PNG\r\n\x1a\n" || &header[12..16] != b"IHDR" {
        bail!("ocr-invalid-image")
    }
    let width = u32::from_be_bytes(header[16..20].try_into()?) as u64;
    let height = u32::from_be_bytes(header[20..24].try_into()?) as u64;
    let pixels = width.checked_mul(height).context("ocr-pixel-budget")?;
    if width == 0 || height == 0 || pixels > max_pixels {
        bail!("ocr-pixel-budget")
    }
    Ok(pixels)
}
fn pixel_edge(pixels: u64) -> u32 {
    ((pixels as f64).sqrt().floor() as u32).clamp(1, 4096)
}
async fn tesseract_text(image: &Path, workspace: &Path, options: &OcrOptions, cfg: &RenderConfig) -> Result<String> {
    let data = tessdata(&options.languages).context("ocr-language-unavailable")?;
    let mut command = converter_command("tesseract", workspace).await?;
    command.arg(image).arg("stdout").arg("--tessdata-dir").arg(data).args([
        "-l",
        &options.languages,
        "--oem",
        "1",
        "--psm",
        "3",
    ]);
    let output = render_process::run(command, cfg.timeout, document_extract::MAX_TEXT_BYTES).await?;
    if !output.status.success() {
        bail!("ocr-extract-failed")
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
async fn extract_pdf_text(
    pdf: &Path,
    workspace: &Path,
    kind: &str,
    options: &OcrOptions,
    cfg: &RenderConfig,
) -> Result<TextExtraction> {
    let mut info = converter_command("pdfinfo", workspace).await?;
    info.arg(pdf);
    let output = render_process::run(info, cfg.timeout, 65_536).await?;
    if !output.status.success() {
        // Poppler does not always emit an Encrypted field when a password is
        // needed, so classify its fixed C-locale diagnostic without exposing it.
        if String::from_utf8_lossy(&output.stderr).to_ascii_lowercase().contains("password") {
            bail!("document-encrypted")
        }
        bail!("document-invalid-pdf")
    }
    let total = parse_pdf_info(&output.stdout)?;
    let count = total.min(cfg.text_pages);
    let mut builder = TextBuilder::new("pdf-text", cfg.text_max);
    builder.result.pages_total = Some(total);
    if total > count {
        builder.result.truncated = true;
        builder.result.warning("page-budget")
    }
    let mut pixels_used = 0u64;
    let mut ocr_used = false;
    let mut embedded_used = false;
    for page in 1..=count {
        if builder.full() {
            builder.result.truncated = true;
            builder.result.warning("text-budget");
            break;
        }
        let page_text = page.to_string();
        let mut command = converter_command("pdftotext", workspace).await?;
        command.args(["-f", &page_text, "-l", &page_text, "-layout", "-enc", "UTF-8"]).arg(pdf).arg("-");
        let output = render_process::run(command, cfg.timeout, document_extract::MAX_TEXT_BYTES).await?;
        if !output.status.success() {
            bail!("pdf-text-extract-failed")
        }
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        let mut method = "pdf-text";
        let sparse = text.chars().filter(|ch| ch.is_alphanumeric()).take(25).count() < 25;
        if sparse && options.enabled {
            let remaining = cfg.ocr_total_pixels.saturating_sub(pixels_used);
            let edge = pixel_edge(cfg.ocr_page_pixels.min(remaining));
            if edge < 512 {
                builder.result.truncated = true;
                builder.result.warning("ocr-pixel-budget");
            } else {
                let stem = workspace.join(format!("ocr-page-{page}"));
                let raster = stem.with_extension("png");
                let mut rasterize = converter_command("pdftoppm", workspace).await?;
                rasterize
                    .args(["-f", &page_text, "-l", &page_text, "-singlefile", "-scale-to", &edge.to_string(), "-png"])
                    .arg(pdf)
                    .arg(&stem);
                let output = run_cmd(rasterize, cfg.timeout).await?;
                if !output.status.success() {
                    bail!("ocr-raster-failed")
                }
                let pixels = png_pixels(
                    &raster,
                    cfg.ocr_page_pixels.saturating_mul(4).saturating_add(1024 * 1024),
                    cfg.ocr_page_pixels.min(remaining),
                )
                .await?;
                pixels_used = pixels_used.checked_add(pixels).context("ocr-pixel-budget")?;
                let recognized = tesseract_text(&raster, workspace, options, cfg).await?;
                let _ = fs::remove_file(&raster).await;
                ocr_used = true;
                if !recognized.trim().is_empty() {
                    text = recognized;
                    method = "ocr";
                }
            }
        } else if sparse && !options.enabled {
            builder.result.warning("ocr-disabled")
        }
        if method == "pdf-text" && !text.trim().is_empty() {
            embedded_used = true
        }
        builder.result.pages_indexed = page;
        builder.push(&text, method, Some(page), Some(kind), None, None);
    }
    if ocr_used {
        builder.result.language = options.languages.clone();
        builder.result.method = if embedded_used { "pdf-text+ocr" } else { "ocr" }.into();
    }
    builder.finish()
}
fn ocr_image_suffix(suffix: &str) -> bool {
    matches!(suffix, ".png" | ".jpg" | ".jpeg" | ".webp" | ".tif" | ".tiff" | ".bmp")
}
async fn extract_image_text(
    source: &Path,
    workspace: &Path,
    options: &OcrOptions,
    cfg: &RenderConfig,
) -> Result<TextExtraction> {
    if !options.enabled {
        bail!("ocr-disabled")
    }
    let mut identify = converter_command("magick", workspace).await?;
    identify.args(["identify", "-ping", "-format", "%w %h %n\n"]).arg(source);
    let output = render_process::run(identify, cfg.timeout, 65_536).await?;
    if !output.status.success() {
        bail!("ocr-invalid-image")
    }
    let sizes = parse_image_sizes(&output.stdout)?;
    let total = sizes.len() as u32;
    let count = total.min(cfg.text_pages);
    let mut builder = TextBuilder::new("ocr", cfg.text_max);
    builder.result.language = options.languages.clone();
    builder.result.pages_total = Some(total);
    if total > count {
        builder.result.truncated = true;
        builder.result.warning("page-budget")
    }
    let mut pixels_used = 0u64;
    for (index, (width, height)) in sizes.into_iter().take(count as usize).enumerate() {
        if builder.full() {
            builder.result.truncated = true;
            builder.result.warning("text-budget");
            break;
        }
        let pixels = width.checked_mul(height).context("ocr-pixel-budget")?;
        if pixels > cfg.ocr_page_pixels {
            bail!("ocr-pixel-budget")
        }
        if pixels > cfg.ocr_total_pixels.saturating_sub(pixels_used) {
            builder.result.truncated = true;
            builder.result.warning("ocr-pixel-budget");
            break;
        }
        pixels_used += pixels;
        let raster = workspace.join(format!("ocr-image-{index}.png"));
        let mut rasterize = converter_command("magick", workspace).await?;
        rasterize
            .arg(format!("{}[{index}]", source.display()))
            .args(["-auto-orient", "-background", "white", "-alpha", "remove", "-strip"])
            .arg(&raster);
        let output = run_cmd(rasterize, cfg.timeout).await?;
        if !output.status.success() {
            bail!("ocr-raster-failed")
        }
        png_pixels(&raster, cfg.ocr_page_pixels.saturating_mul(4).saturating_add(1024 * 1024), cfg.ocr_page_pixels)
            .await?;
        let text = tesseract_text(&raster, workspace, options, cfg).await?;
        let _ = fs::remove_file(&raster).await;
        builder.result.pages_indexed = index as u32 + 1;
        builder.push(&text, "ocr", Some(index as u32 + 1), Some("image"), None, None);
    }
    builder.finish()
}
async fn extract_text(
    source: &Path,
    workspace: &Path,
    suffix: &str,
    options: &OcrOptions,
    cfg: &RenderConfig,
) -> Result<TextExtraction> {
    options.validate()?;
    if text_thumb_suffixes().contains(suffix) {
        let (text, truncated) = read_text_output(source, cfg.text_max).await?;
        let mut builder = TextBuilder::new("plain", cfg.text_max);
        builder.push(&text, "plain", None, None, None, None);
        builder.result.truncated |= truncated;
        return builder.finish();
    }
    if matches!(suffix, ".hwp" | ".hwpx") {
        let executable = std::env::current_exe()?;
        let program = executable.to_str().context("document-parser-unavailable")?;
        let mut command = converter_command(program, workspace).await?;
        command.arg("document-extract").arg(suffix.trim_start_matches('.')).arg(source).arg(cfg.text_max.to_string());
        let output = render_process::run(command, cfg.timeout, TextExtraction::json_limit(cfg.text_max)).await?;
        if !output.status.success() {
            let value: Value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
            let code = value["error"]
                .as_str()
                .filter(|code| code.len() < 64 && code.starts_with("document-"))
                .unwrap_or("document-invalid");
            bail!("{code}")
        }
        let extracted: TextExtraction = serde_json::from_slice(&output.stdout).context("document-invalid-response")?;
        extracted.validate(cfg.text_max)?;
        return Ok(extracted);
    }
    if ocr_image_suffix(suffix) {
        return extract_image_text(source, workspace, options, cfg).await;
    }
    let (pdf, kind) = if suffix == ".pdf" {
        (source.to_path_buf(), "source")
    } else if office_suffixes().contains(suffix) {
        (convert_office(source, workspace, "pdf", cfg).await?, "rendered")
    } else {
        bail!("unsupported-suffix")
    };
    extract_pdf_text(&pdf, workspace, kind, options, cfg).await
}
fn text_error_code(message: &str) -> &'static str {
    if message.contains("unavailable") || message.contains("program-missing") {
        "extractor-unavailable"
    } else if message.contains("encrypted") {
        "document-encrypted"
    } else if message.contains("ocr-disabled") {
        "ocr-disabled"
    } else if message.contains("unsupported") {
        "document-format-unsupported"
    } else if message.contains("budget") || message.contains("too-large") {
        "document-budget-exceeded"
    } else if message.contains("timeout") {
        "extract-timeout"
    } else if message.starts_with("ocr-") {
        "ocr-extract-failed"
    } else {
        "document-invalid"
    }
}

fn mtree_unescape(input: &[u8]) -> String {
    let mut out = Vec::new();
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'\\' && i + 3 < input.len() && input[i + 1..i + 4].iter().all(|b| matches!(b, b'0'..=b'7')) {
            let n = ((input[i + 1] - b'0') * 64 + (input[i + 2] - b'0') * 8 + (input[i + 3] - b'0')) as u8;
            out.push(n);
            i += 4;
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    let s = String::from_utf8_lossy(&out).to_string();
    s.strip_prefix("./").unwrap_or(&s).to_owned()
}
async fn archive_listing(source: &Path, workspace: &Path, cfg: &RenderConfig) -> Result<Vec<Value>> {
    let mut cmd = converter_command("bsdtar", workspace).await?;
    cmd.args(["-cf", "-", "--format=mtree", "--options=!all,type,size,time"]).arg(format!("@{}", source.display()));
    let output = render_process::run(cmd, cfg.timeout.min(Duration::from_secs(60)), 16 * 1024 * 1024).await?;
    if !output.status.success() {
        bail!("archive-list-failed")
    }
    let mut entries = Vec::new();
    for line in output.stdout.split(|b| *b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() || line.starts_with(b"#") || line.starts_with(b"/set") {
            continue;
        }
        let mut split = line.splitn(2, |b| *b == b' ');
        let name = split.next().unwrap_or_default();
        let rest = split.next().unwrap_or_default();
        let mut directory = false;
        let mut size = 0i64;
        let mut modified = 0i64;
        for token in rest.split(|b| *b == b' ') {
            if let Some(pos) = token.iter().position(|b| *b == b'=') {
                let (k, rv) = token.split_at(pos);
                let v = &rv[1..];
                match k {
                    b"type" => directory = v == b"dir",
                    b"size" => size = std::str::from_utf8(v).ok().and_then(|s| s.parse().ok()).unwrap_or(0),
                    b"time" => {
                        modified = std::str::from_utf8(v)
                            .ok()
                            .and_then(|s| s.split('.').next())
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(0)
                    }
                    _ => {}
                }
            }
        }
        entries.push(json!({"name":mtree_unescape(name),"directory":directory,"size":size,"modified":modified}));
        if entries.len() >= cfg.archive_max_entries {
            break;
        }
    }
    Ok(entries)
}
fn valid_member(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('/')
        && !name.contains('\\')
        && !name.chars().any(|c| matches!(c, '*' | '?' | '[' | ']'))
        && name.split('/').filter(|p| !p.is_empty()).all(|p| !matches!(p, "." | ".."))
}
async fn extract_member(source: &Path, workspace: &Path, name: &str, cfg: &RenderConfig) -> Result<Vec<u8>> {
    if !valid_member(name) {
        bail!("archive-member-invalid")
    };
    let listed = archive_listing(source, workspace, cfg)
        .await?
        .into_iter()
        .find(|e| e["name"].as_str().map(|s| s.trim_end_matches('/')) == Some(name.trim_end_matches('/')))
        .context("archive-member-missing")?;
    if listed["directory"].as_bool().unwrap_or(false) {
        bail!("archive-member-is-directory")
    };
    let mut cmd = converter_command("bsdtar", workspace).await?;
    cmd.args(["-xOf"]).arg(source).args(["--", name]);
    let size = listed["size"].as_u64().context("archive-member-size-mismatch")?;
    if size > cfg.max_output as u64 {
        bail!("member-too-large")
    };
    let output = render_process::run(cmd, cfg.timeout, size as usize).await?;
    if !output.status.success() {
        bail!("archive-member-missing")
    };
    if output.stdout.len() as u64 != size {
        bail!("archive-member-size-mismatch")
    };
    Ok(output.stdout)
}

async fn render(
    State(cfg): State<Arc<RenderConfig>>,
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if cfg.secret.is_empty()
        || headers.get("x-docrender-auth").and_then(|v| v.to_str().ok()) != Some(cfg.secret.as_str())
    {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let endpoint = uri.path();
    if !matches!(
        endpoint,
        "/render/pdf"
            | "/render/pptx"
            | "/render/image"
            | "/render/archive"
            | "/render/thumbnail"
            | "/render/member"
            | "/render/text"
    ) {
        return err(StatusCode::NOT_FOUND, "not-found");
    }
    let suffix = headers.get("x-docrender-suffix").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    if !suffix.starts_with('.') || suffix.len() > 12 || !suffix[1..].chars().all(|c| c.is_ascii_alphanumeric()) {
        return err(StatusCode::BAD_REQUEST, "bad-suffix");
    }
    let ocr = OcrOptions {
        enabled: match headers.get("x-docrender-ocr").and_then(|value| value.to_str().ok()).unwrap_or("0") {
            "0" => false,
            "1" => true,
            _ => return err(StatusCode::BAD_REQUEST, "ocr-policy-invalid"),
        },
        languages: headers
            .get("x-docrender-ocr-languages")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("kor+eng")
            .to_owned(),
    };
    if ocr.validate().is_err() {
        return err(StatusCode::BAD_REQUEST, "ocr-languages-unsupported");
    }
    let mut text_cfg = cfg.as_ref().clone();
    if let Some(requested) = headers.get("x-docrender-text-max") {
        let Some(max) = requested
            .to_str()
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|max| *max >= 1 && *max <= document_extract::MAX_TEXT_BYTES)
        else {
            return err(StatusCode::BAD_REQUEST, "text-limit-invalid");
        };
        text_cfg.text_max = text_cfg.text_max.min(max);
    }
    let lane = if endpoint == "/render/text" && text_thumb_suffixes().contains(suffix.as_str()) {
        &cfg.text_slots
    } else {
        &cfg.slots
    };
    let _permit = match lane.try_acquire() {
        Ok(v) => v,
        Err(_) => {
            let mut response = err(StatusCode::SERVICE_UNAVAILABLE, "render-busy");
            response.headers_mut().insert("retry-after", "1".parse().unwrap());
            return response;
        }
    };
    let private = match crate::renderer_sandbox::private_workspace() {
        Ok(v) => v,
        Err(_) => return err(StatusCode::INTERNAL_SERVER_ERROR, "render-io"),
    };
    let input_tree = match fs::canonicalize(private.path()).await {
        Ok(v) => v,
        Err(_) => return err(StatusCode::INTERNAL_SERVER_ERROR, "render-io"),
    };
    let workspace = input_tree.join("work");
    if fs::create_dir(&workspace).await.is_err() {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "render-io");
    };
    let source = input_tree.join(format!("input{suffix}"));
    match timeout(cfg.timeout, write_body(body, &source, cfg.max_body)).await {
        Err(_) => return err(StatusCode::GATEWAY_TIMEOUT, "render-timeout"),
        Ok(Ok(0)) => return err(StatusCode::PAYLOAD_TOO_LARGE, "body-too-large"),
        Ok(Ok(_)) => {}
        Ok(Err(e)) if e.to_string().contains("body-too-large") => {
            return err(StatusCode::PAYLOAD_TOO_LARGE, "body-too-large");
        }
        Ok(Err(_)) => return err(StatusCode::BAD_REQUEST, "short-body"),
    }
    let result: Result<(Vec<u8>, &'static str)> = match timeout(cfg.timeout, async {
        match endpoint {
            "/render/pptx" => {
                if suffix != ".pptx" {
                    bail!("unsupported-suffix")
                };
                let p = convert_office(&source, &workspace, "pptx", &cfg).await?;
                Ok((
                    read_rendered(&p, cfg.max_output).await?,
                    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
                ))
            }
            "/render/pdf" => {
                if !office_suffixes().contains(suffix.as_str()) {
                    bail!("unsupported-suffix")
                };
                let p = convert_office(&source, &workspace, "pdf", &cfg).await?;
                Ok((read_rendered(&p, cfg.max_output).await?, "application/pdf"))
            }
            "/render/image" => {
                if !image_suffixes().contains(suffix.as_str()) {
                    bail!("unsupported-suffix")
                };
                let p = convert_image(&source, &workspace, &cfg).await?;
                Ok((read_rendered(&p, cfg.max_output).await?, "image/jpeg"))
            }
            "/render/thumbnail" => {
                let edge = headers
                    .get("x-docrender-edge")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(320)
                    .clamp(64, 1024);
                let p = if text_thumb_suffixes().contains(suffix.as_str()) {
                    convert_text_thumbnail(&source, &workspace, edge, &cfg).await?
                } else {
                    let mut allowed = image_suffixes();
                    allowed.extend(office_suffixes());
                    allowed.insert(".pdf");
                    if !allowed.contains(suffix.as_str()) {
                        bail!("unsupported-suffix")
                    };
                    convert_thumbnail(&source, &workspace, &suffix, edge, &cfg).await?
                };
                Ok((read_rendered(&p, cfg.max_output).await?, "image/jpeg"))
            }
            "/render/archive" => {
                if !archive_suffixes().contains(suffix.as_str()) {
                    bail!("unsupported-suffix")
                };
                Ok((
                    serde_json::to_vec(&json!({"entries":archive_listing(&source,&workspace,&cfg).await?}))?,
                    "application/json; charset=utf-8",
                ))
            }
            "/render/member" => {
                if !archive_suffixes().contains(suffix.as_str()) {
                    bail!("unsupported-suffix")
                };
                let encoded = headers.get("x-docrender-member").and_then(|v| v.to_str().ok()).context("bad-member")?;
                let member =
                    String::from_utf8(URL_SAFE_NO_PAD.decode(encoded).context("bad-member")?).context("bad-member")?;
                let data = extract_member(&source, &workspace, &member, &cfg).await?;
                if data.len() as u64 > cfg.max_body {
                    bail!("member-too-large")
                };
                if let Some(expected) = headers
                    .get("x-docrender-member-size")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<usize>().ok())
                {
                    if expected != data.len() {
                        bail!("member-size-mismatch")
                    }
                }
                Ok((data, "application/octet-stream"))
            }
            "/render/text" => {
                let extracted = extract_text(&source, &workspace, &suffix, &ocr, &text_cfg).await?;
                Ok((serde_json::to_vec(&extracted)?, "application/json; charset=utf-8"))
            }
            _ => bail!("not-found"),
        }
    })
    .await
    {
        Ok(v) => v,
        Err(_) => Err(anyhow::anyhow!("render-timeout")),
    };
    match result {
        Ok((data, ct)) => reply(StatusCode::OK, data, ct),
        Err(e) => {
            let code = e.to_string();
            if code.contains("render-sandbox-") {
                err(StatusCode::SERVICE_UNAVAILABLE, "render-sandbox-unavailable")
            } else if code == "office-engine-unavailable" {
                err(StatusCode::SERVICE_UNAVAILABLE, "office-engine-unavailable")
            } else if code.contains("render-timeout") {
                err(StatusCode::GATEWAY_TIMEOUT, "render-timeout")
            } else if code.contains("render-output-too-large") {
                err(StatusCode::PAYLOAD_TOO_LARGE, "render-output-too-large")
            } else if code.contains("unsupported-suffix") {
                err(StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported-suffix")
            } else if code.contains("member-too-large") {
                err(StatusCode::PAYLOAD_TOO_LARGE, "member-too-large")
            } else if code.contains("member-size-mismatch") {
                err(StatusCode::CONFLICT, "member-size-mismatch")
            } else if code.contains("bad-member") {
                err(StatusCode::BAD_REQUEST, "bad-member")
            } else if endpoint == "/render/text" {
                let code = text_error_code(&code);
                err(
                    match code {
                        "extractor-unavailable" => StatusCode::SERVICE_UNAVAILABLE,
                        "document-budget-exceeded" => StatusCode::PAYLOAD_TOO_LARGE,
                        "document-format-unsupported" => StatusCode::UNSUPPORTED_MEDIA_TYPE,
                        "extract-timeout" => StatusCode::GATEWAY_TIMEOUT,
                        _ => StatusCode::UNPROCESSABLE_ENTITY,
                    },
                    code,
                )
            } else {
                json_reply(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    json!({"error":code.chars().take(300).collect::<String>()}),
                )
            }
        }
    }
}

pub async fn run() -> Result<()> {
    let host = std::env::var("DOCRENDER_HOST").unwrap_or_else(|_| "0.0.0.0".into());
    let port = std::env::var("DOCRENDER_PORT").ok().and_then(|v| v.parse::<u16>().ok()).unwrap_or(8090);
    let mut cfg = RenderConfig {
        office_ready: false,
        secret: std::env::var("DOCRENDER_SECRET").unwrap_or_default(),
        max_body: std::env::var("DOCRENDER_MAX_BODY")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(256 * 1024 * 1024)
            .clamp(1024, 1024 * 1024 * 1024),
        timeout: Duration::from_secs(
            std::env::var("DOCRENDER_TIMEOUT").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(120).clamp(1, 600),
        ),
        preview_edge: std::env::var("DOCRENDER_PREVIEW_EDGE").ok().and_then(|v| v.parse().ok()).unwrap_or(1600),
        archive_max_entries: std::env::var("DOCRENDER_ARCHIVE_MAX_ENTRIES")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(20_000)
            .clamp(1, 100_000),
        text_max: std::env::var("DOCRENDER_TEXT_MAX_BYTES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(4 * 1024 * 1024)
            .clamp(64 * 1024, 16 * 1024 * 1024),
        text_pages: std::env::var("DOCRENDER_TEXT_MAX_PAGES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(100)
            .clamp(1, 500),
        ocr_page_pixels: std::env::var("DOCRENDER_OCR_PAGE_MAX_PIXELS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(16 * 1024 * 1024)
            .clamp(1024 * 1024, 64 * 1024 * 1024),
        ocr_total_pixels: std::env::var("DOCRENDER_OCR_TOTAL_MAX_PIXELS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(256 * 1024 * 1024)
            .clamp(1024 * 1024, 1024 * 1024 * 1024),
        max_output: std::env::var("DOCRENDER_MAX_OUTPUT_BYTES")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(256 * 1024 * 1024)
            .clamp(1024, 1024 * 1024 * 1024),
        slots: Arc::new(tokio::sync::Semaphore::new(
            std::env::var("DOCRENDER_CONCURRENCY").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(2).clamp(1, 8),
        )),
        text_slots: Arc::new(tokio::sync::Semaphore::new(2)),
    };
    cfg.office_ready = office_preflight(&cfg).await;
    let cfg = Arc::new(cfg);
    let app = Router::new().route("/health", get(health)).route("/render/{*rest}", post(render)).with_state(cfg);
    let listener = tokio::net::TcpListener::bind(format!("{host}:{port}")).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extracted_text_is_bounded_and_control_char_safe() {
        let (text, truncated) = normalized_text(b"hello\0world\r\nmore", 12);
        assert!(truncated);
        assert_eq!(text, "hello world\n");
        assert!(!text.contains('\0'));
    }
}

#[cfg(test)]
mod qa9_process_tests {
    use super::*;
    fn shell(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }
    #[tokio::test]
    async fn successful_output_and_status_are_preserved() {
        let out =
            run_cmd(shell("printf success; printf diagnostic >&2; exit 7"), Duration::from_secs(2)).await.unwrap();
        assert_eq!(out.stdout, b"success");
        assert_eq!(out.stderr, b"diagnostic");
        assert_eq!(out.status.code(), Some(7));
    }
    #[tokio::test]
    async fn timeout_prevents_late_descendant_write() {
        let d = tempfile::tempdir().unwrap();
        let marker = d.path().join("late");
        let mut cmd = shell("(sleep 0.4; printf late >\"$1\") & wait");
        cmd.arg("fixture").arg(&marker);
        assert!(run_cmd(cmd, Duration::from_millis(100)).await.is_err());
        tokio::time::sleep(Duration::from_millis(550)).await;
        assert!(!marker.exists(), "timed-out converter descendants must not keep writing");
    }
    #[tokio::test]
    async fn caller_cancellation_prevents_late_descendant_write() {
        let d = tempfile::tempdir().unwrap();
        let started = d.path().join("started");
        let late = d.path().join("late");
        let mut cmd = shell("printf ready >\"$1\"; (sleep 0.5; printf late >\"$2\") & wait");
        cmd.arg("fixture").arg(&started).arg(&late);
        let task = tokio::spawn(async move { run_cmd(cmd, Duration::from_secs(3)).await });
        for _ in 0..100 {
            if started.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(started.exists());
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        tokio::time::sleep(Duration::from_millis(650)).await;
        assert!(!late.exists(), "cancelled converter descendants must not keep writing");
    }
    #[tokio::test]
    async fn diagnostic_stdout_is_bounded() {
        let result = run_cmd(shell("head -c 2097152 /dev/zero"), Duration::from_secs(3)).await;
        assert!(result.is_err(), "converter diagnostic stdout must not be collected without a budget");
    }
    #[tokio::test]
    async fn diagnostic_stderr_is_bounded() {
        let result = run_cmd(shell("head -c 262144 /dev/zero >&2"), Duration::from_secs(3)).await;
        assert!(result.is_err(), "converter stderr must not be collected without a budget");
    }
    #[tokio::test]
    async fn stdout_at_the_limit_is_not_truncated() {
        let out = run_cmd(shell("head -c 1048576 /dev/zero"), Duration::from_secs(3)).await.unwrap();
        assert_eq!(out.stdout.len(), 1048576);
        assert!(out.status.success());
    }
    #[tokio::test]
    async fn zero_stdout_keeps_binary_stderr() {
        let out = run_cmd(shell("printf '\\000\\377' >&2"), Duration::from_secs(2)).await.unwrap();
        assert!(out.stdout.is_empty());
        assert_eq!(out.stderr, vec![0, 255]);
    }
    #[tokio::test]
    async fn missing_program_is_an_error() {
        let cmd = Command::new("/shnas-qa9-nonexistent-executable");
        assert!(run_cmd(cmd, Duration::from_secs(1)).await.is_err());
    }
}

#[cfg(test)]
mod qa9_output_tests {
    use super::*;
    #[tokio::test]
    async fn result_files_are_bounded_before_return() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("output");
        fs::write(&p, b"hello").await.unwrap();
        assert_eq!(read_rendered(&p, 5).await.unwrap(), b"hello");
        assert!(read_rendered(&p, 4).await.unwrap_err().to_string().contains("render-output-too-large"));
    }
    #[tokio::test]
    async fn result_symlinks_are_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("output");
        let link = dir.path().join("link");
        fs::write(&p, b"private").await.unwrap();
        std::os::unix::fs::symlink(&p, &link).unwrap();
        assert!(read_rendered(&link, 100).await.is_err());
    }
}

#[cfg(test)]
mod ocr_contract_tests {
    use super::*;
    #[test]
    fn pdf_pages_are_explicit_and_encrypted_documents_have_a_distinct_reason() {
        assert_eq!(parse_pdf_info(b"Title: Korean report\nPages: 12\nEncrypted: no\n").unwrap(), 12);
        assert!(
            parse_pdf_info(b"Pages: 2\nEncrypted: yes (print:no)\n").unwrap_err().to_string().contains("encrypted")
        );
        for value in
            [b"Pages: 0\n".as_slice(), b"Pages: -1\n", b"Pages: 2\nPages: 5\n", b"Title: no page information\n"]
        {
            assert!(parse_pdf_info(value).is_err())
        }
    }
    #[test]
    fn ocr_language_and_frame_metadata_cannot_expand_into_command_options() {
        assert!(!OcrOptions::default().enabled);
        for languages in ["kor+eng", "eng+kor", "kor", "eng"] {
            assert!(OcrOptions { enabled: true, languages: languages.into() }.validate().is_ok())
        }
        for languages in ["kor --psm 0", "../eng", "eng+osd", "", "kor;id"] {
            assert!(OcrOptions { enabled: true, languages: languages.into() }.validate().is_err())
        }
        assert_eq!(parse_image_sizes(b"300 200 2\n800 600 2\n").unwrap(), [(300, 200), (800, 600)]);
        for value in [b"0 1 1\n".as_slice(), b"-1 5 1\n", b"18446744073709551615 2 1\n", b"100 200\n"] {
            assert!(parse_image_sizes(value).is_err())
        }
    }
    #[tokio::test]
    async fn raster_dimensions_and_encoded_output_are_bounded_before_ocr() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("raster.png");
        let mut header = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        header.extend_from_slice(&100u32.to_be_bytes());
        header.extend_from_slice(&200u32.to_be_bytes());
        fs::write(&path, &header).await.unwrap();
        assert_eq!(png_pixels(&path, 100, 20_000).await.unwrap(), 20_000);
        assert!(png_pixels(&path, 23, 20_000).await.is_err());
        assert!(png_pixels(&path, 100, 19_999).await.is_err());
        fs::write(&path, b"not a png raster output").await.unwrap();
        assert!(png_pixels(&path, 100, 20_000).await.is_err());
    }
    #[test]
    fn protocol_distinguishes_unavailable_unsupported_encrypted_and_ocr_failure() {
        assert_eq!(text_error_code("render-sandbox-program-missing"), "extractor-unavailable");
        assert_eq!(text_error_code("document-tracked-changes-unsupported"), "document-format-unsupported");
        assert_eq!(text_error_code("document-encrypted"), "document-encrypted");
        assert_eq!(text_error_code("ocr-extract-failed"), "ocr-extract-failed");
        assert_eq!(text_error_code("ocr-pixel-budget"), "document-budget-exceeded");
        for pixels in [1, 1024 * 1024, 16 * 1024 * 1024, 64 * 1024 * 1024] {
            assert!((pixel_edge(pixels) as u64).pow(2) <= pixels)
        }
    }
}
