//! Properties of files and folders (RFC 4918, chapters 9.1, 9.2 and 15; RFC 4331 for the space left).
//!
//! What the server knows itself is read from the file. What programs want to remember about a file is
//! kept in an extended attribute of the file, so that it goes along when the file is moved or backed up.
use super::{
    webdav_xml::{Edit, Name, Wanted},
    *,
};
use std::ffi::{CStr, CString};

const KEPT: &CStr = c"user.shnas.dav";
/// ext4 has room for one block of attributes per file.
const KEPT_MAX: usize = 3000;
/// A listing repeats every name for every file in the folder.
const NAMES_MAX: usize = 100;
const NAMES_LONGEST: usize = 4096;
/// More than a folder with 100,000 files needs.
const ANSWER_MAX: usize = 128 * 1024 * 1024;
const MICROSOFT: &str = "urn:schemas-microsoft-com:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Live {
    Kind,
    Length,
    Etag,
    Modified,
    Created,
    Type,
    Label,
    Lockable,
    Locks,
    Free,
    Used,
}
use Live::*;
const LIVE: [Live; 11] = [Kind, Length, Etag, Modified, Created, Type, Label, Lockable, Locks, Free, Used];
/// Without being asked for the space left, which has to be worked out.
const USUAL: &[Live] = LIVE.split_at(9).0;
impl Live {
    fn name(self) -> &'static str {
        match self {
            Kind => "resourcetype",
            Length => "getcontentlength",
            Etag => "getetag",
            Modified => "getlastmodified",
            Created => "creationdate",
            Type => "getcontenttype",
            Label => "displayname",
            Lockable => "supportedlock",
            Locks => "lockdiscovery",
            Free => "quota-available-bytes",
            Used => "quota-used-bytes",
        }
    }
    fn find(name: &Name) -> Option<Self> {
        LIVE.into_iter().find(|live| name.space == "DAV:" && live.name() == name.name)
    }
}

/// What a listing should say about each file.
#[derive(Default)]
pub(super) struct Question {
    live: Vec<Live>,
    others: Vec<Name>,
    /// Also what programs keep with the file.
    kept: bool,
    only_names: bool,
    /// Whether a property that a file does not have is worth a word.
    strict: bool,
    locks: Vec<webdav_locks::Lock>,
    free: Option<u64>,
    used: Option<u64>,
}
impl Question {
    pub(super) fn new(body: &[u8]) -> Result<Self> {
        let mut question = Self::default();
        let names = match webdav_xml::wanted(body)? {
            Wanted::These(names) => {
                question.strict = true;
                names
            }
            Wanted::All(more) => {
                question.live = USUAL.to_vec();
                question.kept = true;
                more
            }
            Wanted::Names => {
                question.live = LIVE.to_vec();
                question.kept = true;
                question.only_names = true;
                Vec::new()
            }
        };
        let long = names.iter().map(|name| name.space.len() + name.name.len()).sum::<usize>();
        if names.len() > NAMES_MAX || long > NAMES_LONGEST {
            bail!("too-many-properties")
        }
        for name in names {
            match Live::find(&name) {
                Some(live) if !question.live.contains(&live) => question.live.push(live),
                Some(_) => {}
                None if !question.others.contains(&name) => question.others.push(name),
                None => {}
            }
        }
        Ok(question)
    }
    fn asks(&self, live: Live) -> bool {
        !self.only_names && self.live.contains(&live)
    }

