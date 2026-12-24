//! Locks and the conditions of a request (RFC 4918, chapters 6, 7, 9.10 and 10.4).
//!
//! Reading the locks uses a read-only connection. An unconditional DELETE of ended ones once made
//! every PUT take the write lock of SQLite, and all writers stood in one queue. Ended rows are now
//! removed when a new lock is made; until then every reader ignores them.
use super::*;

const TOKEN: &str = "opaquelocktoken:";
/// Of one person. Every write looks at all locks.
const LOCKS_MAX: usize = 100;
/// A listing names this many for each file.
const LOCKS_NAMED: usize = 10;

/// A file that is locked for other programs on the server too, such as Samba.
struct PosixLock {
    file: File,
    path: PathBuf,
    expires: i64,
}
static POSIX_LOCKS: Lazy<Mutex<HashMap<String, PosixLock>>> = Lazy::new(|| Mutex::new(HashMap::new()));

#[derive(Clone, Debug)]
pub(super) struct Lock {
    token: String,
    owner: String,
    path: String,
    shared: bool,
    deep: bool,
    holder: String,
    expires: i64,
}
fn inside(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}
impl Lock {
    fn covers(&self, path: &str) -> bool {
        self.path == path || self.deep && inside(path, &self.path)
    }
    /// Whether it says something about the file, or about anything in the folder.
    pub(super) fn concerns(&self, path: &Path) -> bool {
        let path = path.to_string_lossy();
        self.covers(&path) || inside(&self.path, &path)
    }
    fn write(&self, out: &mut String, href: &str) {
        use std::fmt::Write as _;
        let scope = if self.shared { "shared" } else { "exclusive" };
        let depth = if self.deep { "infinity" } else { "0" };
        let left = (self.expires - now()).max(0);
        write!(
            out,
            "<D:activelock><D:locktype><D:write/></D:locktype><D:lockscope><D:{scope}/></D:lockscope>\
             <D:depth>{depth}</D:depth>{}<D:timeout>Second-{left}</D:timeout>\
             <D:locktoken><D:href>{TOKEN}{}</D:href></D:locktoken><D:lockroot><D:href>{href}</D:href></D:lockroot>\
             </D:activelock>",
            self.holder, self.token
        )
        .expect("writing to a string")
    }
}

/// All locks that count now.
pub(super) fn active(config: &Config) -> std::result::Result<Vec<Lock>, DavError> {
    let read = || -> Result<Vec<Lock>> {
        let conn = db::open_readonly(&config.db)?;
        let mut statement = conn
            .prepare_cached("SELECT token,owner_id,path,shared,deep,holder,expires FROM dav_locks WHERE expires>?")?;
        let rows = statement.query_map(params![now()], lock_of)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    };
    read().map_err(DavError::Internal)
}
fn lock_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<Lock> {
    Ok(Lock {
        token: r.get(0)?,
        owner: r.get(1)?,
        path: r.get(2)?,
        shared: r.get(3)?,
        deep: r.get(4)?,
        holder: r.get(5)?,
        expires: r.get(6)?,
    })
}
/// The locks of one file, for a listing. `href` gives the address of a locked file or folder.
pub(super) fn discovery(out: &mut String, locks: &[Lock], path: &Path, href: impl Fn(&Path) -> String) {
    let path = path.to_string_lossy();
    for lock in locks.iter().filter(|lock| lock.covers(&path)).take(LOCKS_NAMED) {
        lock.write(out, &href(Path::new(&lock.path)))
    }
}

