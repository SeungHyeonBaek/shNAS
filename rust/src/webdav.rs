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
    response::Response,
    routing::any,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use dashmap::DashMap;
use futures_util::StreamExt;
use ipnet::IpNet;
use once_cell::sync::Lazy;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io,
    net::SocketAddr,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{fs as tokio_fs, io::AsyncWriteExt};

#[path = "webdav_locks.rs"]
mod webdav_locks;
#[path = "webdav_props.rs"]
mod webdav_props;
#[path = "webdav_write.rs"]
mod webdav_write;
#[path = "webdav_xml.rs"]
mod webdav_xml;
use webdav_locks::{lock_resource, unlock_resource};
use webdav_props::{propfind, proppatch};
use webdav_write::{copy_move, delete_resource, mkcol, put_file};

const DAV_PREFIX: &str = "/dav/";
const MAX_XML: usize = 65_536;
static AUTH_CACHE: Lazy<DashMap<[u8; 32], AuthCacheEntry>> = Lazy::new(DashMap::new);
type PropfindKey = crate::webdav_propfind_cache::Key;
static PROPFIND_FLIGHTS: Lazy<DashMap<PropfindKey, Arc<tokio::sync::OnceCell<Bytes>>>> = Lazy::new(DashMap::new);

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
            empty(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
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
fn foreign_write_lock(file: &File) -> bool {
    let mut lock =
        libc::flock { l_type: libc::F_WRLCK as _, l_whence: libc::SEEK_SET as _, l_start: 0, l_len: 0, l_pid: 0 };
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_GETLK, &mut lock) };
    rc == 0 && lock.l_type != libc::F_UNLCK as libc::c_short
}
fn private_component(raw: &str) -> bool {
    decoded(raw).map(|name| paths::reserved_scope_path(Path::new(&name))).unwrap_or(true)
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
    let primary = if auth::password_alone_allowed(conn, &user.id)? { primary } else { None };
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

/// The folders a person can open, each with its address below the site.
pub fn folders(conn: &rusqlite::Connection, user: &SessionUser) -> Result<Vec<Value>> {
    let mut out = vec![json!({"name":user.username,"path":"/dav/home/","write":true})];
    let teams = conn
        .prepare("SELECT id,name FROM team_folders ORDER BY created,id")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, name) in teams {
        if let Some(access) = auth::team_access(conn, &id, &user.id)? {
            out.push(json!({"name":name,"path":format!("/dav/team/{id}/"),"write":access != "read"}));
        }
    }
    out.push(json!({"name":"shared","path":"/dav/shared/","write":true}));
    Ok(out)
}

fn dav_scope_root(config: &Config, user: &SessionUser, scope: &str) -> Result<PathBuf> {
    auth::scope_root(config, user, scope)
}