    /// Whether the property exists for this file; its value goes to `out`.
    fn answer(&self, out: &mut String, live: Live, scope: &str, root: &Path, path: &Path, m: &fs::Metadata) -> bool {
        use std::fmt::Write as _;
        let folder = m.is_dir();
        let start = out.len();
        write!(out, "<D:{}>", live.name()).expect("writing to a string");
        let empty = out.len();
        let there = match live {
            Kind => {
                if folder {
                    out.push_str("<D:collection/>")
                }
                true
            }
            Length if folder => false,
            Length => write!(out, "{}", m.len()).is_ok(),
            Etag => {
                push_etag_xml(out, m);
                true
            }
            Modified => {
                m.modified().ok().and_then(crate::http_file::last_modified).map(|text| out.push_str(&text)).is_some()
            }
            Created => m
                .created()
                .or_else(|_| m.modified())
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .and_then(|time| chrono::DateTime::<chrono::Utc>::from_timestamp(time.as_secs() as i64, 0))
                .map(|time| out.push_str(&time.format("%Y-%m-%dT%H:%M:%SZ").to_string()))
                .is_some(),
            Type if folder => false,
            Type => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                webdav_xml::escape(out, &files::mime_for(&name));
                true
            }
            Label if path == root => {
                out.push_str(scope);
                !scope.starts_with("team:")
            }
            Label => {
                webdav_xml::escape(out, &path.file_name().unwrap_or_default().to_string_lossy());
                true
            }
            Lockable => {
                for scope in ["exclusive", "shared"] {
                    write!(
                        out,
                        "<D:lockentry><D:lockscope><D:{scope}/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockentry>"
                    )
                    .expect("writing to a string")
                }
                true
            }
            Locks => {
                webdav_locks::discovery(out, &self.locks, path, |locked| {
                    let mut href = String::new();
                    push_href(&mut href, scope, root, locked);
                    href
                });
                true
            }
            Free | Used if !folder => false,
            Free if self.only_names => true,
            Used if self.only_names => true,
            Free => self.free.map(|bytes| write!(out, "{bytes}")).is_some(),
            Used => self.used.map(|bytes| write!(out, "{bytes}")).is_some(),
        };
        if !there {
            out.truncate(start)
        } else if self.only_names || out.len() == empty {
            out.truncate(empty - 1);
            out.push_str("/>")
        } else {
            write!(out, "</D:{}>", live.name()).expect("writing to a string")
        }
        there
    }

    pub(super) fn describe(&self, out: &mut String, scope: &str, root: &Path, path: &Path, m: &fs::Metadata) {
        out.push_str("<D:response><D:href>");
        push_href(out, scope, root, path);
        if m.is_dir() && !out.ends_with('/') {
            out.push('/')
        }
        out.push_str("</D:href><D:propstat><D:prop>");
        let mut missing = String::new();
        for live in &self.live {
            if !self.answer(out, *live, scope, root, path, m) && self.strict {
                missing.push_str("<D:");
                missing.push_str(live.name());
                missing.push_str("/>");
            }
        }
        if self.kept || !self.others.is_empty() {
            let kept = kept(path);
            for (name, element) in &kept {
                if self.only_names {
                    blank(out, name)
                } else if self.kept || self.others.contains(name) {
                    out.push_str(element)
                }
            }
            for name in &self.others {
                if !kept.iter().any(|(known, _)| known == name) {
                    blank(&mut missing, name)
                }
            }
        }
        out.push_str("</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>");
        if !missing.is_empty() {
            out.push_str("<D:propstat><D:prop>");
            out.push_str(&missing);
            out.push_str("</D:prop><D:status>HTTP/1.1 404 Not Found</D:status></D:propstat>");
        }
        out.push_str("</D:response>")
    }
}
fn blank(out: &mut String, name: &Name) {
    out.push('<');
    out.push_str(&name.name);
    out.push_str(" xmlns=\"");
    webdav_xml::escape(out, &name.space);
    out.push_str("\"/>")
}

fn c_path(path: &Path) -> io::Result<CString> {
    use std::os::unix::ffi::OsStrExt;
    Ok(CString::new(path.as_os_str().as_bytes())?)
}
fn kept_raw(path: &Path) -> Option<Vec<u8>> {
    let path = c_path(path).ok()?;
    let mut value = [0u8; 4096];
    // SAFETY: both names end with a zero and the buffer is as long as it says.
    let size = unsafe { libc::lgetxattr(path.as_ptr(), KEPT.as_ptr(), value.as_mut_ptr().cast(), value.len()) };
    usize::try_from(size).ok().map(|size| value[..size].to_vec())
}
/// Other programs can write attributes too, for example over SMB: this is read like any request.
fn kept(path: &Path) -> Vec<(Name, String)> {
    kept_raw(path).and_then(|raw| webdav_xml::kept(&raw).ok()).unwrap_or_default()
}
fn keep_raw(file: &File, value: &[u8]) -> io::Result<()> {
    // SAFETY: the file is open, the name ends with a zero and the value is as long as it says.
    let rc = unsafe { libc::fsetxattr(file.as_raw_fd(), KEPT.as_ptr(), value.as_ptr().cast(), value.len(), 0) };
    if rc == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}