#[derive(Debug, PartialEq)]
enum State {
    Token(String),
    Etag(String),
}
#[derive(Debug, PartialEq)]
struct Condition {
    not: bool,
    state: State,
}
/// The `If` header: lists of conditions, each for one address or for that of the request.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Conditions(Vec<(Option<String>, Vec<Condition>)>);
impl Conditions {
    fn parse(raw: &str) -> Option<Self> {
        let mut lists = Vec::new();
        let mut about = None;
        let mut rest = raw.trim_start();
        while !rest.is_empty() {
            if let Some(tagged) = rest.strip_prefix('<') {
                let (address, after) = tagged.split_once('>')?;
                about = Some(address.to_owned());
                rest = after.trim_start();
                rest.strip_prefix('(')?;
                continue;
            }
            rest = rest.strip_prefix('(')?.trim_start();
            let mut list = Vec::new();
            loop {
                if let Some(after) = rest.strip_prefix(')') {
                    rest = after.trim_start();
                    break;
                }
                let not = rest.get(..3).is_some_and(|word| word.eq_ignore_ascii_case("not"));
                if not {
                    rest = rest[3..].trim_start()
                }
                let (state, after) = if let Some(token) = rest.strip_prefix('<') {
                    let (token, after) = token.split_once('>')?;
                    (State::Token(token.to_owned()), after)
                } else {
                    let (etag, after) = rest.strip_prefix('[')?.split_once(']')?;
                    (State::Etag(etag.trim().to_owned()), after)
                };
                list.push(Condition { not, state });
                rest = after.trim_start();
            }
            if list.is_empty() {
                return None;
            }
            lists.push((about.clone(), list));
        }
        (!lists.is_empty()).then_some(Self(lists))
    }
    fn tokens(&self) -> impl Iterator<Item = &str> {
        self.0.iter().flat_map(|(_, list)| list).filter_map(|condition| match &condition.state {
            State::Token(token) => token.strip_prefix(TOKEN),
            State::Etag(_) => None,
        })
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> std::result::Result<Option<&'a str>, DavError> {
    headers.get(name).map(|value| value.to_str().map_err(|_| DavError::Bad)).transpose()
}
pub(super) fn conditions(headers: &HeaderMap) -> std::result::Result<Conditions, DavError> {
    match header(headers, "if")? {
        Some(raw) => Conditions::parse(raw).ok_or(DavError::Bad),
        None => Ok(Conditions::default()),
    }
}
/// The token in `Lock-Token`, which UNLOCK needs. Some programs send it with a PUT as well.
pub(super) fn direct_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get("lock-token")?.to_str().ok()?.trim();
    raw.trim_start_matches('<').trim_end_matches('>').strip_prefix(TOKEN)
}

/// What a request is about to change.
pub(super) struct Touched<'a> {
    pub path: &'a Path,
    /// Also everything in it.
    pub tree: bool,
    /// The name appears or disappears, which changes the folder around it.
    pub name: bool,
}

