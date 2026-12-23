use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, files, lifecycle, mutations, paths, security, sync_catalog,
};
use anyhow::{Context, Result, bail};
use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    extract::{ConnectInfo, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::any,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use dashmap::DashMap;
use futures_util::StreamExt;
use ipnet::IpNet;
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::{OptionalExtension, params};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io,
    net::{IpAddr, SocketAddr},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    fs as tokio_fs,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
};
use tokio_util::io::ReaderStream;

const DAV_PREFIX: &str = "/dav/";
const MAX_XML: usize = 65_536;
const MAX_DEPTH: u8 = 1;
static AUTH_CACHE: Lazy<DashMap<[u8; 32], AuthCacheEntry>> = Lazy::new(DashMap::new);
type PropfindKey = crate::webdav_propfind_cache::Key;
static PROPFIND_FLIGHTS: Lazy<DashMap<PropfindKey, Arc<tokio::sync::OnceCell<Bytes>>>> = Lazy::new(DashMap::new);
static POSIX_LOCKS: Lazy<Mutex<HashMap<String, File>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static LOCK_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"<opaquelocktoken:([A-Za-z0-9_-]{20,128})>").unwrap());
static LARGE_PUT_SLOT: Lazy<Arc<tokio::sync::Semaphore>> = Lazy::new(|| Arc::new(tokio::sync::Semaphore::new(1)));

#[derive(Clone)]
struct DavState {
    config: Arc<Config>,
    trusted: Arc<Vec<IpNet>>,
    max_body: u64,
    lock_ttl: i64,
    auth_ttl: i64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DbFileFingerprint {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AuthDbFingerprint {
    Wal {
        main_dev: u64,
        main_ino: u64,
        main_len: u64,
        wal_dev: u64,
        wal_ino: u64,
        wal_len: u64,
        wal_mtime: i64,
        wal_mtime_nsec: i64,
    },
    Main(DbFileFingerprint),
}
#[derive(Clone, Debug)]
struct AuthCacheEntry {
    expires: i64,
    uid: String,
    user: SessionUser,
    credential_stamp: [u8; 32],
    db_fingerprint: Option<AuthDbFingerprint>,
}
#[cfg(test)]
static DAV_USER_LOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static AUTH_TEST_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));
#[derive(Debug)]
struct DavUser {
    user: SessionUser,
}
struct DavUploadGuard {
    config: Arc<Config>,
    path: PathBuf,
    root: PathBuf,
    reservation: Option<String>,
    committed: i64,
}
impl Drop for DavUploadGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        mutations::release_quota_committed(&self.config, self.reservation.as_deref(), &self.root, self.committed);
    }
}
#[derive(Debug)]
enum DavError {
    Status(StatusCode),
    Locked,
    Precondition,
    NotFound,
    Bad,
    Forbidden,
    Quota,
    Internal(anyhow::Error),
}
impl From<anyhow::Error> for DavError {
    fn from(e: anyhow::Error) -> Self {
        DavError::Internal(e)
    }
}
impl From<io::Error> for DavError {
    fn from(e: io::Error) -> Self {
        DavError::Internal(e.into())
    }
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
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
fn try_large_put_slot(length: u64) -> std::result::Result<Option<tokio::sync::OwnedSemaphorePermit>, DavError> {
    if length <= 1024 * 1024 * 1024 {
        return Ok(None);
    }
    LARGE_PUT_SLOT.clone().try_acquire_owned().map(Some).map_err(|_| DavError::Status(StatusCode::SERVICE_UNAVAILABLE))
}
fn physical_free_bytes(path: &Path) -> Result<u64> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    let stat = unsafe { stat.assume_init() };
    Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}
fn response(status: StatusCode, body: impl Into<Body>) -> Response {
    let mut r = Response::new(body.into());
    *r.status_mut() = status;
    r
}
fn empty(status: StatusCode) -> Response {
    response(status, Body::empty())
}
fn challenge() -> Response {
    let mut r = empty(StatusCode::UNAUTHORIZED);
    r.headers_mut()
        .insert("www-authenticate", HeaderValue::from_static("Basic realm=\"shNAS WebDAV\", charset=\"UTF-8\""));
    r.headers_mut().insert("ms-author-via", HeaderValue::from_static("DAV"));
    r.headers_mut().insert("dav", HeaderValue::from_static("1,2"));
    r
}
fn map_error(e: DavError) -> Response {
    match e {
        DavError::Status(s) => empty(s),
        DavError::Locked => empty(StatusCode::LOCKED),
        DavError::Precondition => empty(StatusCode::PRECONDITION_FAILED),
        DavError::NotFound => empty(StatusCode::NOT_FOUND),
        DavError::Bad => empty(StatusCode::BAD_REQUEST),
        DavError::Forbidden => empty(StatusCode::FORBIDDEN),
        DavError::Quota => empty(StatusCode::INSUFFICIENT_STORAGE),
        DavError::Internal(err) => {
            eprintln!("webdav error: {err:#}");
            empty(StatusCode::BAD_REQUEST)
        }
    }
}
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}
fn etag_meta(m: &fs::Metadata) -> String {
    sync_catalog::metadata_etag(m)
}
fn etag(path: &Path) -> Result<String> {
    Ok(etag_meta(&fs::symlink_metadata(path)?))
}
fn identity(m: &fs::Metadata) -> (u64, u64, u64, i64, i64, i64, i64, u32) {
    (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec(), m.mode())
}
fn stable_identity(m: &fs::Metadata) -> (u64, u64, u64, i64, i64, u32) {
    (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec(), m.mode())
}
fn source_identity(m: &fs::Metadata) -> (u64, u64, u64, i64, i64, i64, i64, u32) {
    (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec(), m.mode())
}
fn own_posix_lock(meta: &fs::Metadata) -> bool {
    let wanted = (meta.dev(), meta.ino());
    POSIX_LOCKS.lock().unwrap().values().any(|f| f.metadata().ok().is_some_and(|m| (m.dev(), m.ino()) == wanted))
}
fn foreign_write_lock(file: &File) -> bool {
    let mut lock =
        libc::flock { l_type: libc::F_WRLCK as _, l_whence: libc::SEEK_SET as _, l_start: 0, l_len: 0, l_pid: 0 };
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_GETLK, &mut lock) };
    rc == 0 && lock.l_type != libc::F_UNLCK as libc::c_short
}
fn private_component(raw: &str) -> bool {
    paths::decode_path(raw).map(|decoded| paths::reserved_scope_path(Path::new(&decoded))).unwrap_or(true)
}
fn valid_token(t: &str) -> bool {
    (20..=128).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn db_file_fingerprint(path: &Path) -> io::Result<DbFileFingerprint> {
    let m = fs::metadata(path)?;
    if !m.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "auth-db-not-file"));
    }
    Ok(DbFileFingerprint {
        dev: m.dev(),
        ino: m.ino(),
        len: m.len(),
        mtime: m.mtime(),
        mtime_nsec: m.mtime_nsec(),
        ctime: m.ctime(),
        ctime_nsec: m.ctime_nsec(),
    })
}
fn wal_auth_fingerprint(main: DbFileFingerprint, wal: DbFileFingerprint) -> AuthDbFingerprint {
    AuthDbFingerprint::Wal {
        main_dev: main.dev,
        main_ino: main.ino,
        main_len: main.len,
        wal_dev: wal.dev,
        wal_ino: wal.ino,
        wal_len: wal.len,
        wal_mtime: wal.mtime,
        wal_mtime_nsec: wal.mtime_nsec,
    }
}
fn auth_db_fingerprint(db_path: &Path) -> io::Result<AuthDbFingerprint> {
    let main = db_file_fingerprint(db_path)?;
    let mut wal_name = db_path.as_os_str().to_os_string();
    wal_name.push("-wal");
    let wal_path = PathBuf::from(wal_name);
    let wal = match db_file_fingerprint(&wal_path) {
        Ok(wal) if wal.len > 0 => Some(wal),
        Ok(_) => None,
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if let Some(wal) = wal {
        return Ok(wal_auth_fingerprint(main, wal));
    }
    let main_again = db_file_fingerprint(db_path)?;
    if main != main_again {
        return Err(io::Error::new(io::ErrorKind::WouldBlock, "auth-db-changed-during-fingerprint"));
    }
    let wal_again = match db_file_fingerprint(&wal_path) {
        Ok(wal) if wal.len > 0 => Some(wal),
        Ok(_) => None,
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if let Some(wal) = wal_again {
        Ok(wal_auth_fingerprint(main_again, wal))
    } else {
        Ok(AuthDbFingerprint::Main(main_again))
    }
}
fn stable_auth_fingerprint(
    before: Option<AuthDbFingerprint>,
    after: Option<AuthDbFingerprint>,
) -> Option<AuthDbFingerprint> {
    match (before, after) {
        (Some(a), Some(b)) if a == b => Some(b),
        _ => None,
    }
}
fn auth_key(config: &Config, user: &str, password: &str) -> [u8; 32] {
    security::hmac_sha256(&config.secret, format!("{user}\0{password}").as_bytes())
}
fn dav_credentials(
    config: &Config,
    conn: &rusqlite::Connection,
    user: &SessionUser,
) -> Result<(Option<String>, Vec<String>, [u8; 32])> {
    let primary = conn
        .query_row("SELECT password_verifier FROM users WHERE id=?", params![user.id], |r| r.get::<_, String>(0))
        .optional()?;
    let credentials = conn
        .prepare("SELECT verifier FROM dav_passwords WHERE owner_id=? AND revoked=0 ORDER BY id")?
        .query_map(params![user.id], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut payload = b"shnas/dav-auth-credentials/v1\0".to_vec();
    payload.extend_from_slice(&serde_json::to_vec(&(user.session_epoch, &primary, &credentials))?);
    let stamp = security::hmac_sha256(&config.secret, &payload);
    Ok((primary, credentials, stamp))
}
fn load_dav_user(conn: &rusqlite::Connection, username: &str) -> Result<Option<(DavUser, bool)>> {
    #[cfg(test)]
    {
        DAV_USER_LOADS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    let row=conn.query_row("SELECT id,username,role,state,must_change_password,guest,COALESCE((SELECT enabled FROM feature_flags WHERE name='webdav'),0),session_epoch FROM users WHERE username=? COLLATE NOCASE",params![username],|r|Ok((DavUser{user:SessionUser{id:r.get(0)?,username:r.get(1)?,role:r.get(2)?,state:r.get(3)?,quota_bytes:0,must_change_password:r.get::<_,i64>(4)?!=0,session_epoch:r.get(7)?,guest:r.get::<_,i64>(5)?!=0,created:0,password_changed:0,privacy_mode:false,display_name:String::new(),email:String::new(),timezone:String::new(),locale:String::new(),csrf:String::new(),sid:String::new(),restricted:false,device_id:String::new()}},r.get::<_,i64>(6)?!=0))).optional()?;
    Ok(row)
}
fn trusted_https(state: &DavState, peer: SocketAddr, headers: &HeaderMap) -> bool {
    state.trusted.iter().any(|n| n.contains(&peer.ip()))
        && headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("https"))
}
fn authenticate(
    state: &DavState,
    peer: SocketAddr,
    headers: &HeaderMap,
    snapshot_fast: bool,
) -> std::result::Result<SessionUser, Response> {
    if !trusted_https(state, peer, headers) {
        return Err(empty(StatusCode::FORBIDDEN));
    }
    let raw = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
    let Some(encoded) = raw.strip_prefix("Basic ") else { return Err(challenge()) };
    let decoded = B64.decode(encoded).ok().and_then(|v| String::from_utf8(v).ok());
    let Some(decoded) = decoded else { return Err(challenge()) };
    let Some((username, password)) = decoded.split_once(':') else { return Err(challenge()) };
    if username.is_empty() || username.len() > 64 || password.is_empty() || password.len() > 4096 {
        return Err(challenge());
    }
    let key = auth_key(&state.config, username, password);
    let timestamp = now();
    let before_fingerprint = if snapshot_fast { auth_db_fingerprint(&state.config.db).ok() } else { None };
    if let Some(fingerprint) = before_fingerprint.as_ref() {
        if let Some(entry) = AUTH_CACHE.get(&key) {
            if entry.expires > timestamp && entry.db_fingerprint.as_ref() == Some(fingerprint) {
                return Ok(entry.user.clone());
            }
        }
    }
    let conn = match db::open_readonly(&state.config.db) {
        Ok(v) => v,
        Err(_) => return Err(empty(StatusCode::INTERNAL_SERVER_ERROR)),
    };
    let Some((dav, enabled)) = load_dav_user(&conn, username).ok().flatten() else {
        drop(conn);
        let Some(_budget) = auth::password_protocol_admission(&state.config, peer, headers, username)
            .map_err(|_| empty(StatusCode::SERVICE_UNAVAILABLE))?
        else {
            return Err(empty(StatusCode::TOO_MANY_REQUESTS));
        };
        let _ = security::password_hash(password);
        return Err(challenge());
    };
    if !enabled {
        return Err(challenge());
    }
    if dav.user.guest || dav.user.must_change_password || dav.user.state != "active" {
        return Err(challenge());
    }
    let (primary, credentials, credential_stamp) =
        dav_credentials(&state.config, &conn, &dav.user).map_err(|_| empty(StatusCode::SERVICE_UNAVAILABLE))?;
    if let Some(entry) = AUTH_CACHE.get(&key) {
        if entry.expires > timestamp
            && entry.uid == dav.user.id
            && entry.credential_stamp == credential_stamp
            && entry.user.session_epoch == dav.user.session_epoch
        {
            let expires = entry.expires;
            drop(entry);
            if snapshot_fast {
                drop(conn);
                let fingerprint =
                    stable_auth_fingerprint(before_fingerprint, auth_db_fingerprint(&state.config.db).ok());
                AUTH_CACHE.insert(
                    key,
                    AuthCacheEntry {
                        expires,
                        uid: dav.user.id.clone(),
                        user: dav.user.clone(),
                        credential_stamp,
                        db_fingerprint: fingerprint,
                    },
                );
            }
            return Ok(dav.user);
        }
    }
    drop(conn);
    let Some(budget) = auth::password_protocol_admission(&state.config, peer, headers, username)
        .map_err(|_| empty(StatusCode::SERVICE_UNAVAILABLE))?
    else {
        return Err(empty(StatusCode::TOO_MANY_REQUESTS));
    };
    let accepted = primary.as_deref().is_some_and(|v| security::verify_account_password(password, v))
        || credentials.iter().any(|v| security::verify_password(password, v));
    if !accepted {
        return Err(challenge());
    }
    budget.success().map_err(|_| empty(StatusCode::SERVICE_UNAVAILABLE))?;
    let fingerprint = if snapshot_fast {
        stable_auth_fingerprint(before_fingerprint, auth_db_fingerprint(&state.config.db).ok())
    } else {
        None
    };
    if AUTH_CACHE.len() >= 512 {
        AUTH_CACHE.retain(|_, v| v.expires > timestamp);
        if AUTH_CACHE.len() >= 512 {
            AUTH_CACHE.clear()
        }
    }
    AUTH_CACHE.insert(
        key,
        AuthCacheEntry {
            expires: timestamp + state.auth_ttl,
            uid: dav.user.id.clone(),
            user: dav.user.clone(),
            credential_stamp,
            db_fingerprint: fingerprint,
        },
    );
    Ok(dav.user)
}

fn dav_scope_root(config: &Config, user: &SessionUser, scope: &str) -> Result<PathBuf> {
    auth::scope_root(config, user, scope)
}

fn resource(
    config: &Config,
    user: &SessionUser,
    raw_path: &str,
) -> std::result::Result<(PathBuf, PathBuf, String), DavError> {
    let decoded = paths::decode_path(raw_path).map_err(|_| DavError::Bad)?;
    if !decoded.starts_with(DAV_PREFIX) {
        return Err(DavError::NotFound);
    }
    let rest = &decoded[DAV_PREFIX.len()..];
    let (mut scope, mut name) = if let Some(v) = rest.strip_prefix("home/") {
        ("home".to_owned(), v.to_owned())
    } else if rest == "home" {
        ("home".to_owned(), String::new())
    } else if let Some(v) = rest.strip_prefix("shared/") {
        ("shared".to_owned(), v.to_owned())
    } else if rest == "shared" {
        ("shared".to_owned(), String::new())
    } else if let Some(v) = rest.strip_prefix("team/") {
        let mut p = v.splitn(2, '/');
        let id = p.next().unwrap_or("");
        if id.len() != 36 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            return Err(DavError::NotFound);
        }
        (format!("team:{id}"), p.next().unwrap_or("").to_owned())
    } else {
        return Err(DavError::NotFound);
    };
    if name.ends_with('/') {
        name.pop();
    }
    if private_component(&name) {
        return Err(DavError::NotFound);
    }
    let root = dav_scope_root(config, user, &scope).map_err(|_| DavError::NotFound)?;
    let target = paths::user_path(&root, &name).map_err(|_| DavError::NotFound)?;
    Ok((root, target, std::mem::take(&mut scope)))
}
fn normalized_authority(raw: &str, scheme: &str) -> Option<(String, u16)> {
    let authority = raw.parse::<axum::http::uri::Authority>().ok()?;
    let port = authority.port_u16().unwrap_or(if scheme.eq_ignore_ascii_case("https") { 443 } else { 80 });
    Some((authority.host().trim_matches(&['[', ']'][..]).to_ascii_lowercase(), port))
}
fn destination(
    config: &Config,
    user: &SessionUser,
    headers: &HeaderMap,
) -> std::result::Result<(PathBuf, PathBuf, String), DavError> {
    let raw = headers
        .get("destination")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty() && v.len() <= 4096)
        .ok_or(DavError::Bad)?;
    let uri: Uri = raw.parse().map_err(|_| DavError::Bad)?;
    if let Some(authority) = uri.authority() {
        let scheme = uri.scheme_str().ok_or(DavError::Bad)?;
        if !scheme.eq_ignore_ascii_case("https") {
            return Err(DavError::Forbidden);
        }
        let host = headers.get("host").and_then(|v| v.to_str().ok()).unwrap_or("");
        if normalized_authority(authority.as_str(), scheme) != normalized_authority(host, scheme) {
            return Err(DavError::Forbidden);
        }
    }
    if uri.query().is_some() {
        return Err(DavError::Bad);
    }
    resource(config, user, uri.path())
}
fn depth(headers: &HeaderMap) -> std::result::Result<u8, DavError> {
    let v = headers.get("depth").and_then(|v| v.to_str().ok()).unwrap_or("infinity").to_ascii_lowercase();
    match v.as_str() {
        "0" => Ok(0),
        "1" => Ok(1),
        _ => Err(DavError::Bad),
    }
}
fn lock_token(headers: &HeaderMap) -> String {
    let direct = headers
        .get("lock-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim_matches(&['<', '>'][..])
        .strip_prefix("opaquelocktoken:")
        .unwrap_or("");
    if !direct.is_empty() {
        return direct.to_owned();
    }
    headers
        .get("if")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| LOCK_RE.captures(v))
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_owned())
        .unwrap_or_default()
}
// Lock preconditions read through a read-only connection. The previous version
// ran an unconditional `DELETE FROM dav_locks` here, so every PUT, COPY, MOVE
// and DELETE took the SQLite write lock and paid a WAL commit even when no lock
// had expired. That serialized concurrent writes: measured on this host, 64 KiB
// PUT latency sat at about 45 ms and throughput stayed flat near 20 RPS from one
// to eight writers, while MKCOL, which does not call this function, completed in
// 0.47 ms. Expired rows are now swept only when at least one exists, and the
// sweep failure is non-fatal because expiry is already enforced by the queries.
fn preconditions(
    state: &DavState,
    headers: &HeaderMap,
    target: &Path,
    descendants: bool,
) -> std::result::Result<(), DavError> {
    if let Some(cond) = headers.get("if-match").and_then(|v| v.to_str().ok()) {
        if cond != "*" && (!target.exists() || etag(target).ok().as_deref() != Some(cond)) {
            return Err(DavError::Precondition);
        }
    }
    if headers.get("if-none-match").and_then(|v| v.to_str().ok()) == Some("*") && target.exists() {
        return Err(DavError::Precondition);
    }
    let token = lock_token(headers);
    let timestamp = now();
    let conn = db::open_readonly(&state.config.db).map_err(DavError::Internal)?;
    let rows = {
        let mut s = conn
            .prepare("SELECT token,path FROM dav_locks WHERE expires>?")
            .map_err(|e| DavError::Internal(e.into()))?;
        s.query_map(params![timestamp], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| DavError::Internal(e.into()))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| DavError::Internal(e.into()))?
    };
    let expired: i64 = conn
        .query_row("SELECT count(*) FROM dav_locks WHERE expires<=?", params![timestamp], |r| r.get(0))
        .map_err(|e| DavError::Internal(e.into()))?;
    drop(conn);
    if expired > 0 {
        if let Ok(writer) = db::open(&state.config.db) {
            let _ = writer.execute("DELETE FROM dav_locks WHERE expires<=?", params![timestamp]);
        }
    }
    let path = target.to_string_lossy();
    for (row_token, locked) in rows {
        let affected = path == locked
            || path.starts_with(&(locked.clone() + "/"))
            || (descendants && locked.starts_with(&(path.to_string() + "/")));
        if affected && token != row_token {
            return Err(DavError::Locked);
        }
    }
    Ok(())
}

