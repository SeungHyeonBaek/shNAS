//! Content-Range and Content-Length on resumable chunks come from the client.
use super::*;
use crate::webdav::fuzz_tests::{Rng, iterations};
use axum::http::HeaderValue;

const RANGE_PIECES: &[&str] =
    &["bytes ", "bytes", "0", "1", "9", "-", "/", "18446744073709551615", "18446744073709551616", "*", " ", "+1", "00"];
const LENGTH_PIECES: &[&str] = &["0", "1", "9", "10", "18446744073709551615", "18446744073709551616", "-1", "", " 1"];

fn headers(range: &str, length: &str) -> Option<HeaderMap> {
    let mut h = HeaderMap::new();
    h.insert("content-range", HeaderValue::from_str(range).ok()?);
    h.insert("content-length", HeaderValue::from_str(length).ok()?);
    Some(h)
}

#[test]
fn chunk_ranges_match_the_body_length_without_overflow() {
    let mut rng = Rng::new(0x5eed_0004);
    for _ in 0..iterations() {
        let range = rng.join(RANGE_PIECES, 7);
        let length = rng.join(LENGTH_PIECES, 2);
        let Some(h) = headers(&range, &length) else { continue };
        if let Ok((len, start, end, _)) = chunk_range(&h, u64::MAX) {
            assert!(len > 0 && end >= start && end - start == len - 1, "{range:?} {length:?}")
        }
    }
    // end-start+1 used to wrap to 0 here and match an empty body.
    assert!(
        chunk_range(&headers("bytes 0-18446744073709551615/18446744073709551615", "0").unwrap(), u64::MAX).is_err()
    );
    assert_eq!(chunk_range(&headers("bytes 0-9/10", "10").unwrap(), u64::MAX).unwrap(), (10, 0, 9, 10));
    assert!(chunk_range(&headers("bytes 0-9/10", "10").unwrap(), 9).is_err());
    assert!(chunk_range(&headers("bytes 9-0/10", "10").unwrap(), u64::MAX).is_err());
}