fn resource(
    config: &Config,
    user: &SessionUser,
    raw_path: &str,
) -> std::result::Result<(PathBuf, PathBuf, String), DavError> {
    let decoded = decoded(raw_path).map_err(|_| DavError::Bad)?;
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
/// This service reads its addresses itself, so nothing has decoded them before.
fn decoded(raw: &str) -> Result<String> {
    Ok(percent_encoding::percent_decode_str(raw).decode_utf8().context("invalid-percent-encoding")?.into_owned())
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
#[cfg(test)]
fn quote_component(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC)
        .to_string()
        .replace("%2E", ".")
        .replace("%2D", "-")
        .replace("%5F", "_")
        .replace("%7E", "~")
}
#[cfg(test)]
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
struct Flight(PropfindKey, Arc<tokio::sync::OnceCell<Bytes>>);
impl Drop for Flight {
    fn drop(&mut self) {
        PROPFIND_FLIGHTS.remove_if(&self.0, |_, cell| Arc::ptr_eq(cell, &self.1));
    }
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
    // Also when the client is gone in the middle of it: a cell that stays would give everyone after it
    // the same old answer.
    let _flight = leader.then(|| Flight(key, cell.clone()));
    if leader {
        tokio::task::yield_now().await
    }
    cell.get_or_try_init(|| async move { build() }).await.cloned()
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
async fn handler(
    State(state): State<DavState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    // Read before anything is answered, also when the answer is no. A connection with half a request left on it
    // is closed, and the app that sends its next request there loses it. A file is not worth reading for that.
    let body = if method == Method::PUT {
        body
    } else {
        match to_bytes(body, MAX_XML).await {
            Ok(question) => Body::from(question),
            Err(_) => return empty(StatusCode::PAYLOAD_TOO_LARGE),
        }
    };
    let writing = matches!(method, Method::PUT | Method::DELETE)
        || matches!(method.as_str(), "PROPPATCH" | "MKCOL" | "MOVE" | "COPY" | "LOCK" | "UNLOCK");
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
                HeaderValue::from_static(
                    "OPTIONS, PROPFIND, PROPPATCH, GET, HEAD, PUT, MKCOL, DELETE, MOVE, COPY, LOCK, UNLOCK",
                ),
            );
            return r;
        }
        m if m.as_str() == "PROPFIND" => propfind(&state, &user, &headers, &uri, body).await,
        m if m.as_str() == "PROPPATCH" => proppatch(&state, &user, &headers, &uri, body).await,
        Method::GET => get_file(&state, &user, &headers, &uri, false).await,
        Method::HEAD => get_file(&state, &user, &headers, &uri, true).await,
        Method::PUT => put_file(&state, &user, &headers, &uri, body).await,
        m if m.as_str() == "MKCOL" => mkcol(&state, &user, &headers, &uri, body).await,
        Method::DELETE => delete_resource(&state, &user, &headers, &uri).await,
        m if m.as_str() == "MOVE" => copy_move(&state, &user, &headers, &uri, true).await,
        m if m.as_str() == "COPY" => copy_move(&state, &user, &headers, &uri, false).await,
        m if m.as_str() == "LOCK" => lock_resource(&state, &user, &headers, &uri, body).await,
        m if m.as_str() == "UNLOCK" => unlock_resource(&state, &user, &headers, &uri),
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
    // Connections, watched folders and locked files all need one. The usual limit is 1,024.
    let mut files = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: both calls only read or fill the structure.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut files) == 0 {
            files.rlim_cur = files.rlim_max.min(65_536);
            libc::setrlimit(libc::RLIMIT_NOFILE, &files);
        }
    }
    let data = state.config.root.clone();
    std::thread::spawn(move || webdav_write::clear_unfinished(&data));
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
    use std::net::IpAddr;
    use std::time::Duration;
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
        // The client of the first request hangs up before there is an answer.
        {
            let mut gone = Box::pin(propfind_singleflight(key.clone(), || Ok(Bytes::from_static(b"old"))));
            assert!(futures_util::poll!(gone.as_mut()).is_pending());
            assert!(PROPFIND_FLIGHTS.contains_key(&key));
        }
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
        let flat = webdav_props::propfind_document(root, root, "home", 1, &Default::default(), Some(&mut flat_builder))
            .unwrap();
        assert!(flat.1);
        fs::create_dir(root.join("child")).unwrap();
        let mut nested_builder = crate::webdav_propfind_cache::begin(root, 1).unwrap();
        let nested =
            webdav_props::propfind_document(root, root, "home", 1, &Default::default(), Some(&mut nested_builder))
                .unwrap();
        assert!(!nested.1);
    }
    #[test]
    fn propfind_cache_rejects_hardlinks() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        fs::write(root.join("a.txt"), b"a").unwrap();
        fs::hard_link(root.join("a.txt"), root.join("b.txt")).unwrap();
        let mut builder = crate::webdav_propfind_cache::begin(root, 1).unwrap();
        let result =
            webdav_props::propfind_document(root, root, "home", 1, &Default::default(), Some(&mut builder)).unwrap();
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
        fs::hard_link(root.join("seed.bin"), root.join("linked.bin")).unwrap();
        let uri = "/dav/shared/seed.bin".parse::<Uri>().unwrap();
        let linked = put_file(&state, &owner, &put_headers, &uri, Body::from("ghijkl")).await;
        assert!(
            matches!(linked, Err(DavError::Quota)),
            "with another name the old content stays, so nothing is given back"
        );
        fs::remove_file(root.join("linked.bin")).unwrap();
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
        for path in [".uploads/data", "./.uploads/data", "alias/data"] {
            assert!(files::transfer_target(&c, &u, "home", path).is_err(), "{path}");
            assert!(resource(&c, &u, &format!("/dav/home/{path}")).is_err(), "{path}");
            assert!(mutations::mutation_boundary(&c, &u, "home", path, false).is_err(), "{path}");
        }
        // An address is decoded once. In a web request that has happened before, so there it is only a name.
        assert!(resource(&c, &u, "/dav/home/%2euploads/data").is_err());
        let named = mutations::mutation_boundary(&c, &u, "home", "%2euploads/data", false).unwrap().1;
        assert_eq!(named, root.canonicalize().unwrap().join("%2euploads/data"));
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
    fn a_second_factor_closes_webdav_to_the_account_password_at_once() {
        let _guard = AUTH_TEST_LOCK.lock().unwrap();
        AUTH_CACHE.clear();
        let (_tmp, c, _u, state) = fixture();
        let run = |sql: &str| {
            db::open(&c.db).unwrap().execute(sql, []).unwrap();
        };
        run("UPDATE feature_flags SET enabled=1 WHERE name='webdav'");
        for (sql, secret) in [
            ("UPDATE users SET password_verifier=?2 WHERE id=?1", "account-password"),
            ("INSERT INTO dav_passwords(id,owner_id,verifier,created,revoked) VALUES('app',?1,?2,1,0)", "app-password"),
        ] {
            db::open(&c.db).unwrap().execute(sql, params![USER, security::password_hash(secret)]).unwrap();
        }
        let peer = "127.0.0.1:1234".parse().unwrap();
        let opens = |secret: &str, fast: bool| {
            let mut headers = HeaderMap::new();
            headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
            let basic = format!("Basic {}", B64.encode(format!("acl-member:{secret}")));
            headers.insert("authorization", HeaderValue::from_str(&basic).unwrap());
            authenticate(&state, peer, &headers, fast).is_ok()
        };
        let account = |expected: bool| {
            for fast in [true, false] {
                assert_eq!(opens("account-password", fast), expected);
                assert!(opens("app-password", fast));
            }
        };
        account(true);
        run(
            "INSERT INTO security_credentials(user_id,totp_secret,created) SELECT id,x'00',1 FROM users WHERE username='acl-member'",
        );
        // The sign-in above is still in the cache.
        account(false);
        run("UPDATE security_credentials SET totp_secret=NULL");
        account(true);
        // An administrator who must have a second factor is held to it here as well.
        run(
            "INSERT INTO settings(name,value) VALUES('admin_mfa_required','1') ON CONFLICT(name) DO UPDATE SET value='1'",
        );
        account(true);
        run("UPDATE users SET role='admin' WHERE username='acl-member'");
        account(false);
        AUTH_CACHE.clear();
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