fn quote_component(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC)
        .to_string()
        .replace("%2E", ".")
        .replace("%2D", "-")
        .replace("%5F", "_")
        .replace("%7E", "~")
}
fn href(scope: &str, root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    let parts = rel
        .components()
        .filter_map(|c| {
            if let std::path::Component::Normal(v) = c { Some(quote_component(&v.to_string_lossy())) } else { None }
        })
        .collect::<Vec<_>>();
    let prefix = if let Some(team) = scope.strip_prefix("team:") {
        format!("/dav/team/{team}/")
    } else {
        format!("/dav/{scope}/")
    };
    if parts.is_empty() { prefix } else { format!("{prefix}{}", parts.join("/")) }
}
const DAV_URI_HEX: &[u8; 16] = b"0123456789ABCDEF";
fn push_uri_component(out: &mut String, value: &str) {
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || byte == 45 || byte == 46 || byte == 95 || byte == 126 {
            out.push(char::from(byte))
        } else {
            out.push(char::from(37));
            out.push(char::from(DAV_URI_HEX[(byte >> 4) as usize]));
            out.push(char::from(DAV_URI_HEX[(byte & 15) as usize]))
        }
    }
}
fn push_href(out: &mut String, scope: &str, root: &Path, path: &Path) {
    if let Some(team) = scope.strip_prefix("team:") {
        out.push_str("/dav/team/");
        out.push_str(team);
        out.push(char::from(47))
    } else {
        out.push_str("/dav/");
        out.push_str(scope);
        out.push(char::from(47))
    }
    let rel = path.strip_prefix(root).unwrap_or(path);
    let mut wrote = false;
    for component in rel.components() {
        if let std::path::Component::Normal(value) = component {
            if wrote {
                out.push(char::from(47))
            }
            push_uri_component(out, &value.to_string_lossy());
            wrote = true
        }
    }
}
fn dav_timestamp_ns(sec: i64, nsec: i64) -> i64 {
    sec.saturating_mul(1_000_000_000).saturating_add(nsec)
}
fn push_etag_xml(out: &mut String, m: &fs::Metadata) {
    use std::fmt::Write as _;
    let size = m.len().min(i64::MAX as u64) as i64;
    let mtime = dav_timestamp_ns(m.mtime(), m.mtime_nsec());
    let ctime = dav_timestamp_ns(m.ctime(), m.ctime_nsec());
    write!(out, "&quot;{:x}-{:x}-{:x}&quot;", mtime, size, ctime).unwrap()
}
fn push_propfind_response(out: &mut String, scope: &str, root: &Path, path: &Path, m: &fs::Metadata) {
    use std::fmt::Write as _;
    out.push_str("<D:response><D:href>");
    push_href(out, scope, root, path);
    if m.is_dir() && !out.ends_with(char::from(47)) {
        out.push(char::from(47))
    }
    out.push_str("</D:href><D:propstat><D:prop><D:resourcetype>");
    if m.is_dir() {
        out.push_str("<D:collection/>")
    }
    out.push_str("</D:resourcetype><D:getcontentlength>");
    let len = if m.is_dir() { 0 } else { m.len() };
    write!(out, "{len}").unwrap();
    out.push_str("</D:getcontentlength><D:getetag>");
    push_etag_xml(out, m);
    out.push_str("</D:getetag></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>")
}
fn valid_xml(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    let mut r = quick_xml::Reader::from_reader(bytes);
    let mut buf = Vec::new();
    loop {
        match r.read_event_into(&mut buf) {
            Ok(quick_xml::events::Event::Eof) => return true,
            Ok(_) => {}
            Err(_) => return false,
        }
        buf.clear()
    }
}