/// Whether the conditions of the program hold and it has the token of every lock in its way.
pub(super) fn check(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    target: &Path,
    touched: &[Touched<'_>],
) -> std::result::Result<(), DavError> {
    let mut current = None;
    let mut etag_now = || current.get_or_insert_with(|| etag(target).ok()).clone();
    if let Some(wanted) = header(headers, "if-match")? {
        let now = etag_now();
        if now.is_none() || wanted.trim() != "*" && !wanted.split(',').any(|one| Some(one.trim()) == now.as_deref()) {
            return Err(DavError::Precondition);
        }
    }
    if let Some(unwanted) = header(headers, "if-none-match")? {
        let now = etag_now();
        if now.is_some()
            && (unwanted.trim() == "*" || unwanted.split(',').any(|one| Some(one.trim()) == now.as_deref()))
        {
            return Err(DavError::Precondition);
        }
    }
    let conditions = conditions(headers)?;
    let locks = active(&state.config)?;
    if !conditions.0.is_empty() {
        let holds = conditions.0.iter().any(|(about, list)| {
            let path = match about {
                None => Some(target.to_path_buf()),
                Some(address) => address
                    .parse::<Uri>()
                    .ok()
                    .and_then(|uri| resource(&state.config, user, uri.path()).ok())
                    .map(|(_, path, _)| path),
            };
            let Some(path) = path else { return false };
            let text = path.to_string_lossy();
            list.iter().all(|condition| {
                let found = match &condition.state {
                    State::Token(token) => token
                        .strip_prefix(TOKEN)
                        .is_some_and(|token| locks.iter().any(|lock| lock.token == token && lock.covers(&text))),
                    State::Etag(wanted) => etag(&path).is_ok_and(|now| now == *wanted),
                };
                found != condition.not
            })
        });
        if !holds {
            return Err(DavError::Precondition);
        }
    }
    let held = conditions.tokens().chain(direct_token(headers)).collect::<Vec<_>>();
    let mine = |lock: &Lock| lock.owner == user.id && held.contains(&lock.token.as_str());
    for one in touched {
        let path = one.path.to_string_lossy();
        let folder = one.path.parent().map(|folder| folder.to_string_lossy()).unwrap_or_default();
        let in_the_way = |lock: &&Lock| {
            lock.covers(&path) || one.tree && inside(&lock.path, &path) || one.name && lock.path == folder
        };
        for lock in locks.iter().filter(in_the_way) {
            // Of several who share a lock, each one may write.
            let open = mine(lock) || lock.shared && locks.iter().any(|other| other.path == lock.path && mine(other));
            if !open {
                return Err(DavError::Locked);
            }
        }
    }
    Ok(())
}

/// Nothing is left to lock after a file was deleted or moved away.
pub(super) fn forget(state: &DavState, path: &Path) {
    let path = path.to_string_lossy();
    let Ok(mut locks) = active(&state.config) else { return };
    locks.retain(|lock| lock.path == path || inside(&lock.path, &path));
    for lock in locks {
        let _ = end(state, &lock.token);
    }
}

fn end(state: &DavState, token: &str) -> Result<()> {
    db::open(&state.config.db)?.execute("DELETE FROM dav_locks WHERE token=?", params![token])?;
    posix_release(token);
    Ok(())
}

pub(super) fn own_posix_lock(meta: &fs::Metadata) -> bool {
    let locks = POSIX_LOCKS.lock().unwrap();
    locks.values().any(|lock| lock.file.metadata().is_ok_and(|m| m.dev() == meta.dev() && m.ino() == meta.ino()))
}
fn posix_claim(token: &str, path: &Path, expires: i64) -> bool {
    posix_expire(now());
    let Ok(file) = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(path) else {
        return true;
    };
    let mut lock =
        libc::flock { l_type: libc::F_WRLCK as _, l_whence: libc::SEEK_SET as _, l_start: 0, l_len: 0, l_pid: 0 };
    // SAFETY: the file is open and the structure lives until the call returns.
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_SETLK, &mut lock) };
    if rc != 0 {
        let e = io::Error::last_os_error();
        return !matches!(e.raw_os_error(), Some(libc::EAGAIN | libc::EACCES));
    }
    POSIX_LOCKS.lock().unwrap().insert(token.to_owned(), PosixLock { file, path: path.to_owned(), expires });
    true
}
/// Closing the file gives the lock back.
fn posix_expire(now: i64) {
    POSIX_LOCKS.lock().unwrap().retain(|_, lock| lock.expires > now);
}
/// Saving puts another file under the locked name: that one is locked from then on.
pub(super) fn follow(path: &Path) {
    let held = POSIX_LOCKS
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, lock)| lock.path == path)
        .map(|(token, lock)| (token.clone(), lock.expires))
        .collect::<Vec<_>>();
    for (token, expires) in held {
        posix_claim(&token, path, expires);
    }
}
fn posix_release(token: &str) {
    POSIX_LOCKS.lock().unwrap().remove(token);
}

/// `Timeout: Second-600, Infinite`: the first wish, up to what the server allows.
fn lifetime(state: &DavState, headers: &HeaderMap) -> i64 {
    let asked = headers.get("timeout").and_then(|value| value.to_str().ok()).and_then(|value| {
        let first = value.split(',').next()?.trim();
        first.get(..7).filter(|word| word.eq_ignore_ascii_case("second-"))?;
        first[7..].parse::<u32>().ok()
    });
    asked.map_or(state.lock_ttl, |asked| i64::from(asked).clamp(30, state.lock_ttl))
}

