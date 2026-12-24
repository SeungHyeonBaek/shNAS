//! Shared conditional/range semantics for descriptor-backed file responses.
//! RFC 9110 sections 13.1, 13.2 and 14.2. Authorization and scan policy run first.
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use chrono::{DateTime, NaiveDateTime, Utc};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub status: StatusCode,
    pub start: u64,
    pub length: u64,
    pub content_range: Option<String>,
}

impl Selection {
    fn full(size: u64) -> Self {
        Self { status: StatusCode::OK, start: 0, length: size, content_range: None }
    }
    fn empty(status: StatusCode) -> Self {
        Self { status, start: 0, length: 0, content_range: None }
    }
    fn unsatisfiable(size: u64) -> Self {
        Self { content_range: Some(format!("bytes */{size}")), ..Self::empty(StatusCode::RANGE_NOT_SATISFIABLE) }
    }
    pub fn has_representation(&self) -> bool {
        matches!(self.status, StatusCode::OK | StatusCode::PARTIAL_CONTENT)
    }
}

fn field<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok()).map(str::trim)
}

/// Until the gateway shares this exact validator contract, conditionals are
/// evaluated against the opened descriptor. Ordinary full GETs still offload.
pub fn needs_application_response(headers: &HeaderMap, method: &Method) -> bool {
    *method != Method::GET
        || ["range", "if-range", "if-match", "if-none-match", "if-modified-since", "if-unmodified-since"]
            .iter()
            .any(|name| headers.contains_key(*name))
}

pub fn etag_list_matches(raw: &str, current: &str, weak: bool) -> bool {
    if raw.trim() == "*" {
        return true;
    }
    // Quoted opaque-tags may themselves contain commas. Split only outside quotes.
    let mut quoted = false;
    let mut start = 0;
    let mut candidates = Vec::new();
    for (i, c) in raw.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if c == ',' && !quoted {
            candidates.push(raw[start..i].trim());
            start = i + 1;
        }
    }
    candidates.push(raw[start..].trim());
    let normalize = |tag: &str| tag.strip_prefix("W/").unwrap_or(tag).to_owned();
    let target = normalize(current);
    candidates.into_iter().any(|candidate| {
        let value = normalize(candidate);
        value.starts_with('"')
            && value.ends_with('"')
            && value.len() >= 2
            && (weak || (!candidate.starts_with("W/") && !current.starts_with("W/")))
            && value == target
    })
}

pub fn http_date(raw: &str) -> Option<i64> {
    if let Ok(value) = DateTime::parse_from_rfc2822(raw) {
        return Some(value.timestamp());
    }
    for format in ["%A, %d-%b-%y %H:%M:%S GMT", "%a %b %e %H:%M:%S %Y"] {
        if let Ok(value) = NaiveDateTime::parse_from_str(raw, format) {
            return Some(value.and_utc().timestamp());
        }
    }
    None
}

fn modified_seconds(modified: SystemTime) -> Option<i64> {
    modified.duration_since(UNIX_EPOCH).ok().and_then(|v| i64::try_from(v.as_secs()).ok())
}

pub fn last_modified(modified: SystemTime) -> Option<String> {
    DateTime::<Utc>::from_timestamp(modified_seconds(modified)?, 0)
        .map(|v| v.format("%a, %d %b %Y %H:%M:%S GMT").to_string())
}