#[inline(never)]
fn propfind_document(
    root: &Path,
    target: &Path,
    scope: &str,
    d: u8,
    mut builder: Option<&mut crate::webdav_propfind_cache::Builder>,
) -> std::result::Result<(Bytes, bool), DavError> {
    let meta = fs::symlink_metadata(target).map_err(|_| DavError::NotFound)?;
    if meta.file_type().is_symlink() {
        return Err(DavError::NotFound);
    }
    let mut cacheable = d > 0 && meta.is_dir();
    let mut entries = vec![target.to_path_buf()];
    if d > 0 && meta.is_dir() {
        for e in fs::read_dir(target).map_err(|_| DavError::NotFound)? {
            let p = e.map_err(|_| DavError::NotFound)?.path();
            if p.strip_prefix(root).is_ok_and(paths::reserved_scope_path) {
                continue;
            }
            entries.push(p)
        }
    }
    if let Some(watch) = builder.as_deref_mut() {
        watch.prepare_files(entries.len().saturating_sub(1))
    }
    let mut out = String::with_capacity(96usize.saturating_add(entries.len().saturating_mul(320)));
    out.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?><D:multistatus xmlns:D=\"DAV:\">");
    for p in entries {
        if p != target && cacheable {
            if !builder.as_deref_mut().is_some_and(|watch| watch.watch_file_path(&p)) {
                cacheable = false
            }
        }
        let m = fs::symlink_metadata(&p).map_err(|_| DavError::NotFound)?;
        if m.file_type().is_symlink() {
            continue;
        }
        if p != target && (!m.is_file() || m.nlink() != 1) {
            cacheable = false
        }
        push_propfind_response(&mut out, scope, root, &p, &m);
        if p != target && cacheable {
            if !builder.as_deref_mut().is_some_and(|watch| watch.record_file(p, &m)) {
                cacheable = false
            }
        }
    }
    out.push_str("</D:multistatus>");
    Ok((Bytes::from(out), cacheable))
}
async fn propfind_singleflight<F>(key: PropfindKey, build: F) -> std::result::Result<Bytes, DavError>
where
    F: FnOnce() -> std::result::Result<Bytes, DavError> + Send,
{
    use dashmap::mapref::entry::Entry;
    let (cell, leader) = match PROPFIND_FLIGHTS.entry(key.clone()) {
        Entry::Occupied(entry) => (entry.get().clone(), false),
        Entry::Vacant(entry) => {
            let cell = Arc::new(tokio::sync::OnceCell::new());
            entry.insert(cell.clone());
            (cell, true)
        }
    };
    if leader {
        tokio::task::yield_now().await
    }
    let result = cell.get_or_try_init(|| async move { build() }).await.cloned();
    if leader {
        PROPFIND_FLIGHTS.remove(&key);
    }
    result
}
fn propfind_cached_document(
    root: &Path,
    target: &Path,
    scope: &str,
    d: u8,
    key: &PropfindKey,
) -> std::result::Result<Bytes, DavError> {
    if let Some(document) = crate::webdav_propfind_cache::lookup(key) {
        return Ok(document);
    }
    let mut builder = crate::webdav_propfind_cache::begin_for_key(key, target, d);
    let (document, cacheable) = propfind_document(root, target, scope, d, builder.as_mut())?;
    if let Some(builder) = builder {
        crate::webdav_propfind_cache::store_if_unchanged(key.clone(), builder, document.clone(), cacheable)
    }
    Ok(document)
}
async fn propfind(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
    body: Body,
) -> std::result::Result<Response, DavError> {
    let (root, target, scope) = resource(&state.config, user, uri.path())?;
    let d = depth(headers)?;
    let payload = to_bytes(body, MAX_XML).await.map_err(|_| DavError::Bad)?;
    if !valid_xml(&payload) {
        return Err(DavError::Bad);
    }
    let key = (target.clone(), scope.clone(), d, payload.clone());
    if let Some(document) = crate::webdav_propfind_cache::lookup(&key) {
        let mut r = response(StatusCode::MULTI_STATUS, document);
        r.headers_mut().insert("content-type", HeaderValue::from_static("application/xml; charset=utf-8"));
        return Ok(r);
    }
    let build_key = key.clone();
    let document =
        propfind_singleflight(key, move || propfind_cached_document(&root, &target, &scope, d, &build_key)).await?;
    let mut r = response(StatusCode::MULTI_STATUS, document);
    r.headers_mut().insert("content-type", HeaderValue::from_static("application/xml; charset=utf-8"));
    Ok(r)
}

fn strong_etag_matches(raw: &str, current: &str) -> bool {
    raw.split(',').map(str::trim).any(|value| value == "*" || (!value.starts_with("W/") && value == current))
}
fn weak_etag_matches(raw: &str, current: &str) -> bool {
    let current = current.strip_prefix("W/").unwrap_or(current);
    raw.split(',').map(str::trim).any(|value| value == "*" || value.strip_prefix("W/").unwrap_or(value) == current)
}
fn insert_last_modified(headers: &mut HeaderMap, meta: &fs::Metadata) {
    if let Ok(modified) = meta.modified() {
        let dt: chrono::DateTime<chrono::Utc> = modified.into();
        if let Ok(value) = HeaderValue::from_str(&dt.format("%a, %d %b %Y %H:%M:%S GMT").to_string()) {
            headers.insert("last-modified", value);
        }
    }
}
fn conditional_etag_response(status: StatusCode, current: &str, meta: &fs::Metadata) -> Response {
    let mut r = empty(status);
    auth::apply_common_headers(r.headers_mut());
    r.headers_mut().insert("etag", HeaderValue::from_str(current).unwrap());
    insert_last_modified(r.headers_mut(), meta);
    r
}
fn if_range_matches(value: &str, meta: &fs::Metadata, current: &str) -> bool {
    let value = value.trim();
    if value.starts_with("\"") || value.starts_with("W/") {
        return !value.starts_with("W/") && value == current;
    }
    let Ok(date) = chrono::DateTime::parse_from_rfc2822(value) else { return false };
    let sec = meta.mtime();
    let nsec = meta.mtime_nsec();
    sec < date.timestamp() || (sec == date.timestamp() && nsec == 0)
}
fn direct_range(
    headers: &HeaderMap,
    size: u64,
    meta: &fs::Metadata,
    current: &str,
) -> std::result::Result<Option<(u64, u64)>, ()> {
    let Some(raw) = headers.get("range").and_then(|v| v.to_str().ok()) else { return Ok(None) };
    if headers.get("if-range").and_then(|v| v.to_str().ok()).is_some_and(|v| !if_range_matches(v, meta, current)) {
        return Ok(None);
    }
    let Some(spec) = raw.strip_prefix("bytes=") else { return Err(()) };
    if spec.contains(",") {
        return Ok(None);
    }
    let Some((left, right)) = spec.split_once("-") else { return Err(()) };
    let (mut start, mut end) = (0u64, size.saturating_sub(1));
    if !left.is_empty() {
        start = left.parse::<u64>().map_err(|_| ())?;
        if !right.is_empty() {
            end = right.parse::<u64>().map_err(|_| ())?
        }
    } else if !right.is_empty() {
        let n = right.parse::<u64>().map_err(|_| ())?;
        if n == 0 {
            return Err(());
        }
        start = size.saturating_sub(n)
    } else {
        return Err(());
    }
    if size == 0 || start > end || start >= size {
        return Err(());
    }
    end = end.min(size - 1);
    Ok(Some((start, end)))
}
fn stable_read_file(target: &Path, expected: &fs::Metadata) -> std::result::Result<tokio_fs::File, DavError> {
    let retained = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(target)
        .map_err(DavError::from)?;
    let actual = retained.metadata().map_err(DavError::from)?;
    if identity(&actual) != identity(expected) {
        return Err(DavError::Precondition);
    }
    Ok(tokio_fs::File::from_std(retained))
}
async fn direct_get_file(
    target: &Path,
    meta: &fs::Metadata,
    mut file: tokio_fs::File,
    headers: &HeaderMap,
    head: bool,
    current: &str,
) -> std::result::Result<Response, DavError> {
    let size = meta.len();
    let range = match direct_range(headers, size, meta, current) {
        Ok(v) => v,
        Err(()) => {
            let mut r = conditional_etag_response(StatusCode::RANGE_NOT_SATISFIABLE, current, meta);
            r.headers_mut().insert("content-range", HeaderValue::from_str(&format!("bytes */{size}")).unwrap());
            return Ok(r);
        }
    };
    let (start, end, status) = range.map(|(start, end)| (start, end, StatusCode::PARTIAL_CONTENT)).unwrap_or((
        0,
        size.saturating_sub(1),
        StatusCode::OK,
    ));
    let count = if size == 0 { 0 } else { end - start + 1 };
    let body = if head {
        Body::empty()
    } else {
        if start > 0 {
            file.seek(io::SeekFrom::Start(start)).await.map_err(DavError::from)?;
        }
        Body::from_stream(ReaderStream::with_capacity(file.take(count), crate::files::STREAM_CHUNK_BYTES))
    };
    let mut r = response(status, body);
    auth::apply_common_headers(r.headers_mut());
    r.headers_mut().insert("content-length", HeaderValue::from_str(&count.to_string()).unwrap());
    let label = target.file_name().and_then(|v| v.to_str()).unwrap_or("file");
    r.headers_mut().insert("content-type", HeaderValue::from_str(&files::mime_for(label)).unwrap());
    r.headers_mut().insert("accept-ranges", HeaderValue::from_static("bytes"));
    r.headers_mut().insert("etag", HeaderValue::from_str(current).unwrap());
    insert_last_modified(r.headers_mut(), meta);
    if status == StatusCode::PARTIAL_CONTENT {
        r.headers_mut().insert("content-range", HeaderValue::from_str(&format!("bytes {start}-{end}/{size}")).unwrap());
    }
    Ok(r)
}
fn dav_accel_redirect(r: &mut Response) -> Result<()> {
    let raw = r.headers().get("x-accel-redirect").and_then(|v| v.to_str().ok()).context("missing-x-accel-redirect")?;
    let suffix = raw.strip_prefix("/__shnas_data__/").context("unexpected-x-accel-prefix")?;
    let value = HeaderValue::from_str(&format!("/__shnas_dav_data__/{suffix}"))?;
    r.headers_mut().insert("x-accel-redirect", value);
    Ok(())
}
async fn get_file(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
    head: bool,
) -> std::result::Result<Response, DavError> {
    let (root, target, scope) = resource(&state.config, user, uri.path())?;
    let meta = fs::symlink_metadata(&target).map_err(|_| DavError::NotFound)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(DavError::NotFound);
    }
    let retained = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&target)
        .map_err(DavError::from)?;
    if identity(&retained.metadata()?) != identity(&meta) {
        return Err(DavError::Precondition);
    }
    let method = if head { Method::HEAD } else { Method::GET };
    let offload = std::env::var("NAS_HTTP_OFFLOAD_WEBDAV")
        .ok()
        .is_some_and(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"));
    if auth::scope_root(&state.config, user, &scope).map_err(|_| DavError::NotFound)? != root {
        return Err(DavError::NotFound);
    }
    let label = target.file_name().and_then(|v| v.to_str()).unwrap_or("file");
    if offload && !crate::http_file::needs_application_response(headers, &method) {
        if let Ok(mut response) = files::accel_resolved_response(&state.config, &target, label, false) {
            dav_accel_redirect(&mut response).map_err(DavError::Internal)?;
            return Ok(response);
        }
    }
    Ok(crate::http_file::serve_opened(retained, label, headers, &method, Some(&files::mime_for(label)), None, None)
        .await)
}