fn open_any(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
}
/// A copy, or new content under an old name, has the properties of the original. Files matter more than
/// these: a file system that cannot keep them does not stop the copy.
pub(super) fn carry(from: &Path, to: &Path) {
    if let Some(value) = kept_raw(from) {
        let _ = open_any(to).and_then(|file| keep_raw(&file, &value));
    }
}
pub(super) fn carry_tree(from: &Path, to: &Path) {
    for entry in walkdir::WalkDir::new(from).follow_links(false).into_iter().filter_map(std::result::Result::ok) {
        if let Ok(relative) = entry.path().strip_prefix(from) {
            carry(entry.path(), &if relative.as_os_str().is_empty() { to.to_path_buf() } else { to.join(relative) })
        }
    }
}

#[inline(never)]
pub(super) fn propfind_document(
    root: &Path,
    target: &Path,
    scope: &str,
    d: u8,
    question: &Question,
    mut builder: Option<&mut crate::webdav_propfind_cache::Builder>,
) -> std::result::Result<(Bytes, bool), DavError> {
    let meta = fs::symlink_metadata(target).map_err(|_| DavError::NotFound)?;
    if meta.file_type().is_symlink() {
        return Err(DavError::NotFound);
    }
    let mut cacheable = d > 0 && meta.is_dir();
    let mut entries = Vec::new();
    if cacheable {
        for e in fs::read_dir(target).map_err(|_| DavError::NotFound)? {
            let p = e.map_err(|_| DavError::NotFound)?.path();
            if p.strip_prefix(root).is_ok_and(paths::reserved_scope_path) {
                continue;
            }
            entries.push(p)
        }
    }
    if let Some(watch) = builder.as_deref_mut() {
        watch.prepare_files(entries.len())
    }
    let mut out = String::with_capacity(1024usize.saturating_add(entries.len().saturating_mul(1024)));
    out.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?><D:multistatus xmlns:D=\"DAV:\">");
    question.describe(&mut out, scope, root, target, &meta);
    for p in entries {
        cacheable = cacheable && builder.as_deref_mut().is_some_and(|watch| watch.watch_file_path(&p));
        let Ok(m) = fs::symlink_metadata(&p) else {
            // Deleted while the folder was read: it is not in the listing, which will not be kept.
            cacheable = false;
            continue;
        };
        if m.file_type().is_symlink() {
            continue;
        }
        if !m.is_file() || m.nlink() != 1 {
            cacheable = false
        }
        question.describe(&mut out, scope, root, &p, &m);
        if out.len() > ANSWER_MAX {
            return Err(DavError::Status(StatusCode::INSUFFICIENT_STORAGE));
        }
        cacheable = cacheable && builder.as_deref_mut().is_some_and(|watch| watch.record_file(p, &m));
    }
    out.push_str("</D:multistatus>");
    Ok((Bytes::from(out), cacheable))
}

