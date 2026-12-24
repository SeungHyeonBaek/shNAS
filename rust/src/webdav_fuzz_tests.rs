//! Deterministic fuzzing of the parsers that read untrusted request data:
//! storage paths, Range headers, WebDAV headers and XML bodies. A fixed seed
//! keeps any failure reproducible; SHNAS_FUZZ_ITERS raises the count for a
//! longer local run.
use super::*;
use std::path::Component;

pub(crate) struct Rng(u64);
impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Rng(seed | 1)
    }
    pub(crate) fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub(crate) fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    pub(crate) fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[self.below(xs.len())]
    }
    pub(crate) fn join(&mut self, xs: &[&str], max: usize) -> String {
        let n = 1 + self.below(max);
        (0..n).map(|_| self.pick(xs)).collect()
    }
}
pub(crate) fn iterations() -> usize {
    std::env::var("SHNAS_FUZZ_ITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000)
}

const PATH_PIECES: &[&str] = &[
    "a",
    "b",
    "é",
    "..",
    ".",
    "/",
    "//",
    "\\",
    "%2e",
    "%2E",
    "%2e%2e",
    "%2f",
    "%2F",
    "%5c",
    "%00",
    "\0",
    "%",
    "%zz",
    "%c3%a9",
    "%ff",
    "%c0%ae",
    ".trash",
    ".uploads",
    ".versions",
    ".zfs",
    "escape",
    "inside",
    " ",
    "~",
    "%252e%252e",
    ".dav-AAAAAAAAAAAAAAAAAAAAAA",
    ".x.0123456789abcdef0123456789abcdef.part",
];

#[test]
fn storage_paths_never_leave_the_root() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("root");
    let outside = base.path().join("outside");
    fs::create_dir_all(root.join("inside")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
    let canonical = fs::canonicalize(&root).unwrap();
    let mut rng = Rng::new(0x5eed_0001);
    let mut accepted = 0usize;
    for _ in 0..iterations() {
        let raw = rng.join(PATH_PIECES, 8);
        let _ = paths::reserved_scope_path(Path::new(&raw));
        for (strict, result) in [(false, paths::safe_path(&root, &raw)), (true, paths::user_path(&root, &raw))] {
            let Ok(p) = result else { continue };
            accepted += 1;
            assert!(p.starts_with(&canonical), "{raw:?} -> {p:?}");
            assert!(p.components().all(|c| !matches!(c, Component::ParentDir)), "{raw:?} kept a parent component");
            let mut ancestor = p.as_path();
            while !ancestor.exists() {
                ancestor = ancestor.parent().unwrap();
            }
            assert!(fs::canonicalize(ancestor).unwrap().starts_with(&canonical), "{raw:?} escapes through a link");
            if strict {
                assert!(
                    !paths::reserved_scope_path(p.strip_prefix(&canonical).unwrap()),
                    "{raw:?} reaches a reserved path"
                )
            }
        }
    }
    assert!(accepted > 0);
    for raw in ["escape", "escape/x", "../outside", "..", "inside/../../outside", "/outside", "a\0b"] {
        assert!(paths::safe_path(&root, raw).is_err(), "{raw}")
    }
    for raw in [".trash/x", "./.trash", ".uploads"] {
        assert!(paths::user_path(&root, raw).is_err(), "{raw}")
    }
    // Whoever reads an address has decoded it. What looks like an escape now is a name like any other.
    for raw in ["%2e%2e/outside", "..%2foutside", "%2etrash", "100%25.txt", "%ff", "..\\outside"] {
        assert_eq!(paths::user_path(&root, raw).unwrap(), canonical.join(raw), "{raw}")
    }
}

const RANGE_PIECES: &[&str] = &[
    "bytes=",
    "bytes",
    "=",
    "-",
    "0",
    "1",
    "9",
    "10",
    "99",
    "18446744073709551615",
    "18446744073709551616",
    ",",
    " ",
    "x",
    "-0",
    "items=",
];

#[test]
fn range_headers_select_only_bytes_inside_the_file() {
    let mut rng = Rng::new(0x5eed_0002);
    for _ in 0..iterations() {
        let raw = rng.join(RANGE_PIECES, 6);
        let Ok(value) = HeaderValue::from_str(&raw) else { continue };
        let size = [0, 1, 2, 10, 100, u64::MAX][rng.below(6)];
        let mut headers = HeaderMap::new();
        headers.insert("range", value.clone());
        if rng.below(4) == 0 {
            headers.insert("if-range", HeaderValue::from_static("\"v\""));
        }
        let s = crate::http_file::select(&headers, &Method::GET, size, "\"v\"", UNIX_EPOCH);
        match s.status {
            StatusCode::PARTIAL_CONTENT => {
                assert!(
                    s.length > 0 && s.start.checked_add(s.length).is_some_and(|e| e <= size),
                    "{raw:?} size {size}"
                );
                assert_eq!(
                    s.content_range,
                    Some(format!("bytes {}-{}/{size}", s.start, s.start + s.length - 1)),
                    "{raw:?}"
                );
            }
            StatusCode::OK => assert_eq!((s.start, s.length), (0, size), "{raw:?}"),
            StatusCode::RANGE_NOT_SATISFIABLE => {
                assert_eq!(s.content_range, Some(format!("bytes */{size}")), "{raw:?}")
            }
            other => panic!("{raw:?} gave {other}"),
        }
    }
}

const HEADER_PIECES: &[&str] = &[
    "0",
    "1",
    "infinity",
    "Infinity",
    "2",
    "-1",
    " ",
    "<",
    ">",
    "opaquelocktoken:",
    "<opaquelocktoken:",
    "abcdefghijklmnopqrstuvwxyz",
    "_-",
    "(",
    ")",
    "é",
    "\t",
    "https://",
    "host",
    ":443",
    ":",
    "[::1]",
    "@",
    "%",
];
const XML_PIECES: &[&str] = &[
    "<",
    "</",
    ">",
    "<D:propfind xmlns:D=\"DAV:\">",
    "</D:propfind>",
    "<D:prop/>",
    "<!DOCTYPE x [<!ENTITY a \"aa\">]>",
    "&a;",
    "&#0;",
    "&#x110000;",
    "<![CDATA[",
    "]]>",
    "<?xml version=\"1.0\"?>",
    "\"",
    "'",
    "=",
    "a",
    "<b xmlns=\"urn:b\">",
    "</b>",
    "<c x=\"1\"/>",
    "&lt;",
    "\u{1}",
    "\u{0}",
    "\u{feff}",
    "<!--",
    "-->",
];

/// What is accepted is kept and written into answers, where it must mean the same again.
fn read_body(body: &[u8]) {
    let _ = webdav_xml::wanted(body);
    let _ = webdav_xml::lock_wish(body);
    for edit in webdav_xml::edits(body, 100).unwrap_or_default() {
        if let webdav_xml::Edit::Set { name, element: Some(element), .. } = edit {
            let kept = vec![(name, element)];
            assert_eq!(webdav_xml::kept(webdav_xml::keep(&kept).as_bytes()).unwrap(), kept);
        }
    }
}

#[test]
fn webdav_headers_and_bodies_never_panic() {
    let mut rng = Rng::new(0x5eed_0003);
    for _ in 0..iterations() {
        let raw = rng.join(HEADER_PIECES, 8);
        let _ = normalized_authority(&raw, "https");
        if let Ok(value) = HeaderValue::from_str(&raw) {
            let mut headers = HeaderMap::new();
            headers.insert("lock-token", value.clone());
            headers.insert("if", value);
            let _ = webdav_locks::conditions(&headers);
            assert!(webdav_locks::direct_token(&headers).is_none_or(|token| token.len() <= raw.len()));
        }
        read_body(rng.join(XML_PIECES, 12).as_bytes());
        read_body(
            format!(
                "<propertyupdate xmlns=\"DAV:\"><set><prop>{}</prop></set></propertyupdate>",
                rng.join(XML_PIECES, 6)
            )
            .as_bytes(),
        );
        let bytes: Vec<u8> = (0..rng.below(64)).map(|_| rng.next() as u8).collect();
        read_body(&bytes);
    }
    // Entities are never expanded, so a nested-entity bomb is checked in linear time.
    let mut bomb = String::from("<?xml version=\"1.0\"?><!DOCTYPE l [<!ENTITY l0 \"lol\">");
    for i in 1..10 {
        bomb.push_str(&format!("<!ENTITY l{i} \"{}\">", format!("&l{};", i - 1).repeat(10)))
    }
    bomb.push_str("]><l>&l9;</l>");
    let began = std::time::Instant::now();
    read_body(bomb.as_bytes());
    assert!(began.elapsed() < std::time::Duration::from_secs(1));
}
