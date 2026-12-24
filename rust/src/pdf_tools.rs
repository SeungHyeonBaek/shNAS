use crate::{auth::SessionUser, config::Config, files, http_clients, mutations, paths, resource_limits};
use anyhow::{Context, Result, bail};
use once_cell::sync::Lazy;
use regex::Regex;
use reqwest::multipart::{Form, Part};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;
static PAGES: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[1-9][0-9]*(?:-[1-9][0-9]*)?(?:,[1-9][0-9]*(?:-[1-9][0-9]*)?)*$").unwrap());
static SLOTS: Lazy<Arc<tokio::sync::Semaphore>> = Lazy::new(|| {
    Arc::new(tokio::sync::Semaphore::new(
        std::env::var("NAS_PDF_ENGINE_CONCURRENCY").ok().and_then(|v| v.parse().ok()).unwrap_or(2).max(1),
    ))
});
#[derive(Clone, Copy)]
struct Rule {
    endpoint: &'static str,
    min: usize,
    max: usize,
    kind: &'static str,
    fallback: &'static str,
}
fn rules() -> HashMap<&'static str, Rule> {
    [
        ("merge", Rule { endpoint: "/api/v1/general/merge-pdfs", min: 2, max: 100, kind: "pdf", fallback: ".pdf" }),
        ("split", Rule { endpoint: "/api/v1/general/split-pages", min: 1, max: 1, kind: "pdf", fallback: ".zip" }),
        (
            "remove_pages",
            Rule { endpoint: "/api/v1/general/remove-pages", min: 1, max: 1, kind: "pdf", fallback: ".pdf" },
        ),
        (
            "organize",
            Rule { endpoint: "/api/v1/general/rearrange-pages", min: 1, max: 1, kind: "pdf", fallback: ".pdf" },
        ),
        ("rotate", Rule { endpoint: "/api/v1/general/rotate-pdf", min: 1, max: 1, kind: "pdf", fallback: ".pdf" }),
        ("crop", Rule { endpoint: "/api/v1/general/crop", min: 1, max: 1, kind: "pdf", fallback: ".pdf" }),
        ("compress", Rule { endpoint: "/api/v1/misc/compress-pdf", min: 1, max: 1, kind: "pdf", fallback: ".pdf" }),
        ("repair", Rule { endpoint: "/api/v1/misc/repair", min: 1, max: 1, kind: "pdf", fallback: ".pdf" }),
        ("ocr", Rule { endpoint: "/api/v1/misc/ocr-pdf", min: 1, max: 1, kind: "pdf", fallback: ".pdf" }),
        (
            "page_numbers",
            Rule { endpoint: "/api/v1/misc/add-page-numbers", min: 1, max: 1, kind: "pdf", fallback: ".pdf" },
        ),
        (
            "watermark",
            Rule { endpoint: "/api/v1/security/add-watermark", min: 1, max: 1, kind: "pdf", fallback: ".pdf" },
        ),
        ("protect", Rule { endpoint: "/api/v1/security/add-password", min: 1, max: 1, kind: "pdf", fallback: ".pdf" }),
        (
            "unlock",
            Rule { endpoint: "/api/v1/security/remove-password", min: 1, max: 1, kind: "pdf", fallback: ".pdf" },
        ),
        ("sanitize", Rule { endpoint: "/api/v1/security/sanitize-pdf", min: 1, max: 1, kind: "pdf", fallback: ".pdf" }),
        ("flatten", Rule { endpoint: "/api/v1/misc/flatten", min: 1, max: 1, kind: "pdf", fallback: ".pdf" }),
        (
            "remove_blanks",
            Rule { endpoint: "/api/v1/misc/remove-blanks", min: 1, max: 1, kind: "pdf", fallback: ".pdf" },
        ),
        (
            "redact_text",
            Rule { endpoint: "/api/v1/security/auto-redact", min: 1, max: 1, kind: "pdf", fallback: ".pdf" },
        ),
        (
            "images_to_pdf",
            Rule { endpoint: "/api/v1/convert/img/pdf", min: 1, max: 100, kind: "image", fallback: ".pdf" },
        ),
        (
            "file_to_pdf",
            Rule { endpoint: "/api/v1/convert/file/pdf", min: 1, max: 1, kind: "document", fallback: ".pdf" },
        ),
        ("pdf_to_images", Rule { endpoint: "/api/v1/convert/pdf/img", min: 1, max: 1, kind: "pdf", fallback: ".zip" }),
        ("pdf_to_word", Rule { endpoint: "/api/v1/convert/pdf/word", min: 1, max: 1, kind: "pdf", fallback: ".docx" }),
        (
            "pdf_to_presentation",
            Rule { endpoint: "/api/v1/convert/pdf/presentation", min: 1, max: 1, kind: "pdf", fallback: ".pptx" },
        ),
        ("pdf_to_excel", Rule { endpoint: "/api/v1/convert/pdf/xlsx", min: 1, max: 1, kind: "pdf", fallback: ".xlsx" }),
        (
            "pdf_to_markdown",
            Rule { endpoint: "/api/v1/convert/pdf/markdown", min: 1, max: 1, kind: "pdf", fallback: ".md" },
        ),
        ("pdf_to_pdfa", Rule { endpoint: "/api/v1/convert/pdf/pdfa", min: 1, max: 1, kind: "pdf", fallback: ".pdf" }),
        (
            "extract_images",
            Rule { endpoint: "/api/v1/misc/extract-images", min: 1, max: 1, kind: "pdf", fallback: ".zip" },
        ),
    ]
    .into_iter()
    .collect()
}
fn suffix(path: &Path) -> String {
    path.extension().and_then(|v| v.to_str()).map(|v| format!(".{}", v.to_ascii_lowercase())).unwrap_or_default()
}
fn accepts(kind: &str, path: &Path) -> bool {
    let s = suffix(path);
    let images = [".jpg", ".jpeg", ".png", ".webp", ".gif", ".bmp", ".tif", ".tiff", ".heic", ".heif", ".avif"];
    let docs = [
        ".doc", ".docx", ".odt", ".rtf", ".xls", ".xlsx", ".ods", ".csv", ".ppt", ".pptx", ".odp", ".txt", ".md",
        ".html", ".htm", ".svg", ".epub", ".eml",
    ];
    (kind == "pdf" && s == ".pdf")
        || (kind == "image" && images.contains(&s.as_str()))
        || (kind == "document" && docs.contains(&s.as_str()))
}
fn pages(v: Option<&Value>) -> Result<String> {
    let t = v.and_then(Value::as_str).unwrap_or("all").trim().replace(' ', "");
    if t == "all" {
        return Ok(t);
    }
    if t.is_empty() || t.len() > 512 || !PAGES.is_match(&t) {
        bail!("pdf-tool-invalid-pages")
    };
    Ok(t)
}
fn b(opts: &serde_json::Map<String, Value>, key: &str, default: bool) -> Result<bool> {
    match opts.get(key) {
        None => Ok(default),
        Some(Value::Bool(v)) => Ok(*v),
        _ => bail!("pdf-tool-invalid-option"),
    }
}
fn i(opts: &serde_json::Map<String, Value>, key: &str, default: i64, min: i64, max: i64) -> Result<i64> {
    let v = match opts.get(key) {
        None => default,
        Some(Value::Bool(_)) => bail!("pdf-tool-invalid-option"),
        Some(Value::Number(n)) => {
            if let Some(v) = n.as_i64() {
                v
            } else if let Some(v) = n.as_f64() {
                v as i64
            } else {
                bail!("pdf-tool-invalid-option")
            }
        }
        Some(Value::String(v)) => v.parse::<i64>().map_err(|_| anyhow::anyhow!("pdf-tool-invalid-option"))?,
        _ => bail!("pdf-tool-invalid-option"),
    };
    if v < min || v > max {
        bail!("pdf-tool-invalid-option")
    };
    Ok(v)
}
fn n(opts: &serde_json::Map<String, Value>, key: &str, default: f64, min: f64, max: f64) -> Result<f64> {
    let v = match opts.get(key) {
        None => default,
        Some(Value::Bool(_)) => bail!("pdf-tool-invalid-option"),
        Some(Value::Number(n)) => n.as_f64().context("pdf-tool-invalid-option")?,
        Some(Value::String(v)) => v.parse::<f64>().map_err(|_| anyhow::anyhow!("pdf-tool-invalid-option"))?,
        _ => bail!("pdf-tool-invalid-option"),
    };
    if !v.is_finite() || v < min || v > max {
        bail!("pdf-tool-invalid-option")
    };
    Ok(v)
}
fn field(k: &str, v: impl ToString) -> (String, String) {
    (k.to_owned(), v.to_string())
}
fn fields(op: &str, value: &Value) -> Result<Vec<(String, String)>> {
    let opts = value.as_object().context("pdf-tool-invalid-option")?;
    let allowed: HashMap<&str, HashSet<&str>> = [
        ("merge", ["toc"].into_iter().collect()),
        ("split", ["pages"].into_iter().collect()),
        ("remove_pages", ["pages"].into_iter().collect()),
        ("organize", ["pages", "mode"].into_iter().collect()),
        ("rotate", ["angle"].into_iter().collect()),
        ("crop", HashSet::new()),
        ("compress", ["level", "grayscale"].into_iter().collect()),
        ("repair", HashSet::new()),
        ("ocr", ["languages", "deskew", "clean", "force"].into_iter().collect()),
        ("page_numbers", ["pages", "position", "start", "text", "size"].into_iter().collect()),
        ("watermark", ["text", "opacity", "rotation", "size", "color"].into_iter().collect()),
        ("protect", ["password"].into_iter().collect()),
        ("unlock", ["password"].into_iter().collect()),
        ("sanitize", ["metadata", "links"].into_iter().collect()),
        ("flatten", ["forms_only"].into_iter().collect()),
        ("remove_blanks", ["white_percent"].into_iter().collect()),
        ("redact_text", ["text", "regex", "whole_word"].into_iter().collect()),
        ("images_to_pdf", ["fit", "grayscale", "auto_rotate"].into_iter().collect()),
        ("file_to_pdf", HashSet::new()),
        ("pdf_to_images", ["pages", "format", "dpi", "grayscale"].into_iter().collect()),
        ("pdf_to_word", ["format"].into_iter().collect()),
        ("pdf_to_presentation", ["format"].into_iter().collect()),
        ("pdf_to_excel", ["pages"].into_iter().collect()),
        ("pdf_to_markdown", HashSet::new()),
        ("pdf_to_pdfa", ["format", "strict"].into_iter().collect()),
        ("extract_images", ["format"].into_iter().collect()),
    ]
    .into_iter()
    .collect();
    let Some(valid) = allowed.get(op) else { bail!("pdf-tool-invalid-option") };
    if opts.keys().any(|k| !valid.contains(k.as_str())) {
        bail!("pdf-tool-invalid-option")
    };
    let tf = |x: bool| if x { "true" } else { "false" };
    let mut out = Vec::new();
    match op {
        "merge" => {
            out.extend([
                field("sortType", "orderProvided"),
                field("removeCertSign", true),
                field("generateToc", b(opts, "toc", false)?),
            ]);
        }
        "split" | "remove_pages" => out.push(field("pageNumbers", pages(opts.get("pages"))?)),
        "organize" => {
            let mode = opts.get("mode").and_then(Value::as_str).unwrap_or("CUSTOM");
            if !["CUSTOM", "REVERSE_ORDER", "DUPLEX_SORT", "BOOKLET_SORT", "ODD_EVEN_SPLIT", "DUPLICATE"]
                .contains(&mode)
            {
                bail!("pdf-tool-invalid-option")
            };
            out.extend([field("pageNumbers", pages(opts.get("pages"))?), field("customMode", mode)]);
        }
        "rotate" => out.push(field("angle", i(opts, "angle", 90, 0, 270)?)),
        "crop" => out.extend([field("autoCrop", true), field("removeDataOutsideCrop", true)]),
        "compress" => out.extend([
            field("optimizeLevel", i(opts, "level", 5, 1, 9)?),
            field("expectedOutputSize", "25KB"),
            field("linearize", true),
            field("normalize", false),
            field("grayscale", b(opts, "grayscale", false)?),
        ]),
        "repair" => {}
        "ocr" => {
            let langs = opts
                .get("languages")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_else(|| vec![json!("eng"), json!("kor")]);
            if langs.is_empty() || langs.len() > 4 {
                bail!("pdf-tool-invalid-option")
            };
            for lang in langs {
                let lang = lang.as_str().context("pdf-tool-invalid-option")?;
                if !["eng", "kor", "jpn", "chi_sim", "deu", "fra", "por"].contains(&lang) {
                    bail!("pdf-tool-invalid-option")
                };
                out.push(field("languages", lang));
            }
            out.extend([
                field("deskew", b(opts, "deskew", true)?),
                field("clean", b(opts, "clean", false)?),
                field("cleanFinal", false),
                field("ocrType", if b(opts, "force", false)? { "force-ocr" } else { "skip-text" }),
                field("ocrRenderType", "sandwich"),
                field("removeImagesAfter", false),
            ]);
        }
        "page_numbers" => {
            let text = opts.get("text").and_then(Value::as_str).unwrap_or("{n}");
            if text.len() > 80 || text.chars().any(|c| c < ' ') {
                bail!("pdf-tool-invalid-option")
            };
            let p = pages(opts.get("pages"))?;
            out.extend([
                field("pageNumbers", &p),
                field("pagesToNumber", p),
                field("customMargin", "medium"),
                field("fontSize", n(opts, "size", 12.0, 6.0, 72.0)?),
                field("fontType", "helvetica"),
                field("fontColor", "#000000"),
                field("position", i(opts, "position", 8, 1, 9)?),
                field("startingNumber", i(opts, "start", 1, 0, 1_000_000)?),
                field("customText", text),
            ]);
        }
        "watermark" => {
            let text = opts.get("text").and_then(Value::as_str).unwrap_or("").trim();
            let color = opts.get("color").and_then(Value::as_str).unwrap_or("#707070");
            if text.is_empty()
                || text.len() > 200
                || text.chars().any(|c| c < ' ')
                || !Regex::new(r"^#[0-9A-Fa-f]{6}$").unwrap().is_match(color)
            {
                bail!("pdf-tool-invalid-option")
            };
            out.extend([
                field("watermarkType", "text"),
                field("watermarkText", text),
                field("alphabet", if text.chars().any(|c| !c.is_ascii()) { "korean" } else { "roman" }),
                field("fontSize", n(opts, "size", 30.0, 6.0, 144.0)?),
                field("rotation", n(opts, "rotation", 45.0, -360.0, 360.0)?),
                field("opacity", n(opts, "opacity", 0.35, 0.05, 1.0)?),
                field("widthSpacer", 50),
                field("heightSpacer", 50),
                field("customColor", color),
                field("convertPDFToImage", false),
            ]);
        }
        "protect" | "unlock" => {
            let pass = opts.get("password").and_then(Value::as_str).unwrap_or("");
            if pass.is_empty() || pass.len() > 256 || pass.chars().any(|c| c < ' ') {
                bail!("pdf-tool-invalid-password")
            };
            out.push(field("password", pass));
            if op == "protect" {
                out.extend([
                    field("ownerPassword", pass),
                    field("keyLength", 256),
                    field("preventAssembly", false),
                    field("preventExtractContent", false),
                    field("preventExtractForAccessibility", false),
                    field("preventFillInForm", false),
                    field("preventModify", false),
                    field("preventModifyAnnotations", false),
                    field("preventPrinting", false),
                    field("preventPrintingFaithful", false),
                ]);
            }
        }
        "sanitize" => out.extend([
            field("removeJavaScript", true),
            field("removeEmbeddedFiles", true),
            field("removeXMPMetadata", b(opts, "metadata", false)?),
            field("removeMetadata", b(opts, "metadata", false)?),
            field("removeLinks", b(opts, "links", false)?),
            field("removeFonts", false),
        ]),
        "flatten" => out.extend([field("flattenOnlyForms", b(opts, "forms_only", true)?), field("renderDpi", 150)]),
        "remove_blanks" => {
            out.extend([field("threshold", 10), field("whitePercent", n(opts, "white_percent", 99.8, 90.0, 100.0)?)])
        }
        "redact_text" => {
            let text = opts.get("text").and_then(Value::as_str).unwrap_or("").trim();
            if text.is_empty() || text.len() > 1000 || text.chars().any(|c| c < ' ' && c != '\n' && c != '\t') {
                bail!("pdf-tool-invalid-option")
            };
            out.extend([
                field("listOfText", text),
                field("useRegex", b(opts, "regex", false)?),
                field("wholeWordSearch", b(opts, "whole_word", true)?),
                field("redactColor", "#000000"),
                field("customPadding", 1),
                field("convertPDFToImage", false),
            ]);
        }
        "images_to_pdf" => {
            let fit = opts.get("fit").and_then(Value::as_str).unwrap_or("maintainAspectRatio");
            if !["fillPage", "fitDocumentToImage", "maintainAspectRatio"].contains(&fit) {
                bail!("pdf-tool-invalid-option")
            };
            out.extend([
                field("fitOption", fit),
                field("colorType", if b(opts, "grayscale", false)? { "greyscale" } else { "color" }),
                field("autoRotate", b(opts, "auto_rotate", true)?),
            ]);
        }
        "file_to_pdf" => {}
        "pdf_to_images" => {
            let fmt = opts.get("format").and_then(Value::as_str).unwrap_or("jpeg");
            if !["png", "jpeg", "webp"].contains(&fmt) {
                bail!("pdf-tool-invalid-option")
            };
            out.extend([
                field("pageNumbers", pages(opts.get("pages"))?),
                field("imageFormat", fmt),
                field("singleOrMultiple", "multiple"),
                field("colorType", if b(opts, "grayscale", false)? { "greyscale" } else { "color" }),
                field("dpi", i(opts, "dpi", 150, 72, 600)?),
                field("includeAnnotations", true),
            ]);
        }
        "pdf_to_word" => {
            let fmt = opts.get("format").and_then(Value::as_str).unwrap_or("docx");
            if !["docx", "odt"].contains(&fmt) {
                bail!("pdf-tool-invalid-option")
            };
            out.push(field("outputFormat", fmt));
        }
        "pdf_to_presentation" => {
            let fmt = opts.get("format").and_then(Value::as_str).unwrap_or("pptx");
            if !["pptx", "odp"].contains(&fmt) {
                bail!("pdf-tool-invalid-option")
            };
            out.push(field("outputFormat", fmt));
        }
        "pdf_to_excel" => out.push(field("pageNumbers", pages(opts.get("pages"))?)),
        "pdf_to_markdown" => {}
        "pdf_to_pdfa" => {
            let fmt = opts.get("format").and_then(Value::as_str).unwrap_or("pdfa-2b");
            if !["pdfa-1", "pdfa-2b", "pdfa-3b"].contains(&fmt) {
                bail!("pdf-tool-invalid-option")
            };
            out.extend([field("outputFormat", fmt), field("strict", b(opts, "strict", false)?)]);
        }
        "extract_images" => {
            let fmt = opts.get("format").and_then(Value::as_str).unwrap_or("png");
            if !["png", "jpeg"].contains(&fmt) {
                bail!("pdf-tool-invalid-option")
            };
            out.push(field("format", fmt));
        }
        _ => bail!("pdf-tool-unsupported"),
    };
    let _ = tf;
    Ok(out)
}

