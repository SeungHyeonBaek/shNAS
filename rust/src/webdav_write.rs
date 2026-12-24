//! Writing: PUT, MKCOL, DELETE, MOVE and COPY (RFC 4918, chapters 9.3 to 9.9).
//!
//! New content is received next to the files and takes their place in one step, so a broken connection
//! leaves the old file as it was. What a program replaces is not lost: a file stays as an earlier
//! version, a folder goes to the trash.
use super::{webdav_locks::Touched, *};

/// Programs save every few minutes, some every few seconds: one version of a file in this time is enough.
const VERSION_EVERY: i64 = 600;
const LARGE: u64 = 1024 * 1024 * 1024;
/// How much room an upload that does not say its length takes at a time.
const STEP: std::ops::RangeInclusive<u64> = 1024 * 1024..=64 * 1024 * 1024;
/// A client that sends nothing for so long is gone.
const SILENCE: std::time::Duration = std::time::Duration::from_secs(300);

/// Who wrote a file over WebDAV, as it was then. What a person wrote moments ago may be replaced by the
/// same person without an earlier version; what came from anybody or anywhere else may not.
static WRITERS: Lazy<DashMap<(u64, u64), (String, (u64, u64, u64, i64, i64, u32), i64)>> = Lazy::new(DashMap::new);
pub(super) fn note_writer(user: &SessionUser, meta: &fs::Metadata) {
    if WRITERS.len() >= 10_000 {
        let since = now() - VERSION_EVERY;
        WRITERS.retain(|_, (_, _, at)| *at > since);
        if WRITERS.len() >= 10_000 {
            WRITERS.clear()
        }
    }
    WRITERS.insert((meta.dev(), meta.ino()), (user.id.clone(), stable_identity(meta), now()));
}
pub(super) fn written_by(user: &SessionUser, meta: &fs::Metadata) -> bool {
    WRITERS
        .get(&(meta.dev(), meta.ino()))
        .is_some_and(|known| known.0 == user.id && known.1 == stable_identity(meta) && known.2 > now() - VERSION_EVERY)
}

/// Uploads that were cut off when the server stopped. They have no name yet, and nobody can see them.
pub(super) fn clear_unfinished(data: &Path) {
    let day_ago = SystemTime::now() - std::time::Duration::from_secs(86_400);
    for path in mutations::unfinished(data, "dav-", 22) {
        if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file() && meta.ctime() < unix_seconds(day_ago)) {
            let _ = fs::remove_file(path);
        }
    }
}
fn unix_seconds(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}

struct DavUploadGuard {
    config: Arc<Config>,
    path: PathBuf,
    root: PathBuf,
    reservations: Vec<String>,
    committed: i64,
}
impl Drop for DavUploadGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let mut reservations = self.reservations.iter();
        let last = reservations.next().map(String::as_str);
        reservations.for_each(|reservation| mutations::release_quota(&self.config, Some(reservation)));
        mutations::release_quota_committed(&self.config, last, &self.root, self.committed);
    }
}