fn multistatus(document: Bytes) -> Response {
    let mut r = response(StatusCode::MULTI_STATUS, document);
    r.headers_mut().insert("content-type", HeaderValue::from_static("application/xml; charset=utf-8"));
    r
}
pub(super) async fn propfind(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
    body: Body,
) -> std::result::Result<Response, DavError> {
    let (root, target, scope) = resource(&state.config, user, uri.path())?;
    let payload = to_bytes(body, MAX_XML).await.map_err(|_| DavError::Status(StatusCode::PAYLOAD_TOO_LARGE))?;
    let d = match headers.get("depth").map(|v| v.to_str().unwrap_or("").to_ascii_lowercase()).as_deref() {
        Some("0") => 0,
        Some("1") => 1,
        None | Some("infinity") if target.is_dir() => {
            let mut r = response(
                StatusCode::FORBIDDEN,
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><D:error xmlns:D=\"DAV:\"><D:propfind-finite-depth/></D:error>",
            );
            r.headers_mut().insert("content-type", HeaderValue::from_static("application/xml; charset=utf-8"));
            return Ok(r);
        }
        None | Some("infinity") => 0,
        Some(_) => return Err(DavError::Bad),
    };
    let mut question = Question::new(&payload).map_err(|_| DavError::Bad)?;
    let mut lasting = true;
    if question.asks(Locks) {
        question.locks = webdav_locks::active(&state.config)?;
        question.locks.retain(|lock| lock.concerns(&target));
        lasting = question.locks.is_empty();
    }
    if question.asks(Free) || question.asks(Used) {
        lasting = false;
        if let Ok(space) = files::storage_summary(&state.config, user, &scope) {
            question.free = space["free"].as_u64();
            question.used = space["used"].as_u64();
        }
    }
    if !lasting {
        return Ok(multistatus(propfind_document(&root, &target, &scope, d, &question, None)?.0));
    }
    let key = (target.clone(), scope.clone(), d, payload);
    if let Some(document) = crate::webdav_propfind_cache::lookup(&key) {
        return Ok(multistatus(document));
    }
    let build = key.clone();
    let document = propfind_singleflight(key, move || {
        if let Some(document) = crate::webdav_propfind_cache::lookup(&build) {
            return Ok(document);
        }
        let mut builder = crate::webdav_propfind_cache::begin_for_key(&build, &target, d);
        let (document, cacheable) = propfind_document(&root, &target, &scope, d, &question, builder.as_mut())?;
        if let Some(builder) = builder {
            crate::webdav_propfind_cache::store_if_unchanged(build, builder, document.clone(), cacheable)
        }
        Ok(document)
    });
    Ok(multistatus(document.await?))
}