pub(super) async fn lock_resource(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
    body: Body,
) -> std::result::Result<Response, DavError> {
    let payload = to_bytes(body, MAX_XML).await.map_err(|_| DavError::Bad)?;
    let (root, target, scope) = resource(&state.config, user, uri.path())?;
    mutations::require_scope_write(&state.config, user, &scope).map_err(|_| DavError::Forbidden)?;
    let there = fs::symlink_metadata(&target).ok();
    if there.as_ref().is_some_and(|m| m.file_type().is_symlink()) {
        return Err(DavError::Bad);
    }
    let conditions = conditions(headers)?;
    let expires = now() + lifetime(state, headers);
    let path = target.to_string_lossy().into_owned();
    if payload.is_empty() {
        // Without a body a program asks for more time.
        let held = conditions.tokens().chain(direct_token(headers)).collect::<Vec<_>>();
        let mut lock = active(&state.config)?
            .into_iter()
            .find(|lock| lock.owner == user.id && held.contains(&lock.token.as_str()) && lock.covers(&path))
            .ok_or(DavError::Precondition)?;
        let conn = db::open(&state.config.db).map_err(DavError::Internal)?;
        conn.execute("UPDATE dav_locks SET expires=? WHERE token=?", params![expires, lock.token])
            .map_err(|e| DavError::Internal(e.into()))?;
        lock.expires = expires;
        if let Some(held) = POSIX_LOCKS.lock().unwrap().get_mut(&lock.token) {
            held.expires = expires;
        }
        watch_the_end(expires);
        return answer(StatusCode::OK, &lock, &root, &scope);
    }
    let wish = webdav_xml::lock_wish(&payload).map_err(|_| DavError::Bad)?;
    let deep = match headers.get("depth").and_then(|v| v.to_str().ok()) {
        Some("0") => false,
        None => true,
        Some(value) if value.eq_ignore_ascii_case("infinity") => true,
        Some(_) => return Err(DavError::Bad),
    };
    // A lock keeps everyone else from writing: only for what this person may change, and not for a
    // folder that others share as a whole.
    if target == root && scope != "home" {
        return Err(DavError::Forbidden);
    }
    if let Some(meta) = there.as_ref().filter(|_| scope == "shared") {
        let relative = files::rel(&target, &root).map_err(DavError::Internal)?;
        mutations::require_shared_owner(&state.config, user, &scope, &relative, meta.is_dir())
            .map_err(|_| DavError::Forbidden)?;
    }
    let created = there.is_none();
    if !created {
        check(state, user, headers, &target, &[])?;
    } else {
        if target == root || !target.parent().is_some_and(|p| p.is_dir()) {
            return Err(DavError::Status(StatusCode::CONFLICT));
        }
        check(state, user, headers, &target, &[Touched { path: &target, tree: false, name: true }])?;
    }
    let lock = Lock {
        token: security::random_token(32),
        owner: user.id.clone(),
        path,
        shared: wish.shared,
        deep,
        holder: wish.holder,
        expires,
    };
    let taken = (|| {
        if created {
            OpenOptions::new().write(true).create_new(true).mode(0o660).open(&target)?;
            // The file is written next, which only its owner may do.
            if scope == "shared" {
                let relative = files::rel(&target, &root).map_err(DavError::Internal)?;
                mutations::register_shared_owner(&state.config, &user.id, &relative).map_err(DavError::Internal)?;
            }
        }
        take(state, &lock)
    })();
    if let Err(error) = taken {
        if created {
            let _ = fs::remove_file(&target);
        }
        return Err(error);
    }
    watch_the_end(expires);
    let mut answer = answer(if created { StatusCode::CREATED } else { StatusCode::OK }, &lock, &root, &scope)?;
    let token = HeaderValue::from_str(&format!("<{TOKEN}{}>", lock.token)).map_err(|_| DavError::Bad)?;
    answer.headers_mut().insert("lock-token", token);
    Ok(answer)
}