/// Where a request writes, after it was checked that this person may.
struct Place<'a> {
    state: &'a DavState,
    user: &'a SessionUser,
    scope: String,
    root: PathBuf,
}
/// The folder or file that made room for another one, in the trash.
struct Displaced<'a> {
    place: &'a Place<'a>,
    trash: Option<String>,
}
impl Displaced<'_> {
    /// Nothing took its place, so it comes back.
    fn come_back(self) {
        let (Some(trash), place) = (self.trash, self.place) else { return };
        let config = &place.state.config;
        let back = mutations::owned_trash(config, place.user, &place.scope, &trash)
            .and_then(|row| mutations::restore_from_trash(config, place.user, &place.scope, &place.root, &row));
        if let Err(error) = back {
            eprintln!("webdav: what was to be replaced stays in the trash: {error:#}")
        }
    }
}
/// The file that is about to be replaced, as it was when the request came.
struct Old {
    file: File,
    identity: (u64, u64, u64, i64, i64, i64, i64, u32),
    stable: (u64, u64, u64, i64, i64, u32),
    size: u64,
    /// What replacing it gives back.
    freed: u64,
}
fn quota_error(error: anyhow::Error) -> DavError {
    let text = error.to_string();
    if text.contains("quota") || text.contains("storage-space-low") {
        DavError::Quota
    } else {
        DavError::Internal(error)
    }
}
impl Place<'_> {
    fn relative(&self, path: &Path) -> std::result::Result<String, DavError> {
        files::rel(path, &self.root).map_err(DavError::Internal)
    }
    fn may_change(&self, path: &Path, folder: bool) -> std::result::Result<(), DavError> {
        if self.scope != "shared" {
            return Ok(());
        }
        mutations::require_shared_owner(&self.state.config, self.user, &self.scope, &self.relative(path)?, folder)
            .map_err(|_| DavError::Forbidden)
    }
    fn old(&self, target: &Path, seen: &fs::Metadata) -> std::result::Result<Old, DavError> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(target)
            .map_err(DavError::from)?;
        let meta = file.metadata().map_err(DavError::from)?;
        if identity(&meta) != identity(seen) {
            return Err(DavError::Precondition);
        }
        if foreign_write_lock(&file) && !webdav_locks::own_posix_lock(&meta) {
            return Err(DavError::Locked);
        }
        Ok(Old {
            file,
            identity: identity(&meta),
            stable: stable_identity(&meta),
            size: meta.len(),
            freed: files::freed(&meta),
        })
    }
    fn wants_version(&self, target: &Path, old: Option<&Old>) -> std::result::Result<bool, DavError> {
        let Some(old) = old.filter(|old| old.size > 0) else { return Ok(false) };
        if !written_by(self.user, &old.file.metadata()?) {
            return Ok(true);
        }
        let since = now() - VERSION_EVERY;
        mutations::version_since(&self.state.config, self.user, &self.scope, &self.relative(target)?, since)
            .map(|there| !there)
            .map_err(DavError::Internal)
    }
    fn hold(&self, bytes: u64) -> std::result::Result<Option<String>, DavError> {
        let owner = mutations::quota_owner_id(self.user, &self.scope);
        mutations::check_quota_fast(&self.state.config, owner.as_deref(), &self.root, &self.scope, bytes)
            .map_err(quota_error)
    }
    /// Room for the new content. With little left, saving matters more than the earlier version.
    fn reserve(&self, new: u64, freed: u64, keep: &mut bool) -> std::result::Result<Option<String>, DavError> {
        if *keep {
            match self.hold(new) {
                Err(DavError::Quota) => *keep = false,
                answer => return answer,
            }
        }
        let growth = new.saturating_sub(freed);
        if growth == 0 && new < 1024 * 1024 && self.scope == "home" { Ok(None) } else { self.hold(growth) }
    }
    /// Puts the file `temp` under the name `target`. Afterwards the old content is at `temp`.
    fn exchange(&self, temp: &Path, target: &Path, old: &Old) -> std::result::Result<(), DavError> {
        let current = fs::symlink_metadata(target).map_err(DavError::from)?;
        let retained = old.file.metadata().map_err(DavError::from)?;
        if identity(&current) != old.identity || identity(&retained) != old.identity {
            return Err(DavError::Precondition);
        }
        if foreign_write_lock(&old.file) && !webdav_locks::own_posix_lock(&retained) {
            return Err(DavError::Locked);
        }
        rename_exchange(temp, target).map_err(DavError::Internal)?;
        let displaced = fs::symlink_metadata(temp).map_err(DavError::from)?;
        if stable_identity(&displaced) != old.stable {
            let _ = rename_exchange(temp, target);
            return Err(DavError::Precondition);
        }
        webdav_locks::follow(target);
        if let (Ok(new), Ok(path)) = (fs::symlink_metadata(target), self.relative(target)) {
            let namespace = crate::content_identity::namespace(&self.user.id, &self.scope);
            let (was, is) = ((displaced.dev(), displaced.ino()), (new.dev(), new.ino()));
            crate::comments::replaced(&self.state.config, &namespace, &path, was, is)
        }
        Ok(())
    }
    /// The new content is safe by now, so a version that cannot be kept is only written to the log.
    fn keep(&self, displaced: &Path, target: &Path) -> std::result::Result<bool, DavError> {
        let relative = self.relative(target)?;
        let kept =
            mutations::keep_replaced(&self.state.config, self.user, &self.scope, &self.root, &relative, displaced);
        if let Err(error) = &kept {
            eprintln!("webdav: an earlier version was not kept: {error:#}")
        }
        Ok(kept.is_ok())
    }
    fn own(&self, path: &Path) -> std::result::Result<(), DavError> {
        if self.scope != "shared" {
            return Ok(());
        }
        mutations::register_shared_owner(&self.state.config, &self.user.id, &self.relative(path)?)
            .map_err(DavError::Internal)
    }
    fn trash(&self, path: &Path) -> Result<Displaced<'_>> {
        let gone = mutations::delete(&self.state.config, self.user, &self.scope, &self.root, path)?;
        Ok(Displaced { place: self, trash: gone["trash_id"].as_str().map(str::to_owned) })
    }
    fn temp(&self) -> std::result::Result<PathBuf, DavError> {
        let staging = mutations::internal_dir(&self.root, ".uploads").map_err(DavError::Internal)?;
        Ok(staging.join(format!("dav-{}", security::random_token(16))))
    }
    fn guard(&self, path: &Path, reservation: Option<String>) -> DavUploadGuard {
        let (config, path, root) = (self.state.config.clone(), path.to_owned(), self.root.clone());
        DavUploadGuard { config, path, root, reservations: reservation.into_iter().collect(), committed: 0 }
    }
}