async fn stream_exact(body: Body, path: &Path, length: u64) -> Result<()> {
    let mut stream = body.into_data_stream();
    let mut out = tokio_fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).await?;
    let mut written = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        written = written.checked_add(chunk.len() as u64).context("length")?;
        if written > length {
            bail!("length")
        };
        out.write_all(&chunk).await?
    }
    if written != length {
        bail!("truncated-body")
    };
    out.flush().await?;
    out.sync_all().await?;
    Ok(())
}
fn rename_exchange(a: &Path, b: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let a = CString::new(a.as_os_str().as_bytes())?;
    let b = CString::new(b.as_os_str().as_bytes())?;
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
async fn put_file(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
    body: Body,
) -> std::result::Result<Response, DavError> {
    if headers.get("transfer-encoding").is_some() {
        return Err(DavError::Bad);
    }
    let length = headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v <= state.max_body)
        .ok_or(DavError::Bad)?;
    let (root, target, scope) = resource(&state.config, user, uri.path())?;
    if target == root {
        return Err(DavError::Bad);
    }
    mutations::require_scope_write(&state.config, user, &scope).map_err(|_| DavError::Forbidden)?;
    preconditions(state, headers, &target, false)?;
    let parent = target
        .parent()
        .filter(|p| p.is_dir() && !fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(true))
        .ok_or(DavError::NotFound)?;
    let old = match fs::symlink_metadata(&target) {
        Ok(m) => {
            if m.file_type().is_symlink() || !m.is_file() {
                return Err(DavError::Bad);
            }
            if scope == "shared" {
                let relative = files::rel(&target, &root).map_err(DavError::Internal)?;
                mutations::require_shared_owner(&state.config, user, &scope, &relative, false)
                    .map_err(|_| DavError::Forbidden)?;
            }
            let retained = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&target)
                .map_err(DavError::from)?;
            let rm = retained.metadata().map_err(DavError::from)?;
            if identity(&rm) != identity(&m) {
                return Err(DavError::Precondition);
            }
            if foreign_write_lock(&retained) && !own_posix_lock(&rm) {
                return Err(DavError::Locked);
            }
            Some((retained, identity(&rm), stable_identity(&rm)))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let _large_put_guard = try_large_put_slot(length)?;
    if _large_put_guard.is_some() {
        let reserve = large_put_reserve_bytes();
        let free = physical_free_bytes(parent).map_err(DavError::Internal)?;
        if !large_put_admitted(free, length, reserve) {
            return Err(DavError::Quota);
        }
    }
    let staging = mutations::internal_dir(&root, ".uploads").map_err(DavError::Internal)?;
    let owner = mutations::quota_owner_id(user, &scope);
    let old_size = old.as_ref().and_then(|(retained, _, _)| retained.metadata().ok().map(|m| m.len())).unwrap_or(0);
    let growth = length.saturating_sub(old_size);
    let reservation = if growth == 0 && length < 1024 * 1024 && scope == "home" {
        None
    } else {
        mutations::check_quota_fast(&state.config, owner.as_deref(), &root, &scope, growth)
            .map_err(|e| if e.to_string().contains("quota") { DavError::Quota } else { DavError::Internal(e) })?
    };
    let temp = staging.join(format!("dav-{}", security::random_token(16)));
    let mut upload_guard = DavUploadGuard {
        config: state.config.clone(),
        path: temp.clone(),
        root: root.clone(),
        reservation,
        committed: 0,
    };
    let result = async {
        stream_exact(body, &temp, length).await.map_err(DavError::Internal)?;
        if auth::scope_write_root(&state.config, user, &scope).map_err(|_| DavError::Forbidden)? != root {
            return Err(DavError::Forbidden);
        };
        paths::user_path(&root, &files::rel(&target, &root).map_err(DavError::Internal)?)
            .map_err(|_| DavError::Forbidden)?;
        if let Some((retained, expected, stable_expected)) = &old {
            let current = fs::symlink_metadata(&target).map_err(DavError::from)?;
            let retained_now = retained.metadata().map_err(DavError::from)?;
            if identity(&current) != *expected || identity(&retained_now) != *expected {
                return Err(DavError::Precondition);
            }
            rename_exchange(&temp, &target).map_err(DavError::Internal)?;
            let displaced = fs::symlink_metadata(&temp).map_err(DavError::from)?;
            if stable_identity(&displaced) != *stable_expected {
                let _ = rename_exchange(&temp, &target);
                return Err(DavError::Precondition);
            }
            let _ = fs::remove_file(&temp);
        } else if let Err(e) = mutations::rename_noreplace(&temp, &target) {
            if mutations::is_exists_error(&e) {
                return Err(DavError::Precondition);
            }
            return Err(DavError::Internal(e));
        }
        upload_guard.committed = length as i64 - old_size as i64;
        mutations::cooperative_permissions(&target).map_err(DavError::Internal)?;
        if scope == "shared" {
            mutations::register_shared_owner(
                &state.config,
                &user.id,
                &files::rel(&target, &root).map_err(DavError::Internal)?,
            )
            .map_err(DavError::Internal)?
        }
        let meta = fs::symlink_metadata(&target).map_err(DavError::from)?;
        let mut r = empty(if old.is_some() { StatusCode::NO_CONTENT } else { StatusCode::CREATED });
        r.headers_mut().insert("etag", HeaderValue::from_str(&etag_meta(&meta)).unwrap());
        Ok(r)
    }
    .await;
    drop(upload_guard);
    result
}

async fn mkcol(state: &DavState, user: &SessionUser, uri: &Uri, body: Body) -> std::result::Result<Response, DavError> {
    let payload = to_bytes(body, MAX_XML).await.map_err(|_| DavError::Bad)?;
    let (root, target, scope) = resource(&state.config, user, uri.path())?;
    mutations::require_scope_write(&state.config, user, &scope).map_err(|_| DavError::Forbidden)?;
    if target == root {
        return Err(DavError::Bad);
    }
    if target.exists() {
        return Err(DavError::Status(StatusCode::METHOD_NOT_ALLOWED));
    }
    let parent = target.parent().filter(|p| p.is_dir()).ok_or(DavError::Status(StatusCode::CONFLICT))?;
    let _ = parent;
    if !payload.is_empty() && !valid_xml(&payload) {
        return Err(DavError::Bad);
    }
    fs::create_dir(&target).map_err(|_| DavError::Status(StatusCode::CONFLICT))?;
    mutations::cooperative_permissions(&target).map_err(DavError::Internal)?;
    if scope == "shared" {
        let relative = files::rel(&target, &root).map_err(DavError::Internal)?;
        if let Err(error) = mutations::register_shared_owner(&state.config, &user.id, &relative) {
            let _ = fs::remove_dir(&target);
            return Err(DavError::Internal(error));
        }
    }
    Ok(empty(StatusCode::CREATED))
}
async fn delete_resource(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
) -> std::result::Result<Response, DavError> {
    let (root, target, scope) = resource(&state.config, user, uri.path())?;
    mutations::require_scope_write(&state.config, user, &scope).map_err(|_| DavError::Forbidden)?;
    preconditions(state, headers, &target, true)?;
    if target == root {
        return Err(DavError::NotFound);
    }
    let meta = fs::symlink_metadata(&target).map_err(|_| DavError::NotFound)?;
    if meta.file_type().is_symlink() {
        return Err(DavError::NotFound);
    }
    if scope == "shared" {
        let relative = files::rel(&target, &root).map_err(DavError::Internal)?;
        mutations::require_shared_owner(&state.config, user, &scope, &relative, meta.is_dir())
            .map_err(|_| DavError::Forbidden)?;
        mutations::delete_shared_permanently(&state.config, user, &root, &target).map_err(DavError::Internal)?;
    } else {
        mutations::move_to_trash(&state.config, user, &scope, &root, &target).map_err(DavError::Internal)?;
    }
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
fn copy_snapshot(source: &Path) -> Result<Vec<(PathBuf, (u64, u64, u64, i64, i64, i64, i64, u32))>> {
    let base = source.parent().context("invalid-copy-source")?;
    let mut rows = Vec::new();
    let mut add = |path: &Path| -> Result<()> {
        let _rel = path.strip_prefix(base)?;
        let m = fs::symlink_metadata(path)?;
        if m.file_type().is_symlink() {
            bail!("symlink-copy-forbidden")
        };
        if !m.is_file() && !m.is_dir() {
            bail!("unsupported-copy-source")
        };
        rows.push((path.to_path_buf(), source_identity(&m)));
        Ok(())
    };
    add(source)?;
    if source.is_dir() {
        for e in walkdir::WalkDir::new(source).follow_links(false).min_depth(1) {
            let e = e?;
            add(e.path())?
        }
    }
    Ok(rows)
}
fn verify_copy_snapshot(rows: &[(PathBuf, (u64, u64, u64, i64, i64, i64, i64, u32))]) -> Result<()> {
    for (path, expected) in rows {
        let current = fs::symlink_metadata(path)?;
        if current.file_type().is_symlink() || source_identity(&current) != *expected {
            bail!("source-mutated")
        }
    }
    Ok(())
}
// The source-mutation check runs inside `copy_noreplace_verified`, immediately
// before the destination is published by the atomic no-replace rename. Wrapping
// the copy in a second staging directory here only added a mkdir/rename/rmdir
// round trip on the destination parent per COPY, which dominated the cost of
// copying a small file and undid the r147 single-file staging optimization.
fn staged_copy_verified(
    source: &Path,
    dest: &Path,
    snapshot: &[(PathBuf, (u64, u64, u64, i64, i64, i64, i64, u32))],
) -> Result<()> {
    mutations::copy_noreplace_verified(source, dest, &mut || verify_copy_snapshot(snapshot))
}
async fn copy_move(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
    moving: bool,
) -> std::result::Result<Response, DavError> {
    if headers.get("depth").and_then(|v| v.to_str().ok()).unwrap_or("infinity").to_ascii_lowercase() != "infinity" {
        return Err(DavError::Status(StatusCode::CONFLICT));
    }
    let (root, source, scope) = resource(&state.config, user, uri.path())?;
    let (droot, dest, dscope) = destination(&state.config, user, headers)?;
    if root != droot || scope != dscope {
        return Err(DavError::Status(StatusCode::CONFLICT));
    }
    mutations::require_scope_write(&state.config, user, &scope).map_err(|_| DavError::Forbidden)?;
    preconditions(state, headers, &source, true)?;
    preconditions(state, headers, &dest, true)?;
    let meta = fs::symlink_metadata(&source).map_err(|_| DavError::NotFound)?;
    if source == root
        || meta.file_type().is_symlink()
        || dest.exists()
        || !dest.parent().is_some_and(|p| p.is_dir())
        || (meta.is_dir() && dest.starts_with(&source))
    {
        return Err(DavError::Status(StatusCode::CONFLICT));
    }
    let source_rel = files::rel(&source, &root).map_err(DavError::Internal)?;
    let dest_rel = files::rel(&dest, &root).map_err(DavError::Internal)?;
    if scope == "shared" {
        mutations::require_shared_owner(&state.config, user, &scope, &source_rel, meta.is_dir())
            .map_err(|_| DavError::Forbidden)?;
    }
    if moving {
        let journal = mutations::prepare_mutation(&state.config, user, &scope, "move", &source_rel, &dest_rel, &root)
            .map_err(DavError::Internal)?;
        match mutations::rename_noreplace(&source, &dest) {
            Ok(()) => {}
            Err(e) if mutations::is_exists_error(&e) => {
                mutations::discard_mutation(&state.config, &journal);
                return Err(DavError::Precondition);
            }
            Err(e) => {
                mutations::discard_mutation(&state.config, &journal);
                return Err(DavError::Internal(e));
            }
        }
        if let Err(error) = mutations::finalize_mutation(&state.config, &journal) {
            if mutations::rename_noreplace(&dest, &source).is_ok() {
                mutations::discard_mutation(&state.config, &journal);
            }
            return Err(DavError::Internal(error));
        }
    } else {
        let snapshot = copy_snapshot(&source).map_err(|_| DavError::Status(StatusCode::CONFLICT))?;
        let size = tree_size(&source).map_err(DavError::Internal)?;
        let owner = mutations::quota_owner_id(user, &scope);
        let reservation = mutations::check_quota(&state.config, owner.as_deref(), &root, &scope, size)
            .map_err(|e| if e.to_string().contains("quota") { DavError::Quota } else { DavError::Internal(e) })?;
        let result = staged_copy_verified(&source, &dest, &snapshot);
        let committed = if result.is_ok() { size as i64 } else { 0 };
        mutations::release_quota_committed(&state.config, reservation.as_deref(), &root, committed);
        result.map_err(|e| {
            if mutations::is_exists_error(&e) { DavError::Precondition } else { DavError::Status(StatusCode::CONFLICT) }
        })?;
        if scope == "shared" {
            if let Err(error) = mutations::register_shared_copy_owners(&state.config, &user.id, &source_rel, &dest_rel)
            {
                if dest.is_dir() {
                    let _ = fs::remove_dir_all(&dest);
                } else {
                    let _ = fs::remove_file(&dest);
                }
                return Err(DavError::Internal(error));
            }
        }
    }
    mutations::cooperative_permissions(&dest).map_err(DavError::Internal)?;
    Ok(empty(StatusCode::CREATED))
}

fn posix_claim(token: &str, path: &Path) -> bool {
    if POSIX_LOCKS.lock().unwrap().contains_key(token) {
        return true;
    }
    let Ok(file) = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(path) else {
        return true;
    };
    let mut lock =
        libc::flock { l_type: libc::F_WRLCK as _, l_whence: libc::SEEK_SET as _, l_start: 0, l_len: 0, l_pid: 0 };
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_SETLK, &mut lock) };
    if rc != 0 {
        let e = io::Error::last_os_error();
        return !matches!(e.raw_os_error(), Some(libc::EAGAIN | libc::EACCES));
    }
    POSIX_LOCKS.lock().unwrap().insert(token.to_owned(), file);
    true
}
fn posix_release(token: &str) {
    if let Some(file) = POSIX_LOCKS.lock().unwrap().remove(token) {
        let mut lock =
            libc::flock { l_type: libc::F_UNLCK as _, l_whence: libc::SEEK_SET as _, l_start: 0, l_len: 0, l_pid: 0 };
        unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_SETLK, &mut lock) };
    }
}
async fn lock_resource(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
    uri: &Uri,
    body: Body,
) -> std::result::Result<Response, DavError> {
    let payload = to_bytes(body, MAX_XML).await.map_err(|_| DavError::Bad)?;
    if !valid_xml(&payload) {
        return Err(DavError::Bad);
    }
    let (root, target, scope) = resource(&state.config, user, uri.path())?;
    mutations::require_scope_write(&state.config, user, &scope).map_err(|_| DavError::Forbidden)?;
    if fs::symlink_metadata(&target).ok().is_some_and(|m| m.file_type().is_symlink()) {
        return Err(DavError::Bad);
    }
    let mut created = false;
    if !target.exists() {
        if target == root || !target.parent().is_some_and(|p| p.is_dir()) {
            return Err(DavError::Bad);
        }
        OpenOptions::new().write(true).create_new(true).mode(0o660).open(&target).map_err(DavError::from)?;
        created = true
    }
    let supplied = lock_token(headers);
    if !supplied.is_empty() && !valid_token(&supplied) {
        if created {
            let _ = fs::remove_file(&target);
        }
        return Err(DavError::Bad);
    }
    let mut conn = db::open(&state.config.db).map_err(DavError::Internal)?;
    let tx = conn.transaction().map_err(|e| DavError::Internal(e.into()))?;
    let timestamp = now();
    tx.execute("DELETE FROM dav_locks WHERE expires<=?", params![timestamp])
        .map_err(|e| DavError::Internal(e.into()))?;
    let existing = tx
        .query_row(
            "SELECT token,owner_id FROM dav_locks WHERE path=?",
            params![target.to_string_lossy().to_string()],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(|e| DavError::Internal(e.into()))?;
    let token = if let Some((token, owner)) = existing {
        if owner != user.id || supplied != token {
            if created {
                let _ = fs::remove_file(&target);
            }
            return Err(DavError::Locked);
        }
        tx.execute(
            "UPDATE dav_locks SET expires=?,etag=? WHERE token=?",
            params![timestamp + state.lock_ttl, etag(&target).map_err(DavError::Internal)?, token],
        )
        .map_err(|e| DavError::Internal(e.into()))?;
        token
    } else {
        if !supplied.is_empty() {
            if created {
                let _ = fs::remove_file(&target);
            }
            return Err(DavError::Locked);
        }
        let token = security::random_token(32);
        if !posix_claim(&token, &target) {
            if created {
                let _ = fs::remove_file(&target);
            }
            return Err(DavError::Locked);
        }
        tx.execute(
            "INSERT INTO dav_locks(token,owner_id,path,etag,expires,created) VALUES(?,?,?,?,?,?)",
            params![
                token,
                user.id,
                target.to_string_lossy().to_string(),
                etag(&target).map_err(DavError::Internal)?,
                timestamp + state.lock_ttl,
                timestamp
            ],
        )
        .map_err(|e| DavError::Internal(e.into()))?;
        token
    };
    tx.commit().map_err(|e| DavError::Internal(e.into()))?;
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><D:prop xmlns:D=\"DAV:\"><D:lockdiscovery><D:activelock><D:locktoken><D:href>opaquelocktoken:{token}</D:href></D:locktoken></D:activelock></D:lockdiscovery></D:prop>"
    );
    let mut r = response(if created { StatusCode::CREATED } else { StatusCode::OK }, xml);
    r.headers_mut().insert("lock-token", HeaderValue::from_str(&format!("<opaquelocktoken:{token}>")).unwrap());
    r.headers_mut().insert("content-type", HeaderValue::from_static("application/xml; charset=utf-8"));
    Ok(r)
}
fn unlock_resource(
    state: &DavState,
    user: &SessionUser,
    headers: &HeaderMap,
) -> std::result::Result<Response, DavError> {
    let token = lock_token(headers);
    if !valid_token(&token) {
        return Err(DavError::Bad);
    }
    let conn = db::open(&state.config.db).map_err(DavError::Internal)?;
    let owner = conn
        .query_row("SELECT owner_id FROM dav_locks WHERE token=?", params![token], |r| r.get::<_, String>(0))
        .optional()
        .map_err(|e| DavError::Internal(e.into()))?;
    if owner.as_deref() != Some(&user.id) {
        return Err(DavError::Status(StatusCode::CONFLICT));
    }
    conn.execute("DELETE FROM dav_locks WHERE token=?", params![token]).map_err(|e| DavError::Internal(e.into()))?;
    posix_release(&token);
    Ok(empty(StatusCode::NO_CONTENT))
}