/// What becomes of a file when all edits are made, and how each of them went.
struct Plan {
    /// One of them is too long to be kept.
    too_long: bool,
    kept: Vec<(Name, String)>,
    rewrite: bool,
    modified: Option<SystemTime>,
    outcomes: Vec<(Name, StatusCode)>,
}
fn plan(kept: Vec<(Name, String)>, edits: Vec<Edit>) -> Plan {
    let mut plan = Plan { too_long: false, kept, rewrite: false, modified: None, outcomes: Vec::new() };
    for edit in edits {
        let name = edit.name().clone();
        let own_date = name.space == "DAV:" && Live::find(&name) == Some(Modified);
        let windows_date = name.space == MICROSOFT && name.name == "Win32LastModifiedTime";
        let status = match edit {
            Edit::Set { text, .. } if own_date || windows_date => {
                let time = crate::http_file::http_date(text.trim()).and_then(|time| u64::try_from(time).ok());
                match time {
                    Some(time) => {
                        plan.modified = Some(UNIX_EPOCH + std::time::Duration::from_secs(time));
                        StatusCode::OK
                    }
                    None => StatusCode::CONFLICT,
                }
            }
            _ if name.space == "DAV:" => StatusCode::FORBIDDEN,
            // Windows sends these after every file; there is no place where they would mean something.
            _ if name.space == MICROSOFT => StatusCode::OK,
            edit => {
                plan.kept.retain(|(known, _)| *known != name);
                match edit {
                    Edit::Set { element: Some(element), .. } => plan.kept.push((name.clone(), element)),
                    Edit::Set { .. } => plan.too_long = true,
                    Edit::Remove(_) => {}
                }
                plan.rewrite = true;
                StatusCode::OK
            }
        };
        plan.outcomes.push((name, status));
    }
    plan
}
/// All or nothing: one that fails keeps the others from being made.
fn fail(outcomes: &mut [(Name, StatusCode)], status: StatusCode, which: impl Fn(&Name) -> bool) {
    for (name, outcome) in outcomes.iter_mut() {
        if *outcome == StatusCode::OK {
            *outcome = if which(name) { status } else { StatusCode::FAILED_DEPENDENCY }
        }
    }
}
pub(super) async fn proppatch(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
    body: Body,
) -> std::result::Result<Response, DavError> {
    let payload = to_bytes(body, MAX_XML).await.map_err(|_| DavError::Status(StatusCode::PAYLOAD_TOO_LARGE))?;
    let edits = webdav_xml::edits(&payload, NAMES_MAX).map_err(|_| DavError::Bad)?;
    let (root, target, scope) = resource(&state.config, user, uri.path())?;
    mutations::require_scope_write(&state.config, user, &scope).map_err(|_| DavError::Forbidden)?;
    let meta = fs::symlink_metadata(&target).map_err(|_| DavError::NotFound)?;
    if target == root || meta.file_type().is_symlink() {
        return Err(DavError::Forbidden);
    }
    if scope == "shared" {
        let relative = files::rel(&target, &root).map_err(DavError::Internal)?;
        mutations::require_shared_owner(&state.config, user, &scope, &relative, false)
            .map_err(|_| DavError::Forbidden)?;
    }
    let touched = [webdav_locks::Touched { path: &target, tree: false, name: false }];
    webdav_locks::check(state, user, headers, &target, &touched)?;

    let Plan { too_long, kept, rewrite, modified, mut outcomes } = plan(kept(&target), edits);
    let ours = |name: &Name| name.space != "DAV:" && name.space != MICROSOFT;
    let value = webdav_xml::keep(&kept);
    if too_long || rewrite && value.len() > KEPT_MAX {
        fail(&mut outcomes, StatusCode::INSUFFICIENT_STORAGE, ours)
    }
    if outcomes.iter().any(|(_, status)| *status != StatusCode::OK) {
        fail(&mut outcomes, StatusCode::FAILED_DEPENDENCY, |_| true)
    } else {
        let file = open_any(&target)?;
        if rewrite && keep_raw(&file, value.as_bytes()).is_err() {
            fail(&mut outcomes, StatusCode::INSUFFICIENT_STORAGE, ours)
        } else if modified.is_some_and(|time| file.set_modified(time).is_err()) {
            fail(&mut outcomes, StatusCode::FORBIDDEN, |name| !ours(name))
        }
        // Windows sets the date after every save: it is still the content that this person wrote.
        if webdav_write::written_by(user, &meta) {
            webdav_write::note_writer(user, &file.metadata()?)
        }
    }
    let mut out =
        String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?><D:multistatus xmlns:D=\"DAV:\"><D:response><D:href>");
    push_href(&mut out, &scope, &root, &target);
    out.push_str("</D:href>");
    for (name, status) in &outcomes {
        out.push_str("<D:propstat><D:prop>");
        blank(&mut out, name);
        out.push_str(&format!("</D:prop><D:status>HTTP/1.1 {status}</D:status></D:propstat>"));
    }
    out.push_str("</D:response></D:multistatus>");
    Ok(multistatus(out.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(properties: &str) -> Question {
        Question::new(format!("<D:propfind xmlns:D=\"DAV:\">{properties}</D:propfind>").as_bytes()).unwrap()
    }

    #[test]
    fn a_listing_says_what_was_asked_and_what_is_not_there() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let file = root.join("한글 & a.txt");
        fs::write(&file, b"four").unwrap();
        File::open(&file).unwrap().set_modified(UNIX_EPOCH + std::time::Duration::from_secs(86_400)).unwrap();
        let describe = |question: &Question, path: &Path| {
            let mut out = String::new();
            question.describe(&mut out, "home", root, path, &fs::symlink_metadata(path).unwrap());
            out
        };
        let some = ask("<D:prop><D:getcontentlength/><D:getlastmodified/><x xmlns=\"urn:x\"/></D:prop>");
        let row = describe(&some, &file);
        assert!(row.starts_with("<D:response><D:href>/dav/home/%ED%95%9C%EA%B8%80%20%26%20a.txt</D:href>"), "{row}");
        assert!(row.contains("<D:getcontentlength>4</D:getcontentlength>"), "{row}");
        assert!(row.contains("<D:getlastmodified>Fri, 02 Jan 1970 00:00:00 GMT</D:getlastmodified>"), "{row}");
        assert!(row.contains("<x xmlns=\"urn:x\"/></D:prop><D:status>HTTP/1.1 404"), "{row}");
        assert!(describe(&some, root).contains("<D:getcontentlength/>"), "a folder has no length");

        let all = describe(&ask("<D:allprop/>"), &file);
        assert!(all.contains("<D:resourcetype/>") && all.contains("<D:getcontenttype>text/plain"), "{all}");
        assert!(all.contains("<D:displayname>한글 &amp; a.txt</D:displayname>") && !all.contains("404"), "{all}");
        let all = describe(&ask("<D:allprop/>"), root);
        assert!(
            all.contains("<D:collection/>") && !all.contains("getcontentlength") && !all.contains("quota"),
            "{all}"
        );
        let names = describe(&ask("<D:propname/>"), root);
        assert!(names.contains("<D:displayname/>") && names.contains("<D:quota-used-bytes/>"), "{names}");
        for document in [row, all, names] {
            assert!(webdav_xml::kept(format!("<a xmlns:D=\"DAV:\">{document}</a>").as_bytes()).is_ok())
        }
    }

    #[test]
    fn edits_are_made_together_or_not_at_all() {
        let edits = |inside: &str| {
            let head = "<D:propertyupdate xmlns:D=\"DAV:\" xmlns:x=\"urn:x\" xmlns:W=\"urn:schemas-microsoft-com:\">";
            webdav_xml::edits(format!("{head}{inside}</D:propertyupdate>").as_bytes(), 100).unwrap()
        };
        let first = plan(Vec::new(), edits("<D:set><D:prop><x:a>1</x:a><x:b>2</x:b></D:prop></D:set>"));
        assert!(first.rewrite && first.kept.len() == 2 && first.modified.is_none());
        let second = plan(
            first.kept,
            edits("<D:remove><D:prop><x:a/><x:none/></D:prop></D:remove><D:set><D:prop><x:b>3</x:b></D:prop></D:set>"),
        );
        assert_eq!(second.kept.len(), 1);
        assert!(second.kept[0].1.contains(">3<"));
        let date = "<D:set><D:prop><W:Win32LastModifiedTime>Fri, 02 Jan 1970 00:00:00 GMT</W:Win32LastModifiedTime><W:Win32FileAttributes>20</W:Win32FileAttributes></D:prop></D:set>";
        let windows = plan(Vec::new(), edits(date));
        assert!(!windows.rewrite && windows.modified == Some(UNIX_EPOCH + std::time::Duration::from_secs(86_400)));
        let mut refused = plan(Vec::new(), edits("<D:set><D:prop><D:getetag>x</D:getetag><x:a/></D:prop></D:set>"));
        fail(&mut refused.outcomes, StatusCode::FAILED_DEPENDENCY, |_| true);
        let statuses = refused.outcomes.iter().map(|(_, status)| status.as_u16()).collect::<Vec<_>>();
        assert_eq!(statuses, [403, 424]);
    }

    #[test]
    fn too_many_names_are_refused() {
        let names = (0..=NAMES_MAX).map(|n| format!("<a{n}/>")).collect::<String>();
        let body = format!("<propfind xmlns=\"DAV:\"><prop>{names}</prop></propfind>");
        assert!(Question::new(body.as_bytes()).is_err());
        let body = format!(
            "<D:propfind xmlns:D=\"DAV:\" xmlns=\"{}\"><D:prop><a/><b/></D:prop></D:propfind>",
            "u".repeat(3000)
        );
        assert!(Question::new(body.as_bytes()).is_err());
    }
}