pub fn select(headers: &HeaderMap, method: &Method, size: u64, etag: &str, modified: SystemTime) -> Selection {
    let modified = modified_seconds(modified);
    if let Some(value) = field(headers, "if-match") {
        if !etag_list_matches(value, etag, false) {
            return Selection::empty(StatusCode::PRECONDITION_FAILED);
        }
    } else if let Some(value) = field(headers, "if-unmodified-since").and_then(http_date) {
        if modified.is_some_and(|mtime| mtime > value) {
            return Selection::empty(StatusCode::PRECONDITION_FAILED);
        }
    }
    if let Some(value) = field(headers, "if-none-match") {
        if etag_list_matches(value, etag, true) {
            return Selection::empty(if matches!(*method, Method::GET | Method::HEAD) {
                StatusCode::NOT_MODIFIED
            } else {
                StatusCode::PRECONDITION_FAILED
            });
        }
    } else if matches!(*method, Method::GET | Method::HEAD) {
        if let Some(value) = field(headers, "if-modified-since").and_then(http_date) {
            if modified.is_some_and(|mtime| mtime <= value) {
                return Selection::empty(StatusCode::NOT_MODIFIED);
            }
        }
    }
    if *method != Method::GET {
        return Selection::full(size);
    }
    let Some(raw) = field(headers, "range") else {
        return Selection::full(size);
    };
    if let Some(value) = field(headers, "if-range") {
        // Unlike If-Unmodified-Since, date If-Range requires an exact match.
        let matches = if value.starts_with('"') || value.starts_with("W/") {
            !value.starts_with("W/") && !etag.starts_with("W/") && value == etag
        } else {
            http_date(value).is_some_and(|value| modified == Some(value))
        };
        if !matches {
            return Selection::full(size);
        }
    }
    let Some(spec) = raw.strip_prefix("bytes=") else {
        return Selection::full(size);
    };
    // Multipart ranges are deliberately ignored (200), never incorrectly emitted
    // as one part or reflected into an unbounded multipart allocation.
    if spec.contains(',') {
        return Selection::full(size);
    }
    let Some((left, right)) = spec.split_once('-') else {
        return Selection::unsatisfiable(size);
    };
    let parse = |value: &str| {
        (!value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())).then(|| value.parse::<u64>().ok()).flatten()
    };
    let (start, end) = if left.is_empty() {
        let Some(suffix) = parse(right).filter(|v| *v > 0) else {
            return Selection::unsatisfiable(size);
        };
        (size.saturating_sub(suffix), size.saturating_sub(1))
    } else {
        let Some(start) = parse(left) else {
            return Selection::unsatisfiable(size);
        };
        let end = if right.is_empty() {
            size.saturating_sub(1)
        } else {
            let Some(end) = parse(right) else {
                return Selection::unsatisfiable(size);
            };
            end
        };
        (start, end.min(size.saturating_sub(1)))
    };
    if size == 0 || start >= size || start > end {
        return Selection::unsatisfiable(size);
    }
    Selection {
        status: StatusCode::PARTIAL_CONTENT,
        start,
        length: end - start + 1,
        content_range: Some(format!("bytes {start}-{end}/{size}")),
    }
}

pub fn apply_headers(headers: &mut HeaderMap, selection: &Selection, etag: &str, modified: SystemTime) {
    if let Ok(value) = HeaderValue::from_str(etag) {
        headers.insert("etag", value);
    }
    if let Some(value) = last_modified(modified).and_then(|v| HeaderValue::from_str(&v).ok()) {
        headers.insert("last-modified", value);
    }
    headers.insert("accept-ranges", HeaderValue::from_static("bytes"));
    // 304 must not carry the empty body's size as the representation length.
    if selection.status != StatusCode::NOT_MODIFIED {
        headers.insert("content-length", HeaderValue::from_str(&selection.length.to_string()).unwrap());
    }
    if let Some(value) = &selection.content_range {
        headers.insert("content-range", HeaderValue::from_str(value).unwrap());
    }
}