pub fn available() -> bool {
    engine().is_ok()
}
fn engine() -> Result<url::Url> {
    let raw = std::env::var("NAS_PDF_ENGINE_URL").unwrap_or_default();
    let url = url::Url::parse(raw.trim_end_matches('/')).map_err(|_| anyhow::anyhow!("pdf-tool-unavailable"))?;
    if url.scheme() != "http" || url.host_str().is_none() {
        bail!("pdf-tool-unavailable")
    };
    Ok(url)
}
async fn run_engine(
    rule: Rule,
    sources: &[PathBuf],
    form_fields: Vec<(String, String)>,
) -> Result<(tempfile::TempPath, String)> {
    let base = engine()?;
    let wait = std::env::var("NAS_PDF_ENGINE_QUEUE_WAIT").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(5);
    let _permit = tokio::time::timeout(Duration::from_secs(wait.max(1)), SLOTS.clone().acquire_owned())
        .await
        .map_err(|_| anyhow::anyhow!("pdf-tool-busy"))??;
    let mut form = Form::new();
    for (k, v) in form_fields {
        form = form.text(k, v)
    }
    for (index, source) in sources.iter().enumerate() {
        let meta = tokio::fs::metadata(source).await?;
        let file = tokio::fs::File::open(source).await?;
        let name = format!("input-{:03}{}", index + 1, suffix(source));
        let ct = mime_guess::from_path(&name).first_raw().unwrap_or("application/octet-stream");
        let part = Part::stream_with_length(reqwest::Body::wrap_stream(ReaderStream::new(file)), meta.len())
            .file_name(name)
            .mime_str(ct)?;
        form = form.part("fileInput", part)
    }
    let endpoint = base.join(rule.endpoint.trim_start_matches('/'))?;
    let timeout = std::env::var("NAS_PDF_ENGINE_TIMEOUT").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(300);
    let response = http_clients::internal()
        .post(endpoint)
        .timeout(Duration::from_secs(timeout.max(30)))
        .multipart(form)
        .send()
        .await?;
    if !response.status().is_success() {
        if response.status().as_u16() == 504 {
            bail!("pdf-tool-timeout")
        };
        bail!("pdf-tool-processing-failed")
    };
    let ct = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_owned();
    let max = std::env::var("NAS_PDF_ENGINE_MAX_OUTPUT")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(1024 * 1024 * 1024);
    let named = tempfile::Builder::new().prefix("shnas-pdf-").tempfile()?;
    let persist = named.into_temp_path();
    let mut out = tokio::fs::OpenOptions::new().write(true).truncate(true).open(&persist).await?;
    let mut stream = response.bytes_stream();
    use futures_util::StreamExt;
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        total = total.saturating_add(chunk.len() as u64);
        if total > max {
            let _ = tokio::fs::remove_file(&persist).await;
            bail!("pdf-tool-result-too-large")
        };
        use tokio::io::AsyncWriteExt;
        out.write_all(&chunk).await?
    }
    out.flush().await?;
    drop(out);
    if total == 0 {
        let _ = tokio::fs::remove_file(&persist).await;
        bail!("pdf-tool-processing-failed")
    };
    Ok((persist, ct))
}
fn content_suffix(ct: &str, fallback: &str) -> String {
    match ct {
        "application/pdf" => ".pdf",
        "application/zip" | "application/x-zip-compressed" => ".zip",
        "image/png" => ".png",
        "image/jpeg" => ".jpg",
        "image/webp" => ".webp",
        "text/markdown" => ".md",
        "text/plain" => ".txt",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => ".docx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => ".pptx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => ".xlsx",
        _ => fallback,
    }
    .to_owned()
}
fn publish(config: &Config, user: &SessionUser, scope: &str, root: &Path, target: &Path, source: &Path) -> Result<()> {
    let size = fs::metadata(source)?.len();
    let owner = mutations::quota_owner_id(user, scope);
    let reservation = mutations::check_quota(config, owner.as_deref(), root, scope, size)?;
    let result = (|| -> Result<()> {
        let staging =
            mutations::internal_dir(root, ".uploads")?.join(format!("pdf-tool-{}", crate::security::random_token(18)));
        fs::copy(source, &staging)?;
        let f = fs::OpenOptions::new().read(true).open(&staging)?;
        f.sync_all()?;
        mutations::rename_noreplace(&staging, target)?;
        mutations::cooperative_permissions(target)?;
        Ok(())
    })();
    mutations::release_quota(config, reservation.as_deref());
    result
}
pub async fn execute(config: &Config, user: &SessionUser, body: &Value) -> Result<Value> {
    let obj = body.as_object().context("invalid-pdf-tool-dto")?;
    let exact = ["v", "scope", "paths", "operation", "options", "destination", "name"];
    if obj.len() != exact.len()
        || body.get("v").and_then(Value::as_i64) != Some(1)
        || exact.iter().any(|k| !obj.contains_key(*k))
    {
        bail!("invalid-pdf-tool-dto")
    };
    if user.guest {
        bail!("forbidden")
    };
    let scope = body["scope"].as_str().context("invalid-pdf-tool-dto")?;
    let op = body["operation"].as_str().context("invalid-pdf-tool-dto")?;
    let rule = *rules().get(op).context("invalid-pdf-tool-dto")?;
    let raw = body["paths"].as_array().context("invalid-pdf-tool-dto")?;
    if raw.len() < rule.min || raw.len() > rule.max {
        bail!("invalid-pdf-tool-input-count")
    };
    let names = raw
        .iter()
        .map(|v| v.as_str().map(ToOwned::to_owned))
        .collect::<Option<Vec<_>>>()
        .context("invalid-pdf-tool-dto")?;
    let unique = names.iter().collect::<HashSet<_>>();
    if unique.len() != names.len() {
        bail!("invalid-pdf-tool-input-count")
    };
    let root = crate::auth::scope_root(config, user, scope)?;
    mutations::require_scope_write(config, user, scope)?;
    let max_source = std::env::var("NAS_PDF_ENGINE_MAX_SOURCE")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(512 * 1024 * 1024);
    let mut total = 0u64;
    let mut sources = Vec::new();
    for raw in names {
        let p = paths::user_path(&root, &raw)?;
        let m = fs::symlink_metadata(&p)?;
        if m.file_type().is_symlink() || !m.is_file() {
            bail!("not-found")
        };
        if !accepts(rule.kind, &p) {
            bail!("pdf-tool-input-unsupported")
        };
        total = total.saturating_add(m.len());
        if total > max_source {
            bail!("pdf-tool-source-too-large")
        };
        sources.push(p)
    }
    let destination = paths::user_path(&root, body["destination"].as_str().context("invalid-pdf-tool-dto")?)?;
    if destination.symlink_metadata().ok().is_some_and(|m| m.file_type().is_symlink()) || !destination.is_dir() {
        bail!("destination-not-found")
    };
    let form = fields(op, &body["options"])?;
    engine()?;
    let memory_bytes = resource_limits::pdf_request_bytes(total, op);
    let _memory_lease = resource_limits::acquire(config, resource_limits::PDF, memory_bytes, 420).await.ok();
    let (result, ct) = run_engine(rule, &sources, form).await?;
    let suffix = content_suffix(&ct, rule.fallback);
    let raw_name = body["name"].as_str().unwrap_or("").trim();
    let mut name = if raw_name.is_empty() {
        format!("{}-{op}", sources[0].file_stem().and_then(|v| v.to_str()).unwrap_or("result"))
    } else {
        raw_name.to_owned()
    };
    paths::valid_name(&name)?;
    if !name.to_ascii_lowercase().ends_with(&suffix) {
        name.push_str(&suffix)
    }
    let target = destination.join(&name);
    if target.exists() {
        let _ = fs::remove_file(&result);
        bail!("destination-exists")
    };
    let published = publish(config, user, scope, &root, &target, &result);
    let _ = fs::remove_file(&result);
    published?;
    let relative = files::rel(&target, &root)?;
    if scope == "shared" {
        mutations::register_shared_owner(config, &user.id, &relative)?
    }
    let size = target.metadata()?.len();
    mutations::audit_event(
        config,
        &user.id,
        "file.pdf-tool",
        &relative,
        json!({"operation":op,"inputs":sources.len(),"bytes":size}),
    )?;
    Ok(
        json!({"v":1,"operation":op,"path":relative,"name":target.file_name().and_then(|v|v.to_str()).unwrap_or(""),"size":size,"type":mime_guess::from_path(&target).first_raw().unwrap_or(&ct)}),
    )
}