fn large_put_reserve_bytes() -> u64 {
    std::env::var("NAS_DAV_FREE_RESERVE_BYTES")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(10 * 1024 * 1024 * 1024)
}
fn large_put_admitted(free: u64, length: u64, reserve: u64) -> bool {
    free >= length.saturating_add(reserve)
}
fn physical_free_bytes(path: &Path) -> Result<u64> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the name ends with a zero and the structure is only read when the call filled it.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    let stat = unsafe { stat.assume_init() };
    Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}
/// What large uploads that are on their way may still need. Each one must leave enough room for all of them.
static LARGE_PENDING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[derive(Default)]
struct LargeHold(u64);
impl LargeHold {
    fn admit(&mut self, folder: &Path, more: u64, reserve: u64) -> std::result::Result<(), DavError> {
        let pending = LARGE_PENDING.fetch_add(more, std::sync::atomic::Ordering::SeqCst).saturating_add(more);
        self.0 += more;
        let free = physical_free_bytes(folder).map_err(DavError::Internal)?;
        if large_put_admitted(free, pending, reserve) { Ok(()) } else { Err(DavError::Quota) }
    }
}
impl Drop for LargeHold {
    fn drop(&mut self) {
        LARGE_PENDING.fetch_sub(self.0, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Writes the body to `path` and returns how long it was. `more` makes room for all that has come so far.
async fn receive(
    body: &mut Body,
    path: &Path,
    length: Option<u64>,
    most: u64,
    modified: Option<SystemTime>,
    more: &mut (dyn FnMut(u64) -> std::result::Result<(), DavError> + Send),
) -> std::result::Result<u64, DavError> {
    let full = |error: io::Error| match error.raw_os_error() {
        Some(libc::ENOSPC | libc::EDQUOT) => DavError::Quota,
        _ => DavError::from(error),
    };
    let mut stream = http_body_util::BodyDataStream::new(body);
    let mut out = tokio_fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).await?;
    let mut written = 0u64;
    loop {
        let next = tokio::time::timeout(SILENCE, stream.next()).await;
        let Some(chunk) = next.map_err(|_| DavError::Status(StatusCode::REQUEST_TIMEOUT))? else { break };
        let chunk = chunk.map_err(|_| DavError::Bad)?;
        written = written.saturating_add(chunk.len() as u64);
        if length.is_some_and(|length| written > length) {
            return Err(DavError::Bad);
        }
        if written > most {
            return Err(DavError::Status(StatusCode::PAYLOAD_TOO_LARGE));
        }
        more(written)?;
        out.write_all(&chunk).await.map_err(full)?
    }
    if length.is_some_and(|length| written != length) {
        return Err(DavError::Bad);
    }
    out.flush().await.map_err(full)?;
    let out = out.into_std().await;
    if let Some(modified) = modified {
        out.set_modified(modified)?
    }
    tokio_fs::File::from_std(out).sync_all().await.map_err(full)?;
    Ok(written)
}

fn number(headers: &HeaderMap, name: &str) -> std::result::Result<Option<u64>, DavError> {
    let Some(value) = headers.get(name) else { return Ok(None) };
    value.to_str().ok().and_then(|value| value.trim().parse().ok()).map(Some).ok_or(DavError::Bad)
}
/// How long the body says it is. Programs that do not know send it in chunks; Finder tells it apart.
fn announced(headers: &HeaderMap) -> std::result::Result<Option<u64>, DavError> {
    match (number(headers, "content-length")?, headers.contains_key("transfer-encoding")) {
        (Some(_), true) => Err(DavError::Bad),
        (Some(length), false) => Ok(Some(length)),
        (None, true) => number(headers, "x-expected-entity-length"),
        (None, false) => Err(DavError::Status(StatusCode::LENGTH_REQUIRED)),
    }
}
/// `X-OC-Mtime`, with which rclone and others keep the date of a file.
fn wanted_date(headers: &HeaderMap) -> Option<SystemTime> {
    let seconds = headers.get("x-oc-mtime")?.to_str().ok()?.trim().split('.').next()?.parse::<u32>().ok()?;
    Some(UNIX_EPOCH + std::time::Duration::from_secs(seconds.into()))
}

/// Takes what a refused program is still sending, up to a point. Whoever is cut off while they send
/// never reads the answer, and shows "connection lost" where it should say that the disk is full.
async fn swallow(body: &mut Body) {
    const MOST: usize = 16 * 1024 * 1024;
    let mut stream = http_body_util::BodyDataStream::new(body);
    let mut taken = 0;
    let rest = async {
        while let Some(Ok(chunk)) = stream.next().await {
            taken += chunk.len();
            if taken > MOST {
                break;
            }
        }
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), rest).await;
}

pub(super) async fn put_file(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
    mut body: Body,
) -> std::result::Result<Response, DavError> {
    let result = put(state, user, headers, uri, &mut body).await;
    // Who expects a word before the body waits for it, and reads this one instead.
    if result.is_err() && !headers.contains_key("expect") {
        swallow(&mut body).await
    }
    result
}

async fn put(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
    body: &mut Body,
) -> std::result::Result<Response, DavError> {
    if headers.contains_key("content-range") {
        return Err(DavError::Bad); // A part would replace the whole file.
    }
    let length = announced(headers)?;
    if length.is_some_and(|length| length > state.max_body) {
        return Err(DavError::Status(StatusCode::PAYLOAD_TOO_LARGE));
    }
    let (root, target, scope) = resource(&state.config, user, uri.path())?;
    mutations::require_scope_write(&state.config, user, &scope).map_err(|_| DavError::Forbidden)?;
    if target == root {
        return Err(DavError::Status(StatusCode::METHOD_NOT_ALLOWED));
    }
    let place = Place { state, user, scope, root };
    let seen = match fs::symlink_metadata(&target) {
        Ok(m) if m.is_dir() => return Err(DavError::Status(StatusCode::METHOD_NOT_ALLOWED)),
        Ok(m) if !m.is_file() => return Err(DavError::Bad),
        Ok(m) => Some(m),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) if e.kind() == io::ErrorKind::NotADirectory => return Err(DavError::Status(StatusCode::CONFLICT)),
        Err(e) => return Err(e.into()),
    };
    let touched = [Touched { path: &target, tree: false, name: seen.is_none() }];
    webdav_locks::check(state, user, headers, &target, &touched)?;
    let parent = target
        .parent()
        .filter(|parent| fs::symlink_metadata(parent).is_ok_and(|m| m.is_dir()))
        .ok_or(DavError::Status(StatusCode::CONFLICT))?;
    let old = match &seen {
        Some(seen) => {
            place.may_change(&target, false)?;
            Some(place.old(&target, seen)?)
        }
        None => None,
    };
    let freed = old.as_ref().map_or(0, |old| old.freed);
    let mut large = LargeHold::default();
    if let Some(length) = length.filter(|length| *length > LARGE) {
        large.admit(parent, length, large_put_reserve_bytes())?
    }
    let mut keep = place.wants_version(&target, old.as_ref())?;
    let mut reservation = None;
    if let Some(length) = length {
        reservation = place.reserve(length, freed, &mut keep)?
    }
    let temp = place.temp()?;
    let mut guard = place.guard(&temp, reservation);
    let modified = wanted_date(headers);
    let mut room = if keep { 0 } else { freed };
    let mut step = *STEP.start();
    let mut more = |written: u64| {
        while length.is_none() && written > room {
            let held = mutations::require_disk_capacity(&place.root, step, 0).map_err(quota_error);
            match held.and_then(|()| place.hold(step)) {
                Ok(reservation) => {
                    guard.reservations.extend(reservation);
                    room += step;
                    if room > LARGE {
                        large.admit(parent, step, large_put_reserve_bytes())?
                    }
                    step = (step * 2).min(*STEP.end())
                }
                Err(DavError::Quota) if step > *STEP.start() => step = *STEP.start(),
                Err(DavError::Quota) if keep => {
                    keep = false;
                    room += freed
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    };
    let written = receive(body, &temp, length, state.max_body, modified, &mut more).await?;
    // Receiving may have taken hours.
    if auth::scope_write_root(&state.config, user, &place.scope).map_err(|_| DavError::Forbidden)? != place.root {
        return Err(DavError::Forbidden);
    }
    paths::user_path(&place.root, &place.relative(&target)?).map_err(|_| DavError::Forbidden)?;
    if lifecycle::require_writable(&state.config).is_err() {
        return Err(DavError::Status(StatusCode::SERVICE_UNAVAILABLE));
    }
    webdav_locks::check(state, user, headers, &target, &touched)?;
    if old.is_some() {
        place.may_change(&target, false)?
    }
    let mut kept = false;
    if let Some(old) = &old {
        webdav_props::carry(&target, &temp);
        place.exchange(&temp, &target, old)?;
        kept = keep && place.keep(&temp, &target)?;
    } else {
        mutations::rename_noreplace(&temp, &target)
            .map_err(|e| if mutations::is_exists_error(&e) { DavError::Precondition } else { DavError::Internal(e) })?;
    }
    guard.committed = written as i64 - if kept { 0 } else { freed as i64 };
    mutations::cooperative_permissions(&target).map_err(DavError::Internal)?;
    if old.is_none() {
        place.own(&target).inspect_err(|_| {
            // Without an owner nobody but an administrator could write it again.
            let _ = fs::remove_file(&target);
        })?
    }
    let meta = fs::symlink_metadata(&target).map_err(DavError::from)?;
    note_writer(user, &meta);
    let mut r = empty(if old.is_some() { StatusCode::NO_CONTENT } else { StatusCode::CREATED });
    r.headers_mut().insert("etag", HeaderValue::from_str(&etag_meta(&meta)).map_err(|_| DavError::Bad)?);
    if modified.is_some() {
        r.headers_mut().insert("x-oc-mtime", HeaderValue::from_static("accepted"));
    }
    Ok(r)
}

pub(super) async fn mkcol(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
    body: Body,
) -> std::result::Result<Response, DavError> {
    let payload = to_bytes(body, MAX_XML).await.map_err(|_| DavError::Status(StatusCode::PAYLOAD_TOO_LARGE))?;
    if !payload.is_empty() {
        return Err(DavError::Status(StatusCode::UNSUPPORTED_MEDIA_TYPE));
    }
    let (root, target, scope) = resource(&state.config, user, uri.path())?;
    mutations::require_scope_write(&state.config, user, &scope).map_err(|_| DavError::Forbidden)?;
    if fs::symlink_metadata(&target).is_ok() {
        return Err(DavError::Status(StatusCode::METHOD_NOT_ALLOWED));
    }
    if !target.parent().is_some_and(Path::is_dir) {
        return Err(DavError::Status(StatusCode::CONFLICT));
    }
    webdav_locks::check(state, user, headers, &target, &[Touched { path: &target, tree: false, name: true }])?;
    let place = Place { state, user, scope, root };
    place.create_folder(&target)?;
    Ok(empty(StatusCode::CREATED))
}
impl Place<'_> {
    fn create_folder(&self, target: &Path) -> std::result::Result<(), DavError> {
        fs::create_dir(target).map_err(|_| DavError::Status(StatusCode::CONFLICT))?;
        mutations::cooperative_permissions(target).map_err(DavError::Internal)?;
        self.own(target).inspect_err(|_| {
            let _ = fs::remove_dir(target);
        })
    }
}

pub(super) async fn delete_resource(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
) -> std::result::Result<Response, DavError> {
    let (root, target, scope) = resource(&state.config, user, uri.path())?;
    mutations::require_scope_write(&state.config, user, &scope).map_err(|_| DavError::Forbidden)?;
    if target == root {
        return Err(DavError::Forbidden);
    }
    webdav_locks::check(state, user, headers, &target, &[Touched { path: &target, tree: true, name: true }])?;
    let meta = fs::symlink_metadata(&target).map_err(|_| DavError::NotFound)?;
    if meta.file_type().is_symlink() {
        return Err(DavError::NotFound);
    }
    let place = Place { state, user, scope, root };
    place.may_change(&target, meta.is_dir())?;
    place.trash(&target).map_err(DavError::Internal)?;
    webdav_locks::forget(state, &target);
    Ok(empty(StatusCode::NO_CONTENT))
}

fn tree_size(path: &Path) -> Result<u64> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        bail!("symlink-copy-forbidden")
    };
    if meta.is_file() {
        return Ok(meta.len());
    }
    let mut total = 0;
    for e in walkdir::WalkDir::new(path).follow_links(false).min_depth(1) {
        let e = e?;
        if e.file_type().is_symlink() {
            bail!("symlink-copy-forbidden")
        };
        if e.file_type().is_file() {
            total += e.metadata()?.len()
        }
    }
    Ok(total)
}
type Snapshot = Vec<(PathBuf, (u64, u64, u64, i64, i64, i64, i64, u32))>;
fn copy_snapshot(source: &Path) -> Result<Snapshot> {
    let mut rows = Vec::new();
    for e in walkdir::WalkDir::new(source).follow_links(false) {
        let e = e?;
        let m = fs::symlink_metadata(e.path())?;
        if m.file_type().is_symlink() {
            bail!("symlink-copy-forbidden")
        };
        if !m.is_file() && !m.is_dir() {
            bail!("unsupported-copy-source")
        };
        rows.push((e.into_path(), identity(&m)));
    }
    Ok(rows)
}
fn verify_copy_snapshot(rows: &Snapshot) -> Result<()> {
    for (path, expected) in rows {
        let current = fs::symlink_metadata(path)?;
        if current.file_type().is_symlink() || identity(&current) != *expected {
            bail!("source-mutated")
        }
    }
    Ok(())
}