/// Stream the already authorized descriptor, never reopen its pathname.
pub async fn serve_opened(
    file: std::fs::File,
    label: &str,
    headers: &HeaderMap,
    method: &Method,
    content_type: Option<&str>,
    etag: Option<&str>,
    modified: Option<SystemTime>,
) -> axum::response::Response {
    use axum::{
        body::Body,
        response::{IntoResponse, Response},
    };
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    use tokio_util::io::ReaderStream;
    let meta = match file.metadata() {
        Ok(v) if v.is_file() => v,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let current_etag = etag.map(ToOwned::to_owned).unwrap_or_else(|| crate::sync_catalog::metadata_etag(&meta));
    let modified = modified.unwrap_or_else(|| meta.modified().unwrap_or(UNIX_EPOCH));
    let selection = select(headers, method, meta.len(), &current_etag, modified);
    let body = if *method == Method::HEAD || !selection.has_representation() {
        Body::empty()
    } else {
        let mut file = tokio::fs::File::from_std(file);
        if file.seek(std::io::SeekFrom::Start(selection.start)).await.is_err() {
            return StatusCode::NOT_FOUND.into_response();
        }
        crate::perf::app_stream_response();
        crate::perf::app_stream_bytes(selection.length);
        Body::from_stream(ReaderStream::with_capacity(file.take(selection.length), crate::files::STREAM_CHUNK_BYTES))
    };
    let mut response = Response::new(body);
    *response.status_mut() = selection.status;
    crate::auth::apply_common_headers(response.headers_mut());
    apply_headers(response.headers_mut(), &selection, &current_etag, modified);
    let mime = content_type
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| mime_guess::from_path(label).first_raw().unwrap_or("application/octet-stream").to_owned());
    if let Ok(value) = HeaderValue::from_str(&mime) {
        response.headers_mut().insert("content-type", value);
    }
    response.headers_mut().insert("cache-control", HeaderValue::from_static("private, no-store"));
    if let Ok(value) = HeaderValue::from_str(&format!(
        "inline; filename*=UTF-8''{}",
        percent_encoding::utf8_percent_encode(label, &percent_encoding::NON_ALPHANUMERIC)
    )) {
        response.headers_mut().insert("content-disposition", value);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(method: Method, values: &[(&'static str, &'static str)], size: u64) -> Selection {
        let mut headers = HeaderMap::new();
        for (name, value) in values {
            headers.insert(*name, HeaderValue::from_static(value));
        }
        select(&headers, &method, size, "\"v2\"", UNIX_EPOCH + std::time::Duration::from_secs(784111777))
    }
    #[test]
    fn resumes_only_the_matching_representation() {
        let good = request(Method::GET, &[("range", "bytes=3-5"), ("if-range", "\"v2\"")], 10);
        assert_eq!((good.status, good.start, good.length), (StatusCode::PARTIAL_CONTENT, 3, 3));
        for stale in ["\"v1\"", "W/\"v2\"", "invalid-date", "Sun, 06 Nov 1994 08:49:38 GMT"] {
            assert_eq!(request(Method::GET, &[("range", "bytes=3-5"), ("if-range", stale)], 10), Selection::full(10));
        }
        assert_eq!(
            request(Method::GET, &[("range", "bytes=3-5"), ("if-range", "Sun, 06 Nov 1994 08:49:37 GMT")], 10).status,
            StatusCode::PARTIAL_CONTENT
        );
    }
    #[test]
    fn preconditions_precede_ranges_and_etags_precede_dates() {
        assert_eq!(
            request(Method::GET, &[("if-none-match", "W/\"v2\""), ("range", "bytes=99-")], 10).status,
            StatusCode::NOT_MODIFIED
        );
        assert_eq!(
            request(Method::GET, &[("if-match", "\"v1\""), ("if-none-match", "*")], 10).status,
            StatusCode::PRECONDITION_FAILED
        );
        assert_eq!(
            request(
                Method::GET,
                &[("if-none-match", "\"other\""), ("if-modified-since", "Sun, 06 Nov 1994 08:49:37 GMT")],
                10
            )
            .status,
            StatusCode::OK
        );
        assert!(etag_list_matches("\"comma,inside\", W/\"v2\"", "\"v2\"", true));
        assert!(!etag_list_matches("W/\"v2\"", "\"v2\"", false));
    }
    #[test]
    fn head_unknown_units_and_multipart_ignore_range() {
        assert_eq!(request(Method::HEAD, &[("range", "bytes=3-5")], 10), Selection::full(10));
        assert_eq!(request(Method::GET, &[("range", "items=3-5")], 10), Selection::full(10));
        assert_eq!(request(Method::GET, &[("range", "bytes=0-1,4-5")], 10), Selection::full(10));
    }
    #[test]
    fn range_errors_and_empty_files_have_correct_lengths() {
        for value in ["bytes=10-", "bytes=9-8", "bytes=-0", "bytes=-", "bytes=+1-2", "bytes=18446744073709551616-"] {
            assert_eq!(request(Method::GET, &[("range", value)], 10), Selection::unsatisfiable(10));
        }
        assert_eq!(request(Method::GET, &[("range", "bytes=0-")], 0), Selection::unsatisfiable(0));
        assert_eq!(request(Method::GET, &[], 0), Selection::full(0));
        let suffix = request(Method::GET, &[("range", "bytes=-99")], 10);
        assert_eq!((suffix.start, suffix.length, suffix.content_range.as_deref()), (0, 10, Some("bytes 0-9/10")));
    }
}
