//! HTTP range selection. RFC 9110 sections 13 and 14.
use axum::http::{HeaderMap, Method, StatusCode};
pub(crate) fn strong_match(value: &str, etag: &str) -> bool {
    value.trim() == "*" || value.split(',').any(|v| v.trim() == etag && !v.trim().starts_with("W/"))
}
pub(crate) fn select_range(
    headers: &HeaderMap,
    method: &Method,
    size: u64,
    etag: &str,
    modified: i64,
) -> Result<Option<(u64, u64)>, StatusCode> {
    if *method != Method::GET {
        return Ok(None);
    }
    let Some(raw) = headers.get("range").and_then(|v| v.to_str().ok()) else { return Ok(None) };
    if let Some(value) = headers.get("if-range").and_then(|v| v.to_str().ok()) {
        let value = value.trim();
        let matched = if value.starts_with('"') {
            value == etag
        } else if value.starts_with("W/") {
            false
        } else {
            chrono::DateTime::parse_from_rfc2822(value).ok().is_some_and(|d| d.timestamp() == modified)
        };
        if !matched {
            return Ok(None);
        }
    }
    let Some(spec) = raw.trim().strip_prefix("bytes=") else { return Ok(None) };
    // A full representation is returned when multiple ranges are requested.
    if spec.contains(',') {
        return Ok(None);
    }
    let bad = StatusCode::RANGE_NOT_SATISFIABLE;
    let (left, right) = spec.split_once('-').ok_or(bad)?;
    let parse = |v: &str| {
        if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) {
            v.parse::<u64>().map_err(|_| bad)
        } else {
            Err(bad)
        }
    };
    if size == 0 {
        return Err(bad);
    }
    let (start, end) = if left.is_empty() {
        let count = parse(right)?;
        if count == 0 {
            return Err(bad);
        };
        (size.saturating_sub(count), size - 1)
    } else {
        (parse(left)?, if right.is_empty() { size - 1 } else { parse(right)?.min(size - 1) })
    };
    if start >= size || start > end {
        return Err(bad);
    }
    Ok(Some((start, end)))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges_and_preconditions() {
        for (range, expected) in [
            ("bytes=0-0", Ok(Some((0, 0)))),
            ("bytes=4-", Ok(Some((4, 9)))),
            ("bytes=-3", Ok(Some((7, 9)))),
            ("bytes=0-99", Ok(Some((0, 9)))),
            ("bytes=-99", Ok(Some((0, 9)))),
            ("bytes=10-", Err(StatusCode::RANGE_NOT_SATISFIABLE)),
            ("bytes=-0", Err(StatusCode::RANGE_NOT_SATISFIABLE)),
            ("bytes=9-4", Err(StatusCode::RANGE_NOT_SATISFIABLE)),
            ("bytes=0-0,2-2", Ok(None)),
            ("items=0-1", Ok(None)),
        ] {
            let mut h = HeaderMap::new();
            h.insert("range", range.parse().unwrap());
            assert_eq!(select_range(&h, &Method::GET, 10, "\"v1\"", 0), expected, "{range}");
            assert_eq!(select_range(&h, &Method::HEAD, 10, "\"v1\"", 0), Ok(None));
            h.insert("if-range", "\"old\"".parse().unwrap());
            assert_eq!(select_range(&h, &Method::GET, 10, "\"v1\"", 0), Ok(None));
        }
        assert!(strong_match("\"a\", \"b\"", "\"b\""));
        assert!(!strong_match("W/\"b\"", "\"b\""));
    }
}