async fn handler(
    State(state): State<DavState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let writing = matches!(method, Method::PUT | Method::DELETE)
        || matches!(method.as_str(), "MKCOL" | "MOVE" | "COPY" | "LOCK" | "UNLOCK");
    if writing && lifecycle::require_writable(&state.config).is_err() {
        return empty(StatusCode::SERVICE_UNAVAILABLE);
    }
    let snapshot_fast = matches!(method, Method::GET | Method::HEAD);
    let user = match authenticate(&state, peer, &headers, snapshot_fast) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let result = match method {
        Method::OPTIONS => {
            if uri.path().starts_with(DAV_PREFIX) {
                if resource(&state.config, &user, uri.path()).is_err() {
                    return empty(StatusCode::NOT_FOUND);
                }
            }
            let mut r = empty(StatusCode::OK);
            r.headers_mut().insert("dav", HeaderValue::from_static("1,2"));
            r.headers_mut().insert("ms-author-via", HeaderValue::from_static("DAV"));
            r.headers_mut().insert(
                "allow",
                HeaderValue::from_static("OPTIONS, PROPFIND, GET, HEAD, PUT, MKCOL, DELETE, MOVE, COPY, LOCK, UNLOCK"),
            );
            return r;
        }
        m if m.as_str() == "PROPFIND" => propfind(&state, &user, &headers, &uri, body).await,
        Method::GET => get_file(&state, &user, &headers, &uri, false).await,
        Method::HEAD => get_file(&state, &user, &headers, &uri, true).await,
        Method::PUT => put_file(&state, &user, &headers, &uri, body).await,
        m if m.as_str() == "MKCOL" => mkcol(&state, &user, &uri, body).await,
        Method::DELETE => delete_resource(&state, &user, &headers, &uri).await,
        m if m.as_str() == "MOVE" => copy_move(&state, &user, &headers, &uri, true).await,
        m if m.as_str() == "COPY" => copy_move(&state, &user, &headers, &uri, false).await,
        m if m.as_str() == "LOCK" => lock_resource(&state, &user, &headers, &uri, body).await,
        m if m.as_str() == "UNLOCK" => unlock_resource(&state, &user, &headers),
        _ => Err(DavError::Status(StatusCode::METHOD_NOT_ALLOWED)),
    };
    result.unwrap_or_else(map_error)
}