fn take(state: &DavState, lock: &Lock) -> std::result::Result<(), DavError> {
    let internal = |error: rusqlite::Error| DavError::Internal(error.into());
    let mut conn = db::open(&state.config.db).map_err(DavError::Internal)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(internal)?;
    tx.execute("DELETE FROM dav_locks WHERE expires<=?", params![now()]).map_err(internal)?;
    let others = tx
        .prepare("SELECT token,owner_id,path,shared,deep,holder,expires FROM dav_locks")
        .and_then(|mut all| all.query_map([], lock_of)?.collect::<rusqlite::Result<Vec<_>>>())
        .map_err(internal)?;
    if others.iter().filter(|other| other.owner == lock.owner).count() >= LOCKS_MAX {
        return Err(DavError::Status(StatusCode::INSUFFICIENT_STORAGE));
    }
    let clash = |other: &Lock| other.covers(&lock.path) || lock.deep && inside(&other.path, &lock.path);
    if others.iter().any(|other| clash(other) && !(lock.shared && other.shared)) {
        return Err(DavError::Locked);
    }
    let path = Path::new(&lock.path);
    if !lock.shared && !posix_claim(&lock.token, path, lock.expires) {
        return Err(DavError::Locked);
    }
    let kept = tx
        .execute(
            "INSERT INTO dav_locks(token,owner_id,path,etag,expires,created,shared,deep,holder) VALUES(?,?,?,?,?,?,?,?,?)",
            params![
                lock.token,
                lock.owner,
                lock.path,
                etag(path).unwrap_or_default(),
                lock.expires,
                now(),
                lock.shared,
                lock.deep,
                lock.holder
            ],
        )
        .and_then(|_| tx.commit());
    kept.map_err(|error| {
        posix_release(&lock.token);
        internal(error)
    })
}
/// A program that was closed without unlocking must not keep the file from the others.
fn watch_the_end(expires: i64) {
    let wait = u64::try_from(expires - now()).unwrap_or(0) + 1;
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
        posix_expire(now());
    });
}
fn answer(status: StatusCode, lock: &Lock, root: &Path, scope: &str) -> std::result::Result<Response, DavError> {
    let mut href = String::new();
    push_href(&mut href, scope, root, Path::new(&lock.path));
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?><D:prop xmlns:D=\"DAV:\"><D:lockdiscovery>");
    lock.write(&mut xml, &href);
    xml.push_str("</D:lockdiscovery></D:prop>");
    let mut answer = response(status, xml);
    answer.headers_mut().insert("content-type", HeaderValue::from_static("application/xml; charset=utf-8"));
    Ok(answer)
}

pub(super) fn unlock_resource(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
) -> std::result::Result<Response, DavError> {
    let token = direct_token(headers).ok_or(DavError::Bad)?;
    let (_, target, _) = resource(&state.config, user, uri.path())?;
    let path = target.to_string_lossy();
    let held = active(&state.config)?
        .into_iter()
        .any(|lock| lock.token == token && lock.owner == user.id && lock.covers(&path));
    if !held {
        return Err(DavError::Status(StatusCode::CONFLICT));
    }
    end(state, token).map_err(DavError::Internal)?;
    Ok(empty(StatusCode::NO_CONTENT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_nobody_gave_back_ends_for_other_programs_too() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("report.docx");
        fs::write(&path, b"text").unwrap();
        let other = OpenOptions::new().read(true).write(true).open(&path).unwrap();
        let token = security::random_token(32);
        assert!(posix_claim(&token, &path, now() + 60));
        assert!(foreign_write_lock(&other));
        posix_expire(now());
        assert!(foreign_write_lock(&other), "it has not ended yet");
        posix_expire(now() + 61);
        assert!(!foreign_write_lock(&other));
        posix_release(&token);
    }

    #[test]
    fn the_conditions_of_a_request() {
        let token = |text: &str| Condition { not: false, state: State::Token(text.into()) };
        let parsed = Conditions::parse(r#"<https://nas/dav/home/a> (<opaquelocktoken:x> ["1-2"]) (Not <DAV:no-lock>)"#);
        let Conditions(lists) = parsed.unwrap();
        assert_eq!(lists.len(), 2);
        assert!(lists.iter().all(|(about, _)| about.as_deref() == Some("https://nas/dav/home/a")));
        assert_eq!(
            lists[0].1,
            [token("opaquelocktoken:x"), Condition { not: false, state: State::Etag("\"1-2\"".into()) }]
        );
        assert!(lists[1].1[0].not);
        for bad in ["", "(", "()", "<a>", "(<a)", "([a)", "x", "(<a>) x", "(Not)", "가", "(가)"] {
            assert!(Conditions::parse(bad).is_none(), "{bad}");
        }
    }
}