pub(super) async fn copy_move(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
    moving: bool,
) -> std::result::Result<Response, DavError> {
    let said = |name| headers.get(name).map(|v| v.to_str().unwrap_or("?").trim().to_ascii_lowercase());
    let shallow = match said("depth").as_deref() {
        None | Some("infinity") => false,
        Some("0") if !moving => true,
        Some(_) => return Err(DavError::Bad),
    };
    let overwrite = match said("overwrite").as_deref() {
        None | Some("t") => true,
        Some("f") => false,
        Some(_) => return Err(DavError::Bad),
    };
    let (root, source, scope) = resource(&state.config, user, uri.path())?;
    let (droot, dest, dscope) = destination(&state.config, user, headers)?;
    if root != droot || scope != dscope {
        return Err(DavError::Status(StatusCode::BAD_GATEWAY));
    }
    mutations::require_scope_write(&state.config, user, &scope).map_err(|_| DavError::Forbidden)?;
    let meta = fs::symlink_metadata(&source).map_err(|_| DavError::NotFound)?;
    if meta.file_type().is_symlink() {
        return Err(DavError::NotFound);
    }
    if source == root || dest == root || dest.starts_with(&source) {
        return Err(DavError::Forbidden);
    }
    // Replacing a folder with something in it would take that away first.
    if source.starts_with(&dest) || !dest.parent().is_some_and(Path::is_dir) {
        return Err(DavError::Status(StatusCode::CONFLICT));
    }
    let there = fs::symlink_metadata(&dest).ok();
    let arrival = Touched { path: &dest, tree: true, name: there.is_none() };
    if moving {
        let departure = Touched { path: &source, tree: true, name: true };
        webdav_locks::check(state, user, headers, &source, &[departure, arrival])?
    } else {
        webdav_locks::check(state, user, headers, &source, &[arrival])?
    }
    let place = Place { state, user, scope, root };
    if let Some(there) = &there {
        if there.file_type().is_symlink() {
            return Err(DavError::Forbidden);
        }
        if !overwrite {
            return Err(DavError::Precondition);
        }
        place.may_change(&dest, there.is_dir())?;
    }
    place.may_change(&source, meta.is_dir())?;
    let old = match &there {
        Some(there) if there.is_file() && meta.is_file() => Some(place.old(&dest, there)?),
        _ => None,
    };
    match (moving, &old) {
        (true, Some(old)) => place.move_over(&source, &dest, old)?,
        (true, None) => place.move_to(&source, &dest, there.is_some())?,
        (false, Some(old)) => place.copy_over(&source, &dest, old)?,
        (false, None) if shallow && meta.is_dir() => {
            let displaced = there.as_ref().map(|_| place.trash(&dest)).transpose().map_err(DavError::Internal)?;
            if let Err(error) = place.create_folder(&dest) {
                displaced.into_iter().for_each(Displaced::come_back);
                return Err(error);
            }
            webdav_props::carry(&source, &dest)
        }
        (false, None) => place.copy_to(&source, &dest, there.is_some())?,
    }
    if moving {
        webdav_locks::forget(state, &source)
    }
    mutations::cooperative_permissions(&dest).map_err(DavError::Internal)?;
    Ok(empty(if there.is_some() { StatusCode::NO_CONTENT } else { StatusCode::CREATED }))
}
fn copy_error(error: anyhow::Error) -> DavError {
    if mutations::is_exists_error(&error) { DavError::Precondition } else { DavError::Status(StatusCode::CONFLICT) }
}
impl Place<'_> {
    /// How many programs save: they write a new file and move it over the old one. The name stays the same
    /// file for people, with its tags, comments and links; what was known about the new one ends.
    fn move_over(&self, source: &Path, dest: &Path, old: &Old) -> std::result::Result<(), DavError> {
        let keep = self.wants_version(dest, Some(old))?;
        self.exchange(source, dest, old)?;
        if !(keep && self.keep(source, dest)?) {
            fs::remove_file(source)?;
            mutations::release_quota_committed(&self.state.config, None, &self.root, -(old.freed as i64));
        }
        let (from, to) = (self.relative(source)?, self.relative(dest)?);
        mutations::moved_over(&self.state.config, self.user, &self.scope, &from, &to).map_err(DavError::Internal)
    }
    fn move_to(&self, source: &Path, dest: &Path, replace: bool) -> std::result::Result<(), DavError> {
        let config = &self.state.config;
        let (from, to) = (self.relative(source)?, self.relative(dest)?);
        let journal = mutations::prepare_mutation(config, self.user, &self.scope, "move", &from, &to, &self.root)
            .map_err(DavError::Internal)?;
        let mut displaced = None;
        if replace {
            displaced = Some(self.trash(dest).map_err(|error| {
                mutations::discard_mutation(config, &journal);
                DavError::Internal(error)
            })?)
        }
        let moved = mutations::rename_noreplace(source, dest)
            .map_err(|error| (mutations::is_exists_error(&error), error))
            .and_then(|()| {
                mutations::finalize_mutation(config, &journal).map_err(|error| {
                    let back = mutations::rename_noreplace(dest, source);
                    if let Err(error) = &back {
                        eprintln!("webdav: a move could not be taken back: {error:#}")
                    }
                    (false, error)
                })
            });
        let Err((exists, error)) = moved else { return Ok(()) };
        if fs::symlink_metadata(dest).is_err() {
            mutations::discard_mutation(config, &journal);
            displaced.into_iter().for_each(Displaced::come_back)
        } else if exists {
            mutations::discard_mutation(config, &journal)
        }
        Err(if exists { DavError::Precondition } else { DavError::Internal(error) })
    }
    fn copy_over(&self, source: &Path, dest: &Path, old: &Old) -> std::result::Result<(), DavError> {
        let snapshot = copy_snapshot(source).map_err(copy_error)?;
        let size = tree_size(source).map_err(DavError::Internal)?;
        let mut keep = self.wants_version(dest, Some(old))?;
        let reservation = self.reserve(size, old.freed, &mut keep)?;
        let temp = self.temp()?;
        let mut guard = self.guard(&temp, reservation);
        mutations::copy_noreplace_verified(source, &temp, &mut || verify_copy_snapshot(&snapshot))
            .map_err(copy_error)?;
        // The old file may be gone in a moment: the new one must be on the disk by then.
        File::open(&temp)?.sync_all()?;
        webdav_props::carry(source, &temp);
        self.exchange(&temp, dest, old)?;
        let kept = keep && self.keep(&temp, dest)?;
        guard.committed = size as i64 - if kept { 0 } else { old.freed as i64 };
        Ok(())
    }
    fn copy_to(&self, source: &Path, dest: &Path, replace: bool) -> std::result::Result<(), DavError> {
        let config = &self.state.config;
        let snapshot = copy_snapshot(source).map_err(copy_error)?;
        let size = tree_size(source).map_err(DavError::Internal)?;
        let owner = mutations::quota_owner_id(self.user, &self.scope);
        let reservation =
            mutations::check_quota(config, owner.as_deref(), &self.root, &self.scope, size).map_err(quota_error)?;
        // The old one leaves when the copy is complete and only needs its name.
        let mut displaced = None;
        let result = mutations::copy_noreplace_verified(source, dest, &mut || {
            verify_copy_snapshot(&snapshot)?;
            if replace {
                displaced = Some(self.trash(dest)?)
            }
            Ok(())
        });
        let committed = if result.is_ok() { size as i64 } else { 0 };
        mutations::release_quota_committed(config, reservation.as_deref(), &self.root, committed);
        if let Err(error) = result {
            displaced.into_iter().for_each(Displaced::come_back);
            return Err(copy_error(error));
        }
        webdav_props::carry_tree(source, dest);
        if self.scope == "shared" {
            let (from, to) = (self.relative(source)?, self.relative(dest)?);
            if let Err(error) = mutations::register_shared_copy_owners(config, self.user, &from, &to) {
                let _ = if dest.is_dir() { fs::remove_dir_all(dest) } else { fs::remove_file(dest) };
                displaced.into_iter().for_each(Displaced::come_back);
                return Err(DavError::Internal(error));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_put_space_admission_has_exact_boundary() {
        let gib = 1024u64 * 1024 * 1024;
        assert!(!large_put_admitted(20 * gib - 1, 10 * gib, 10 * gib));
        assert!(large_put_admitted(20 * gib, 10 * gib, 10 * gib));
        assert!(large_put_admitted(21 * gib, 10 * gib, 10 * gib));
    }
    #[test]
    fn physical_free_bytes_reports_fixture_filesystem() {
        let t = tempfile::tempdir().unwrap();
        assert!(physical_free_bytes(t.path()).unwrap() > 0);
    }
    #[test]
    fn large_uploads_leave_room_for_each_other() {
        let t = tempfile::tempdir().unwrap();
        let free = physical_free_bytes(t.path()).unwrap();
        let (mut first, mut second) = (LargeHold::default(), LargeHold::default());
        first.admit(t.path(), free / 3 * 2, 0).unwrap();
        assert!(matches!(second.admit(t.path(), free / 3 * 2, 0), Err(DavError::Quota)));
        drop((first, second));
        assert_eq!(LARGE_PENDING.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
    #[test]
    fn only_old_unfinished_uploads_are_cleared() {
        let t = tempfile::tempdir().unwrap();
        let uploads = t.path().join("homes/one/.uploads");
        fs::create_dir_all(&uploads).unwrap();
        fs::write(uploads.join(format!("dav-{}", security::random_token(16))), b"on its way").unwrap();
        fs::write(uploads.join("dav-notes.txt"), b"not ours").unwrap();
        clear_unfinished(t.path());
        assert_eq!(fs::read_dir(&uploads).unwrap().count(), 2);
    }
    #[test]
    fn how_long_a_body_says_it_is() {
        let headers = |pairs: &[(&'static str, &'static str)]| {
            let pairs = pairs
                .iter()
                .map(|(name, value)| (axum::http::HeaderName::from_static(name), HeaderValue::from_static(value)));
            pairs.collect::<HeaderMap>()
        };
        let chunked = ("transfer-encoding", "chunked");
        assert_eq!(announced(&headers(&[("content-length", "7")])).unwrap(), Some(7));
        assert_eq!(announced(&headers(&[chunked])).unwrap(), None);
        assert_eq!(announced(&headers(&[chunked, ("x-expected-entity-length", "9")])).unwrap(), Some(9));
        assert!(matches!(announced(&headers(&[])), Err(DavError::Status(StatusCode::LENGTH_REQUIRED))));
        assert!(announced(&headers(&[chunked, ("content-length", "7")])).is_err());
        assert!(announced(&headers(&[("content-length", "-1")])).is_err());
        let date = wanted_date(&headers(&[("x-oc-mtime", "1700000000.25")]));
        assert_eq!(date, Some(UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)));
        assert!(wanted_date(&headers(&[("x-oc-mtime", "-5")])).is_none());
    }
}