pub async fn run() -> Result<()> {
    let config = Arc::new(Config::load()?);
    db::ensure_current_schema(&config)?;
    let trusted = std::env::var("NAS_DAV_TRUSTED_PROXIES")
        .unwrap_or_else(|_| "127.0.0.1/32,::1/128".into())
        .split(',')
        .filter_map(|s| s.trim().parse::<IpNet>().ok())
        .collect::<Vec<_>>();
    if trusted.is_empty() {
        bail!("dav-trusted-proxies-required")
    };
    let state = DavState {
        config,
        trusted: Arc::new(trusted),
        max_body: std::env::var("NAS_DAV_MAX_BODY").ok().and_then(|v| v.parse().ok()).unwrap_or(1024 * 1024 * 1024),
        lock_ttl: std::env::var("NAS_DAV_LOCK_TTL")
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(600)
            .clamp(60, 3600),
        auth_ttl: std::env::var("NAS_DAV_AUTH_TTL")
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(120)
            .clamp(5, 600),
    };
    let host = std::env::var("NAS_DAV_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port = std::env::var("NAS_DAV_PORT").ok().and_then(|v| v.parse::<u16>().ok()).unwrap_or(8081);
    let app = Router::new().route("/dav/", any(handler)).route("/dav/{*path}", any(handler)).with_state(state);
    let listener =
        axum::serve::ListenerExt::tap_io(tokio::net::TcpListener::bind(format!("{host}:{port}")).await?, |tcp| {
            let _ = tcp.set_nodelay(true);
        });
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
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
    fn large_put_slot_is_nonblocking_and_keeps_one_gib_boundary() {
        let held = LARGE_PUT_SLOT.clone().try_acquire_owned().expect("test slot must start free");
        assert!(
            try_large_put_slot(1024 * 1024 * 1024).unwrap().is_none(),
            "exactly 1 GiB must bypass the large PUT slot"
        );
        assert!(
            matches!(try_large_put_slot(1024*1024*1024+1),Err(DavError::Status(s)) if s==StatusCode::SERVICE_UNAVAILABLE),
            "busy >1 GiB PUT must fail fast with 503"
        );
        drop(held);
        let acquired = try_large_put_slot(1024 * 1024 * 1024 + 1).unwrap();
        assert!(acquired.is_some());
    }
    #[test]
    fn response_keeps_http_connection_reusable() {
        let r = empty(StatusCode::OK);
        assert!(!r.headers().contains_key("connection"));
    }

    #[test]
    fn fast_quota_admission_stops_at_the_headroom_band() {
        let t = tempfile::tempdir().unwrap();
        let c = test_config(t.path());
        db::initialize(&c).unwrap();
        let u = test_user("00000000-0000-4000-8000-000000000131", "fastquota");
        let home = c.root.join("homes").join(&u.id);
        fs::create_dir_all(&home).unwrap();
        // Quota comfortably larger than the headroom band: a small write is
        // admitted with no reservation row, so concurrent writers do not
        // serialize behind one WAL commit.
        let generous = 4 * 1024 * 1024 * 1024u64;
        let conn = db::open(&c.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,'x',?,'active',1)",params![u.id,u.username,u.role,generous as i64]).unwrap();
        drop(conn);
        files::invalidate_enforcement_usage(&home);
        let initial = mutations::check_quota_fast(&c, Some(&u.id), &home, "home", 64 * 1024).unwrap();
        assert!(initial.is_some(), "all direct writes require a durable reservation regardless of headroom");
        let conn = db::open_readonly(&c.db).unwrap();
        let bytes: i64 = conn
            .query_row("SELECT bytes FROM quota_reservations WHERE id=?", params![initial.as_deref()], |row| row.get(0))
            .unwrap();
        assert_eq!(bytes, 64 * 1024);
        drop(conn);
        mutations::release_quota(&c, initial.as_deref());
        // Same write once the quota leaves less than the headroom band must fall
        // back to the exact reserving path.
        let tight = 16 * 1024 * 1024u64;
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE users SET quota_bytes=? WHERE id=?", params![tight as i64, u.id]).unwrap();
        drop(conn);
        files::invalidate_enforcement_usage(&home);
        let reservation = mutations::check_quota_fast(&c, Some(&u.id), &home, "home", 64 * 1024).unwrap();
        assert!(reservation.is_some(), "inside the headroom band the reservation must still be taken");
        mutations::release_quota(&c, reservation.as_deref());
        // A write larger than the quota is refused on the fast entry point too.
        files::invalidate_enforcement_usage(&home);
        assert!(
            mutations::check_quota_fast(&c, Some(&u.id), &home, "home", tight + 1).is_err(),
            "an oversized write must be refused"
        );
    }

    #[test]
    fn fast_quota_admission_refuses_inactive_accounts() {
        let t = tempfile::tempdir().unwrap();
        let c = test_config(t.path());
        db::initialize(&c).unwrap();
        let u = test_user("00000000-0000-4000-8000-000000000132", "fastquotaoff");
        let home = c.root.join("homes").join(&u.id);
        fs::create_dir_all(&home).unwrap();
        let conn = db::open(&c.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,'x',?,'disabled',1)",params![u.id,u.username,u.role,(4*1024*1024*1024u64) as i64]).unwrap();
        drop(conn);
        files::invalidate_enforcement_usage(&home);
        assert!(
            mutations::check_quota_fast(&c, Some(&u.id), &home, "home", 64 * 1024).is_err(),
            "a disabled account must not be admitted"
        );
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn propfind_singleflight_coalesces_only_overlapping_requests() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        let calls = Arc::new(AtomicUsize::new(0));
        let key = (PathBuf::from("/tmp/propfind-flight-test"), "home".to_owned(), 1, Bytes::new());
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let calls = calls.clone();
            let key = key.clone();
            tasks.push(tokio::spawn(async move {
                propfind_singleflight(key, move || {
                    calls.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                    Ok(Bytes::from_static(b"shared"))
                })
                .await
                .unwrap()
            }));
        }
        for task in tasks {
            assert_eq!(task.await.unwrap(), Bytes::from_static(b"shared"));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(!PROPFIND_FLIGHTS.contains_key(&key));
        let calls2 = calls.clone();
        let second = propfind_singleflight(key.clone(), move || {
            calls2.fetch_add(1, Ordering::SeqCst);
            Ok(Bytes::from_static(b"fresh"))
        })
        .await
        .unwrap();
        assert_eq!(second, Bytes::from_static(b"fresh"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(!PROPFIND_FLIGHTS.contains_key(&key));
    }
    #[test]
    fn dav_user_snapshot_reads_feature_from_readonly_connection() {
        let _guard = AUTH_TEST_LOCK.lock().unwrap();
        let t = tempfile::tempdir().unwrap();
        let c = test_config(t.path());
        db::initialize(&c).unwrap();
        let u = test_user("00000000-0000-4000-8000-000000000125", "davbench");
        let conn = db::open(&c.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,'x',0,'active',1)",params![u.id,u.username,u.role]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='webdav'", []).unwrap();
        drop(conn);
        let ro = db::open_readonly(&c.db).unwrap();
        let (loaded, enabled) = load_dav_user(&ro, "davbench").unwrap().unwrap();
        assert!(enabled);
        assert_eq!(loaded.user.id, u.id);
        assert_eq!(loaded.user.username, u.username);
        assert_eq!(loaded.user.role, u.role);
        assert_eq!(loaded.user.state, "active");
        assert!(!loaded.user.must_change_password);
        assert!(!loaded.user.guest);
        assert_eq!(loaded.user.quota_bytes, 0);
        assert_eq!(loaded.user.session_epoch, 0);
        assert_eq!(loaded.user.created, 0);
        assert_eq!(loaded.user.password_changed, 0);
        assert!(!loaded.user.privacy_mode);
        assert!(
            loaded.user.display_name.is_empty()
                && loaded.user.email.is_empty()
                && loaded.user.timezone.is_empty()
                && loaded.user.locale.is_empty()
        );
        drop(ro);
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=0 WHERE name='webdav'", []).unwrap();
        drop(conn);
        let ro = db::open_readonly(&c.db).unwrap();
        let (_, enabled) = load_dav_user(&ro, "davbench").unwrap().unwrap();
        assert!(!enabled);
    }
    #[test]
    fn propfind_cache_rejects_nested_directories() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        fs::write(root.join("a.txt"), b"a").unwrap();
        let mut flat_builder = crate::webdav_propfind_cache::begin(root, 1).unwrap();
        let flat = propfind_document(root, root, "home", 1, Some(&mut flat_builder)).unwrap();
        assert!(flat.1);
        fs::create_dir(root.join("child")).unwrap();
        let mut nested_builder = crate::webdav_propfind_cache::begin(root, 1).unwrap();
        let nested = propfind_document(root, root, "home", 1, Some(&mut nested_builder)).unwrap();
        assert!(!nested.1);
    }
    #[test]
    fn propfind_cache_rejects_hardlinks() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        fs::write(root.join("a.txt"), b"a").unwrap();
        fs::hard_link(root.join("a.txt"), root.join("b.txt")).unwrap();
        let mut builder = crate::webdav_propfind_cache::begin(root, 1).unwrap();
        let result = propfind_document(root, root, "home", 1, Some(&mut builder)).unwrap();
        assert!(!result.1);
    }
    #[test]
    fn auth_db_fingerprint_stable_across_readonly_query() {
        let _guard = AUTH_TEST_LOCK.lock().unwrap();
        let t = tempfile::tempdir().unwrap();
        let c = test_config(t.path());
        db::initialize(&c).unwrap();
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='webdav'", []).unwrap();
        drop(conn);
        let before = auth_db_fingerprint(&c.db).unwrap();
        let conn = db::open_readonly(&c.db).unwrap();
        let _: i64 = conn.query_row("SELECT enabled FROM feature_flags WHERE name='webdav'", [], |r| r.get(0)).unwrap();
        drop(conn);
        let after = auth_db_fingerprint(&c.db).unwrap();
        assert_eq!(
            before, after,
            "read-only SQLite access must not invalidate the auth database generation fingerprint"
        );
    }
    #[test]
    fn auth_db_fingerprint_changes_with_wal_commit() {
        let _guard = AUTH_TEST_LOCK.lock().unwrap();
        AUTH_CACHE.clear();
        let t = tempfile::tempdir().unwrap();
        let c = test_config(t.path());
        db::initialize(&c).unwrap();
        let before = auth_db_fingerprint(&c.db).unwrap();
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='webdav'", []).unwrap();
        drop(conn);
        let after = auth_db_fingerprint(&c.db).unwrap();
        assert_ne!(before, after, "a committed WAL write must invalidate the auth snapshot fingerprint");
    }
    #[test]
    fn dav_auth_snapshot_hot_hit_skips_sql_but_db_change_rechecks_state() {
        let _guard = AUTH_TEST_LOCK.lock().unwrap();
        AUTH_CACHE.clear();
        DAV_USER_LOADS.store(0, std::sync::atomic::Ordering::SeqCst);
        let t = tempfile::tempdir().unwrap();
        let c = test_config(t.path());
        db::initialize(&c).unwrap();
        let u = test_user("00000000-0000-4000-8000-000000000128", "snapshotbench");
        let verifier = security::password_hash("snapshot-pass");
        let conn = db::open(&c.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,?,0,'active',1)",params![u.id,u.username,u.role,verifier]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='webdav'", []).unwrap();
        drop(conn);
        let state = DavState {
            config: Arc::new(c.clone()),
            trusted: Arc::new(vec!["127.0.0.1/32".parse::<IpNet>().unwrap()]),
            max_body: 1024 * 1024,
            lock_ttl: 600,
            auth_ttl: 120,
        };
        let peer = "127.0.0.1:12345".parse::<SocketAddr>().unwrap();
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        h.insert(
            "authorization",
            HeaderValue::from_str(&format!("Basic {}", B64.encode("snapshotbench:snapshot-pass"))).unwrap(),
        );
        assert_eq!(authenticate(&state, peer, &h, true).unwrap().id, u.id);
        let first = DAV_USER_LOADS.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(first, 1);
        // A first password verification now commits the durable security budget.
        // Revalidate user state after that write before trusting a new snapshot.
        assert_eq!(authenticate(&state, peer, &h, true).unwrap().id, u.id);
        let warmed = DAV_USER_LOADS.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(warmed, first + 1, "a budget write must not be mistaken for an unchanged authentication database");
        assert_eq!(authenticate(&state, peer, &h, true).unwrap().id, u.id);
        assert_eq!(
            DAV_USER_LOADS.load(std::sync::atomic::Ordering::SeqCst),
            warmed,
            "unchanged DB fingerprint after revalidation must bypass SQLite"
        );
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE users SET state='disabled' WHERE id=?", params![u.id]).unwrap();
        drop(conn);
        assert!(matches!(authenticate(&state,peer,&h,true),Err(ref r)if r.status()==StatusCode::UNAUTHORIZED));
        assert!(
            DAV_USER_LOADS.load(std::sync::atomic::Ordering::SeqCst) > warmed,
            "DB generation change must force a fresh user-state SQL read"
        );
        AUTH_CACHE.clear();
    }
    #[test]
    fn dav_auth_snapshot_db_change_rechecks_webdav_feature() {
        let _guard = AUTH_TEST_LOCK.lock().unwrap();
        AUTH_CACHE.clear();
        let t = tempfile::tempdir().unwrap();
        let c = test_config(t.path());
        db::initialize(&c).unwrap();
        let u = test_user("00000000-0000-4000-8000-000000000129", "featurebench");
        let verifier = security::password_hash("feature-pass");
        let conn = db::open(&c.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,?,0,'active',1)",params![u.id,u.username,u.role,verifier]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='webdav'", []).unwrap();
        drop(conn);
        let state = DavState {
            config: Arc::new(c.clone()),
            trusted: Arc::new(vec!["127.0.0.1/32".parse::<IpNet>().unwrap()]),
            max_body: 1024 * 1024,
            lock_ttl: 600,
            auth_ttl: 120,
        };
        let peer = "127.0.0.1:12345".parse::<SocketAddr>().unwrap();
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        h.insert(
            "authorization",
            HeaderValue::from_str(&format!("Basic {}", B64.encode("featurebench:feature-pass"))).unwrap(),
        );
        assert_eq!(authenticate(&state, peer, &h, true).unwrap().id, u.id);
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=0 WHERE name='webdav'", []).unwrap();
        drop(conn);
        assert!(matches!(authenticate(&state,peer,&h,true),Err(ref r)if r.status()==StatusCode::UNAUTHORIZED));
        AUTH_CACHE.clear();
    }
    #[test]
    fn dav_auth_snapshot_disabled_path_keeps_sql_projection() {
        let _guard = AUTH_TEST_LOCK.lock().unwrap();
        AUTH_CACHE.clear();
        DAV_USER_LOADS.store(0, std::sync::atomic::Ordering::SeqCst);
        let t = tempfile::tempdir().unwrap();
        let c = test_config(t.path());
        db::initialize(&c).unwrap();
        let u = test_user("00000000-0000-4000-8000-000000000130", "nosnapshotbench");
        let verifier = security::password_hash("nosnapshot-pass");
        let conn = db::open(&c.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,?,0,'active',1)",params![u.id,u.username,u.role,verifier]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='webdav'", []).unwrap();
        drop(conn);
        let state = DavState {
            config: Arc::new(c.clone()),
            trusted: Arc::new(vec!["127.0.0.1/32".parse::<IpNet>().unwrap()]),
            max_body: 1024 * 1024,
            lock_ttl: 600,
            auth_ttl: 120,
        };
        let peer = "127.0.0.1:12345".parse::<SocketAddr>().unwrap();
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        h.insert(
            "authorization",
            HeaderValue::from_str(&format!("Basic {}", B64.encode("nosnapshotbench:nosnapshot-pass"))).unwrap(),
        );
        assert_eq!(authenticate(&state, peer, &h, false).unwrap().id, u.id);
        let first = DAV_USER_LOADS.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(first, 1);
        assert_eq!(authenticate(&state, peer, &h, false).unwrap().id, u.id);
        assert_eq!(
            DAV_USER_LOADS.load(std::sync::atomic::Ordering::SeqCst),
            first + 1,
            "snapshot-disabled methods must retain the per-request SQL user/feature projection"
        );
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE users SET state='disabled' WHERE id=?", params![u.id]).unwrap();
        drop(conn);
        assert!(matches!(authenticate(&state,peer,&h,false),Err(ref r)if r.status()==StatusCode::UNAUTHORIZED));
        AUTH_CACHE.clear();
    }
    #[test]
    fn dav_auth_cache_rejects_changed_password_verifier_immediately() {
        let _guard = AUTH_TEST_LOCK.lock().unwrap();
        AUTH_CACHE.clear();
        let t = tempfile::tempdir().unwrap();
        let c = test_config(t.path());
        db::initialize(&c).unwrap();
        let u = test_user("00000000-0000-4000-8000-000000000127", "cachebench");
        let first = security::password_hash("first-pass");
        let second = security::password_hash("second-pass");
        let conn = db::open(&c.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,?,0,'active',1)",params![u.id,u.username,u.role,first]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='webdav'", []).unwrap();
        drop(conn);
        let state = DavState {
            config: Arc::new(c.clone()),
            trusted: Arc::new(vec!["127.0.0.1/32".parse::<IpNet>().unwrap()]),
            max_body: 1024 * 1024,
            lock_ttl: 600,
            auth_ttl: 120,
        };
        let peer = "127.0.0.1:12345".parse::<SocketAddr>().unwrap();
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        h.insert(
            "authorization",
            HeaderValue::from_str(&format!("Basic {}", B64.encode("cachebench:first-pass"))).unwrap(),
        );
        assert_eq!(authenticate(&state, peer, &h, true).unwrap().id, u.id);
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE users SET password_verifier=? WHERE id=?", params![second, u.id]).unwrap();
        drop(conn);
        assert!(
            matches!(authenticate(&state,peer,&h,true),Err(ref r) if r.status()==StatusCode::UNAUTHORIZED),
            "a password change must invalidate the old credential even before cache expiry"
        );
        AUTH_CACHE.clear();
        assert!(matches!(authenticate(&state,peer,&h,true),Err(ref r) if r.status()==StatusCode::UNAUTHORIZED));
        let mut h2 = HeaderMap::new();
        h2.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        h2.insert(
            "authorization",
            HeaderValue::from_str(&format!("Basic {}", B64.encode("cachebench:second-pass"))).unwrap(),
        );
        assert_eq!(authenticate(&state, peer, &h2, true).unwrap().id, u.id);
        AUTH_CACHE.clear();
    }
    #[test]
    fn dav_scope_root_home_shared_require_a_current_principal() {
        let t = tempfile::tempdir().unwrap();
        let c = test_config(t.path());
        let u = test_user("00000000-0000-4000-8000-000000000126", "scopebench");
        assert!(dav_scope_root(&c, &u, "shared").is_err());
        db::initialize(&c).unwrap();
        let conn = db::open(&c.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,'x',0,'active',1)",params![u.id,u.username,u.role]).unwrap();
        assert_eq!(dav_scope_root(&c, &u, "home").unwrap(), c.root.join("homes").join(&u.id));
        assert_eq!(dav_scope_root(&c, &u, "shared").unwrap(), c.root.join("shared"));
        conn.execute("UPDATE users SET state='disabled' WHERE id=?", params![u.id]).unwrap();
        assert!(dav_scope_root(&c, &u, "home").is_err());
        assert!(dav_scope_root(&c, &u, "shared").is_err());
    }
    #[test]
    fn dav_team_scope_preserves_owner_grant_and_denial() {
        let t = tempfile::tempdir().unwrap();
        let c = test_config(t.path());
        db::initialize(&c).unwrap();
        let owner = test_user("00000000-0000-4000-8000-0000000001a1", "team-owner");
        let granted = test_user("00000000-0000-4000-8000-0000000001b2", "team-granted");
        let denied = test_user("00000000-0000-4000-8000-0000000001c3", "team-denied");
        let folder = "12345678-1234-1234-1234-123456789126";
        let conn = db::open(&c.db).unwrap();
        for u in [&owner, &granted, &denied] {
            conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,'x',0,'active',1)",params![u.id,u.username,u.role]).unwrap();
        }
        conn.execute(
            "INSERT INTO team_folders(id,name,storage,created,created_by) VALUES(?,?,?,?,?)",
            params![folder, "Scope Bench", "scope-bench", 1, owner.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES(?,'user',?,'read',1)",
            params![folder, granted.id],
        )
        .unwrap();
        drop(conn);
        let scope = format!("team:{folder}");
        let expected = c.root.join("teams/scope-bench");
        assert_eq!(dav_scope_root(&c, &owner, &scope).unwrap(), expected);
        assert_eq!(dav_scope_root(&c, &granted, &scope).unwrap(), expected);
        assert!(dav_scope_root(&c, &denied, &scope).is_err());
    }
    #[test]
    fn href_root_is_canonical_for_windows_webclient() {
        let root = Path::new("/tmp/dav-root");
        assert_eq!(href("shared", root, root), "/dav/shared/");
        assert_eq!(href("home", root, &root.join("한글 file.txt")), "/dav/home/%ED%95%9C%EA%B8%80%20file.txt");
        assert_eq!(
            href("team:12345678-1234-1234-1234-123456789abc", root, root),
            "/dav/team/12345678-1234-1234-1234-123456789abc/"
        );
    }
    #[test]
    fn fast_href_matches_legacy_for_all_scopes() {
        let root = Path::new("/tmp/dav-root");
        let path = root.join("한글 a&b.txt");
        for scope in ["home", "shared", "team:12345678-1234-1234-1234-123456789abc"] {
            let mut fast = String::new();
            push_href(&mut fast, scope, root, &path);
            assert_eq!(fast, href(scope, root, &path))
        }
    }
    #[test]
    fn fast_propfind_row_matches_legacy_bytes() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        for name in ["plain.txt", "a b&<>\"#?.txt", "한글 file.txt", "percent%name.txt"] {
            let path = root.join(name);
            fs::write(&path, b"x").unwrap();
            let m = fs::symlink_metadata(&path).unwrap();
            let h = href("home", root, &path);
            let rt = if m.is_dir() { "<D:collection/>" } else { "" };
            let len = if m.is_dir() { 0 } else { m.len() };
            let legacy = format!(
                "<D:response><D:href>{}</D:href><D:propstat><D:prop><D:resourcetype>{rt}</D:resourcetype><D:getcontentlength>{len}</D:getcontentlength><D:getetag>{}</D:getetag></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
                xml_escape(&h),
                xml_escape(&etag_meta(&m))
            );
            let mut fast = String::new();
            push_propfind_response(&mut fast, "home", root, &path, &m);
            assert_eq!(fast, legacy)
        }
    }
    #[test]
    fn etag_condition_lists_follow_strong_and_weak_rules() {
        let current = "\"abc\"";
        assert!(strong_etag_matches("\"other\", \"abc\"", current));
        assert!(strong_etag_matches("*", current));
        assert!(!strong_etag_matches("W/\"abc\"", current));
        assert!(weak_etag_matches("W/\"abc\"", current));
        assert!(weak_etag_matches("\"other\", W/\"abc\"", current));
        assert!(!weak_etag_matches("\"other\"", current));
    }
    #[test]
    fn direct_range_honors_strong_if_range_and_ignores_multi_range() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("r.bin");
        fs::write(&path, b"0123456789").unwrap();
        let m = fs::metadata(&path).unwrap();
        let mut h = HeaderMap::new();
        h.insert("range", HeaderValue::from_static("bytes=2-5"));
        assert_eq!(direct_range(&h, 10, &m, "\"abc\"").unwrap(), Some((2, 5)));
        h.insert("if-range", HeaderValue::from_static("\"other\""));
        assert_eq!(direct_range(&h, 10, &m, "\"abc\"").unwrap(), None);
        h.insert("if-range", HeaderValue::from_static("\"abc\""));
        assert_eq!(direct_range(&h, 10, &m, "\"abc\"").unwrap(), Some((2, 5)));
        h.insert("range", HeaderValue::from_static("bytes=0-1,4-5"));
        assert_eq!(direct_range(&h, 10, &m, "\"abc\"").unwrap(), None);
    }
    #[test]
    fn stable_read_file_rejects_symlink_targets() {
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("real.bin");
        let link = t.path().join("link.bin");
        fs::write(&real, b"x").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let expected = fs::metadata(&real).unwrap();
        assert!(stable_read_file(&link, &expected).is_err());
    }
    #[test]
    fn if_range_http_date_is_conservative_at_subsecond_precision() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("date.bin");
        fs::write(&path, b"date").unwrap();
        let m = fs::metadata(&path).unwrap();
        let modified = chrono::DateTime::<chrono::Utc>::from(m.modified().unwrap());
        let future = modified + chrono::Duration::seconds(2);
        let past = modified - chrono::Duration::seconds(2);
        assert!(if_range_matches(&future.format("%a, %d %b %Y %H:%M:%S GMT").to_string(), &m, "\"abc\""));
        assert!(!if_range_matches(&past.format("%a, %d %b %Y %H:%M:%S GMT").to_string(), &m, "\"abc\""));
        assert!(!if_range_matches("W/\"abc\"", &m, "\"abc\""));
    }
    #[test]
    fn destination_authority_normalizes_default_https_port() {
        assert_eq!(normalized_authority("shnas.cloud", "https"), Some(("shnas.cloud".into(), 443)));
        assert_eq!(normalized_authority("SHNAS.CLOUD:443", "https"), Some(("shnas.cloud".into(), 443)));
        assert_ne!(normalized_authority("shnas.cloud:8443", "https"), normalized_authority("shnas.cloud", "https"));
    }
    fn test_config(root: &Path) -> Config {
        Config {
            root: root.to_path_buf(),
            db: root.join(".shnas.db"),
            static_root: root.join("web"),
            host: "127.0.0.1".parse::<IpAddr>().unwrap(),
            port: 0,
            secret: Arc::new(b"webdav-test-secret".to_vec()),
            session_ttl: 3600,
            device_ttl: 86400,
            max_upload: 1024 * 1024,
            default_quota_admin: 0,
            default_quota_user: 0,
            total_quota_bytes: 0,
            trusted_proxies: Arc::new(Vec::new()),
            bootstrap_token: Arc::new(String::new()),
            totp_keyring: Arc::new(String::new()),
            totp_active_version: 1,
            password_max_age: 0,
            trash_ttl_days: 30,
            version_keep: 10,
            version_ttl_days: 90,
            shared_ttl_max: 86400,
            shared_ttl_default: 1800,
            upload_publish_attempts: 64,
            upload_public_base: Arc::new(String::new()),
            share_unlock_ttl: 1800,
            share_rate_limit: 5,
            share_failed_max_keys: 10000,
            oidc: None,
            ldap: None,
        }
    }
    fn test_user(id: &str, name: &str) -> SessionUser {
        SessionUser {
            id: id.into(),
            username: name.into(),
            role: "user".into(),
            state: "active".into(),
            quota_bytes: 0,
            must_change_password: false,
            session_epoch: 0,
            guest: false,
            created: 1,
            password_changed: 1,
            privacy_mode: false,
            display_name: String::new(),
            email: String::new(),
            timezone: String::new(),
            locale: String::new(),
            csrf: String::new(),
            sid: String::new(),
            restricted: false,
            device_id: String::new(),
        }
    }
    #[tokio::test]
    async fn shared_directory_move_copy_tracks_recursive_owner_and_blocks_other_user() {
        let t = tempfile::tempdir().unwrap();
        let c = test_config(t.path());
        fs::create_dir_all(c.root.join("shared/batchB")).unwrap();
        fs::write(c.root.join("shared/batchB/a.txt"), b"alpha").unwrap();
        fs::write(c.root.join("shared/batchB/b.txt"), b"beta").unwrap();
        db::initialize(&c).unwrap();
        let owner = test_user("00000000-0000-4000-8000-0000000000a1", "owner");
        let other = test_user("00000000-0000-4000-8000-0000000000b2", "other");
        let conn = db::open(&c.db).unwrap();
        for u in [&owner, &other] {
            conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,'x',0,'active',1)",params![u.id,u.username,u.role]).unwrap();
        }
        drop(conn);
        for p in ["batchB", "batchB/a.txt", "batchB/b.txt"] {
            mutations::register_shared_owner(&c, &owner.id, p).unwrap()
        }
        let state = DavState {
            config: Arc::new(c.clone()),
            trusted: Arc::new(Vec::new()),
            max_body: 1024 * 1024,
            lock_ttl: 600,
            auth_ttl: 120,
        };
        let mut h = HeaderMap::new();
        h.insert("destination", HeaderValue::from_static("/dav/shared/batchD"));
        copy_move(&state, &owner, &h, &"/dav/shared/batchB".parse::<Uri>().unwrap(), true).await.unwrap();
        assert_eq!(fs::read(c.root.join("shared/batchD/a.txt")).unwrap(), b"alpha");
        assert!(!c.root.join("shared/batchB").exists());
        let conn = db::open(&c.db).unwrap();
        let moved = conn
            .prepare("SELECT path,owner_id FROM shared_path_owners WHERE path LIKE 'batchD%' ORDER BY path")
            .unwrap()
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(moved.len(), 3);
        assert!(moved.iter().all(|(_, id)| id == &owner.id));
        assert_eq!(
            conn.query_row("SELECT count(*) FROM shared_path_owners WHERE path LIKE 'batchB%'", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        drop(conn);
        let mut copy_headers = HeaderMap::new();
        copy_headers.insert("destination", HeaderValue::from_static("https://shnas.cloud:443/dav/shared/batchC"));
        copy_headers.insert("host", HeaderValue::from_static("SHNAS.CLOUD"));
        copy_move(&state, &owner, &copy_headers, &"/dav/shared/batchD".parse::<Uri>().unwrap(), false).await.unwrap();
        assert_eq!(fs::read(c.root.join("shared/batchC/b.txt")).unwrap(), b"beta");
        let conn = db::open(&c.db).unwrap();
        let copied = conn
            .query_row(
                "SELECT count(*) FROM shared_path_owners WHERE owner_id=? AND path LIKE 'batchC%'",
                params![owner.id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(copied, 3);
        drop(conn);
        let mut steal = HeaderMap::new();
        steal.insert("destination", HeaderValue::from_static("/dav/shared/stolen.txt"));
        let err = copy_move(&state, &other, &steal, &"/dav/shared/batchC/a.txt".parse::<Uri>().unwrap(), true)
            .await
            .unwrap_err();
        assert!(matches!(err, DavError::Forbidden));
        assert!(c.root.join("shared/batchC/a.txt").is_file());
        assert!(!c.root.join("shared/stolen.txt").exists());
    }
    #[tokio::test]
    async fn shared_quota_reservations_block_growth_but_allow_move_and_delete() {
        let t = tempfile::tempdir().unwrap();
        let c = test_config(t.path());
        fs::create_dir_all(c.root.join("shared")).unwrap();
        fs::write(c.root.join("shared/seed.bin"), b"123456").unwrap();
        db::initialize(&c).unwrap();
        let owner = test_user("00000000-0000-4000-8000-0000000000a1", "owner");
        let conn = db::open(&c.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,'x',0,'active',1)",params![owner.id,owner.username,owner.role]).unwrap();
        conn.execute("INSERT INTO settings(name,value) VALUES('quota:shared_bytes','10')", []).unwrap();
        drop(conn);
        mutations::register_shared_owner(&c, &owner.id, "seed.bin").unwrap();
        let root = c.root.join("shared");
        let reservation = mutations::check_quota(&c, Some(&owner.id), &root, "shared", 4).unwrap().unwrap();
        let cold = files::storage_summary(&c, &owner, "shared").unwrap();
        assert!(cold["used"].is_null());
        files::process_usage_observations(&c, "dav-quota-test", 4).unwrap();
        let summary = files::storage_summary(&c, &owner, "shared").unwrap();
        assert_eq!(summary["used"], 6);
        assert_eq!(summary["quota_bytes"], 10);
        assert_eq!(summary["reserved_bytes"], 4);
        assert_eq!(summary["upload_free_bytes"], 0);
        let blocked = mutations::check_quota(&c, Some(&owner.id), &root, "shared", 1).unwrap_err();
        assert_eq!(blocked.to_string(), "shared-quota-exceeded");
        mutations::release_quota(&c, Some(&reservation));
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE settings SET value='5' WHERE name='quota:shared_bytes'", []).unwrap();
        drop(conn);
        let state = DavState {
            config: Arc::new(c.clone()),
            trusted: Arc::new(Vec::new()),
            max_body: 1024 * 1024,
            lock_ttl: 600,
            auth_ttl: 120,
        };
        let mut put_headers = HeaderMap::new();
        put_headers.insert("content-length", HeaderValue::from_static("6"));
        let put = put_file(
            &state,
            &owner,
            &put_headers,
            &"/dav/shared/seed.bin".parse::<Uri>().unwrap(),
            Body::from("abcdef"),
        )
        .await
        .unwrap();
        assert_eq!(put.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            fs::read(root.join("seed.bin")).unwrap(),
            b"abcdef",
            "same-size replacement must remain allowed even after the administrator lowers the quota below current usage"
        );
        let mut move_headers = HeaderMap::new();
        move_headers.insert("destination", HeaderValue::from_static("/dav/shared/moved.bin"));
        copy_move(&state, &owner, &move_headers, &"/dav/shared/seed.bin".parse::<Uri>().unwrap(), true).await.unwrap();
        assert!(!root.join("seed.bin").exists());
        assert_eq!(fs::read(root.join("moved.bin")).unwrap(), b"abcdef");
        let mut copy_headers = HeaderMap::new();
        copy_headers.insert("destination", HeaderValue::from_static("/dav/shared/copy.bin"));
        let copy_error =
            copy_move(&state, &owner, &copy_headers, &"/dav/shared/moved.bin".parse::<Uri>().unwrap(), false)
                .await
                .unwrap_err();
        assert!(matches!(copy_error, DavError::Quota));
        assert!(!root.join("copy.bin").exists());
        delete_resource(&state, &owner, &HeaderMap::new(), &"/dav/shared/moved.bin".parse::<Uri>().unwrap())
            .await
            .unwrap();
        assert!(!root.join("moved.bin").exists());
        let after_delete = mutations::check_quota(&c, Some(&owner.id), &root, "shared", 5).unwrap().unwrap();
        mutations::release_quota(&c, Some(&after_delete));
    }
    #[test]
    fn rename_exchange_preserves_stable_identity_even_when_ctime_changes() {
        let t = tempfile::tempdir().unwrap();
        let target = t.path().join("target");
        let replacement = t.path().join("replacement");
        fs::write(&target, b"old").unwrap();
        fs::write(&replacement, b"new").unwrap();
        let before = fs::symlink_metadata(&target).unwrap();
        let full = identity(&before);
        let stable = stable_identity(&before);
        std::thread::sleep(Duration::from_millis(5));
        rename_exchange(&replacement, &target).unwrap();
        let displaced = fs::symlink_metadata(&replacement).unwrap();
        assert_eq!(stable_identity(&displaced), stable);
        assert_ne!(identity(&displaced), full, "rename exchange should update ctime on the displaced inode");
        assert_eq!(fs::read(&replacement).unwrap(), b"old");
        assert_eq!(fs::read(&target).unwrap(), b"new");
    }
}

#[cfg(test)]
mod password_protocol_security_tests {
    use super::*;
    #[test]
    fn valid_sync_is_not_charged_and_failed_passwords_share_the_web_budget() {
        let _guard = AUTH_TEST_LOCK.lock().unwrap();
        let temporary = tempfile::tempdir().unwrap();
        let mut config = Config::test(temporary.path());
        config.trusted_proxies = Arc::new(vec!["127.0.0.1".into()]);
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        let verifier = security::password_hash("Synthetic-Protocol-Test!782");
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES('protocol-security-user','protocol-security-user','user',?,0,'active',0,0,1)",params![verifier]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name=?", params!["webdav"]).unwrap();
        drop(conn);
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        headers.insert("cf-connecting-ip", HeaderValue::from_static("198.51.100.230"));
        headers.insert(
            "authorization",
            HeaderValue::from_str(&format!(
                "Basic {}",
                B64.encode("protocol-security-user:Synthetic-Protocol-Test!782")
            ))
            .unwrap(),
        );
        let peer = "127.0.0.1:4000".parse().unwrap();
        let state = DavState {
            config: Arc::new(config),
            trusted: Arc::new(vec!["127.0.0.1/32".parse().unwrap()]),
            max_body: 1024 * 1024,
            lock_ttl: 60,
            auth_ttl: 300,
        };
        for _ in 0..40 {
            assert!(authenticate(&state, peer, &headers, true).is_ok());
        }
        let mut bad = headers.clone();
        bad.insert(
            "authorization",
            HeaderValue::from_str(&format!("Basic {}", B64.encode("protocol-security-user:Synthetic-Wrong-Only!")))
                .unwrap(),
        );
        for n in 1..=10 {
            bad.insert("cf-connecting-ip", HeaderValue::from_str(&format!("203.0.113.{n}")).unwrap());
            assert_eq!(authenticate(&state, peer, &bad, true).unwrap_err().status(), StatusCode::UNAUTHORIZED);
        }
        bad.insert("cf-connecting-ip", HeaderValue::from_static("203.0.113.99"));
        assert_eq!(authenticate(&state, peer, &bad, true).unwrap_err().status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(!auth::password_login_allowed(&state.config, peer, &bad, "PROTOCOL-SECURITY-USER").unwrap());
        assert!(
            authenticate(&state, peer, &headers, true).is_ok(),
            "already authenticated DAV clients retain their valid cache"
        );
    }
}

#[cfg(test)]
mod authorization_contract_tests {
    use super::*;
    const USER: &str = "10000000-0000-4000-8000-000000000001";
    const OWNER: &str = "10000000-0000-4000-8000-000000000002";
    const TEAM: &str = "20000000-0000-4000-8000-000000000001";
    fn fixture() -> (tempfile::TempDir, Config, SessionUser, DavState) {
        let temporary = tempfile::tempdir().unwrap();
        let mut config = Config::test(temporary.path());
        config.total_quota_bytes = 0;
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        for (id, name) in [(USER, "acl-member"), (OWNER, "acl-owner")] {
            conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,'user','x',1048576,'active',1)",params![id,name]).unwrap();
        }
        conn.execute("INSERT INTO team_folders(id,name,storage,created,created_by,quota_bytes) VALUES(?,'acl-team','acl-team',1,?,1048576)",params![TEAM,OWNER]).unwrap();
        conn.execute(
            "INSERT INTO groups(id,name,created,owner_id) VALUES('acl-group','acl-group',1,?)",
            params![OWNER],
        )
        .unwrap();
        conn.execute("INSERT INTO group_members(group_id,user_id,added) VALUES('acl-group',?,1)", params![USER])
            .unwrap();
        conn.execute("INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES(?,'group','acl-group','write',1)",params![TEAM]).unwrap();
        fs::create_dir_all(config.root.join("teams/acl-team")).unwrap();
        fs::create_dir_all(config.root.join("homes").join(USER)).unwrap();
        let user = crate::public_files::principal(&config, USER, None).unwrap();
        let state = DavState {
            config: Arc::new(config.clone()),
            trusted: Arc::new(vec!["127.0.0.1/32".parse().unwrap()]),
            max_body: 1024 * 1024,
            lock_ttl: 600,
            auth_ttl: 120,
        };
        (temporary, config, user, state)
    }
    #[test]
    fn web_and_dav_deny_reserved_paths_but_allow_user_dotfiles_and_nested_names() {
        let (_tmp, c, u, _state) = fixture();
        let root = c.root.join("homes").join(USER);
        for dir in [".uploads", "project/.uploads"] {
            fs::create_dir_all(root.join(dir)).unwrap();
            fs::write(root.join(dir).join("data"), b"fixture").unwrap();
        }
        fs::write(root.join(".env"), b"user configuration").unwrap();
        std::os::unix::fs::symlink(root.join(".uploads"), root.join("alias")).unwrap();
        for path in [".uploads/data", "%2euploads/data", "./.uploads/data", "alias/data"] {
            assert!(files::transfer_target(&c, &u, "home", path).is_err(), "{path}");
            assert!(resource(&c, &u, &format!("/dav/home/{path}")).is_err(), "{path}");
            assert!(mutations::mutation_boundary(&c, &u, "home", path, false).is_err(), "{path}");
        }
        for path in [".env", "project/.uploads/data"] {
            assert!(files::transfer_target(&c, &u, "home", path).is_ok(), "{path}");
            assert!(resource(&c, &u, &format!("/dav/home/{path}")).is_ok(), "{path}");
        }
    }
    #[test]
    fn group_grant_revocation_and_account_epoch_apply_to_web_and_dav_immediately() {
        let (_tmp, c, u, _state) = fixture();
        let scope = format!("team:{TEAM}");
        let uri = format!("/dav/team/{TEAM}/data");
        fs::write(c.root.join("teams/acl-team/data"), b"private").unwrap();
        assert!(files::transfer_target(&c, &u, &scope, "data").is_ok());
        assert!(resource(&c, &u, &uri).is_ok());
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE folder_grants SET access='read' WHERE folder_id=?", params![TEAM]).unwrap();
        assert!(resource(&c, &u, &uri).is_ok());
        assert!(mutations::mutation_boundary(&c, &u, &scope, "data", false).is_err());
        conn.execute("DELETE FROM group_members WHERE group_id='acl-group' AND user_id=?", params![USER]).unwrap();
        assert!(resource(&c, &u, &uri).is_err());
        assert!(files::transfer_target(&c, &u, &scope, "data").is_err());
        conn.execute("UPDATE users SET session_epoch=session_epoch+1 WHERE id=?", params![USER]).unwrap();
        assert!(auth::scope_root(&c, &u, "home").is_err());
        assert!(dav_scope_root(&c, &u, "home").is_err());
    }
    #[tokio::test]
    async fn revoked_write_grant_during_dav_body_preserves_original_and_releases_staging() {
        let (_tmp, c, u, state) = fixture();
        let target = c.root.join("teams/acl-team/data");
        fs::write(&target, b"original").unwrap();
        let revoke = c.clone();
        let body = Body::from_stream(futures_util::stream::once(async move {
            let conn = db::open(&revoke.db).unwrap();
            conn.execute("DELETE FROM group_members WHERE group_id='acl-group' AND user_id=?", params![USER]).unwrap();
            Ok::<_, io::Error>(Bytes::from_static(b"replacement"))
        }));
        let mut headers = HeaderMap::new();
        headers.insert("content-length", HeaderValue::from_static("11"));
        let error =
            put_file(&state, &u, &headers, &format!("/dav/team/{TEAM}/data").parse().unwrap(), body).await.unwrap_err();
        assert!(matches!(error, DavError::Forbidden));
        assert_eq!(fs::read(target).unwrap(), b"original");
        assert_eq!(fs::read_dir(c.root.join("teams/acl-team/.uploads")).unwrap().count(), 0);
        assert_eq!(
            db::open(&c.db)
                .unwrap()
                .query_row("SELECT count(*) FROM quota_reservations", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    #[tokio::test]
    async fn cancelled_dav_upload_releases_its_file_and_reservation() {
        let (_tmp, c, u, state) = fixture();
        let (started, waiting) = tokio::sync::oneshot::channel();
        let body = Body::from_stream(futures_util::stream::once(async move {
            let _ = started.send(());
            std::future::pending::<Result<Bytes, io::Error>>().await
        }));
        let task = tokio::spawn(async move {
            let mut headers = HeaderMap::new();
            headers.insert("content-length", HeaderValue::from_static("20"));
            put_file(&state, &u, &headers, &format!("/dav/team/{TEAM}/cancelled").parse().unwrap(), body).await
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), waiting).await.unwrap().unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(!c.root.join("teams/acl-team/cancelled").exists());
        assert_eq!(fs::read_dir(c.root.join("teams/acl-team/.uploads")).unwrap().count(), 0);
        assert_eq!(
            db::open(&c.db)
                .unwrap()
                .query_row("SELECT count(*) FROM quota_reservations", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    #[test]
    fn revoked_dav_app_password_is_rejected_before_auth_cache_expiry() {
        let _guard = AUTH_TEST_LOCK.lock().unwrap();
        AUTH_CACHE.clear();
        let (_tmp, c, _u, state) = fixture();
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='webdav'", []).unwrap();
        conn.execute(
            "INSERT INTO dav_passwords(id,owner_id,verifier,created,revoked) VALUES('app-fixture',?,?,1,0)",
            params![USER, security::password_hash("app-fixture-password")],
        )
        .unwrap();
        drop(conn);
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        headers.insert(
            "authorization",
            HeaderValue::from_str(&format!("Basic {}", B64.encode("acl-member:app-fixture-password"))).unwrap(),
        );
        let peer = "127.0.0.1:1234".parse().unwrap();
        assert_eq!(authenticate(&state, peer, &headers, true).unwrap().id, USER);
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE dav_passwords SET revoked=1 WHERE id='app-fixture'", []).unwrap();
        drop(conn);
        assert!(
            matches!(authenticate(&state,peer,&headers,true),Err(ref response) if response.status()==StatusCode::UNAUTHORIZED)
        );
        AUTH_CACHE.clear();
    }
}

#[cfg(test)]
#[path = "webdav_fuzz_tests.rs"]
pub(crate) mod fuzz_tests;
