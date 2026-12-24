use crate::{config::Config, db, lifecycle, security};
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use anyhow::{Context, Result, bail};
use axum::{
    Json,
    extract::ConnectInfo,
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD},
};
use cookie::Cookie;
use hmac::{Hmac, Mac};
use once_cell::sync::Lazy;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;

static FAILED: Lazy<Mutex<HashMap<String, Vec<i64>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
const RATE_WINDOW: i64 = 300;
const RATE_LIMIT: usize = 5;
static LOGIN_SLOTS: Lazy<Arc<tokio::sync::Semaphore>> = Lazy::new(|| {
    let count = std::env::var("NAS_LOGIN_CONCURRENCY")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(4)
        .clamp(1, 16);
    Arc::new(tokio::sync::Semaphore::new(count))
});

/// Never queue an unbounded number of password computations. The permit belongs
/// to the blocking closure, so a disconnected client cannot release it early.
pub async fn bounded_auth<F>(operation: F) -> Response
where
    F: FnOnce() -> Result<Response> + Send + 'static,
{
    let permit = match Arc::clone(&LOGIN_SLOTS).try_acquire_owned() {
        Ok(value) => value,
        Err(_) => {
            let mut response = v2_error("login-busy", StatusCode::TOO_MANY_REQUESTS);
            response.headers_mut().insert("retry-after", HeaderValue::from_static("2"));
            return response;
        }
    };
    match tokio::task::spawn_blocking(move || {
        let _permit = permit;
        operation()
    })
    .await
    {
        Ok(Ok(response)) => response,
        Ok(Err(_)) | Err(_) => v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

/// Persistent, process-shared admission budget. No credentials, IP addresses or
/// file names are stored: only a purpose-separated keyed digest of the subject.
/// All attempts count, including concurrent and successful requests.
pub fn security_budget(config: &Config, purpose: &str, subject: &str, limit: i64, window: i64) -> Result<bool> {
    if limit <= 0 || window <= 0 {
        bail!("invalid-security-budget")
    }
    let key = hex::encode(security::hmac_sha256(
        &config.secret,
        format!("shnas/security-budget/v1\0{purpose}\0{subject}").as_bytes(),
    ));
    let timestamp = now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("DELETE FROM security_budgets WHERE reset_at<=?", params![timestamp])?;
    let present: bool =
        tx.query_row("SELECT EXISTS(SELECT 1 FROM security_budgets WHERE bucket=?)", params![key], |r| r.get(0))?;
    if !present {
        let count: i64 = tx.query_row("SELECT count(*) FROM security_budgets", [], |r| r.get(0))?;
        if count >= 20_000 {
            bail!("security-budget-capacity")
        }
    }
    let accepted = tx.execute(
        "INSERT INTO security_budgets(bucket,hits,reset_at) VALUES(?,1,?)
        ON CONFLICT(bucket) DO UPDATE SET hits=hits+1 WHERE hits<?",
        params![key, timestamp.saturating_add(window), limit],
    )? == 1;
    tx.commit()?;
    Ok(accepted)
}

/// Compare-and-consume against the encrypted credential that was verified.
/// Rotation/removal and a racing use of the same time step all lose this CAS.
pub fn consume_totp_counter(conn: &rusqlite::Connection, user_id: &str, blob: &[u8], counter: i64) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE security_credentials SET totp_last_counter=?
        WHERE user_id=? AND totp_secret=? AND totp_last_counter<?",
        params![counter, user_id, blob, counter],
    )? == 1)
}
pub fn consume_recovery_code(conn: &rusqlite::Connection, user_id: &str, hash: &str) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE recovery_codes SET used=1 WHERE user_id=? AND code_hash=? AND used=0",
        params![user_id, hash],
    )? == 1)
}

#[derive(Clone, Debug)]
pub struct SessionUser {
    pub id: String,
    pub username: String,
    pub role: String,
    pub state: String,
    pub quota_bytes: i64,
    pub must_change_password: bool,
    pub session_epoch: i64,
    pub guest: bool,
    pub created: i64,
    pub password_changed: i64,
    pub privacy_mode: bool,
    pub csrf: String,
    pub sid: String,
    pub restricted: bool,
    pub device_id: String,
    pub display_name: String,
    pub email: String,
    pub timezone: String,
    pub locale: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UploadTokenClaims {
    v: u8,
    uid: String,
    stag: String,
    dev: String,
    exp: i64,
    nonce: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub remember: bool,
    #[serde(default, alias = "totpCode", alias = "code")]
    pub totp_code: String,
    #[serde(default, alias = "recoveryCode")]
    pub recovery_code: String,
    #[serde(default)]
    pub bootstrap_token: String,
}

#[derive(Debug)]
pub(crate) struct LoginUser {
    pub(crate) id: String,
    pub(crate) username: String,
    pub(crate) state: String,
    pub(crate) password_verifier: String,
    pub(crate) must_change_password: bool,
    pub(crate) session_epoch: i64,
    pub(crate) guest: bool,
    pub(crate) password_changed: i64,
}

impl LoginUser {
    /// What `from_row` reads from `users`.
    pub(crate) const COLUMNS: &str = "users.id,users.username,users.state,users.password_verifier,users.must_change_password,users.session_epoch,users.guest,COALESCE(users.password_changed,0)";

    pub(crate) fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            username: row.get(1)?,
            state: row.get(2)?,
            password_verifier: row.get(3)?,
            must_change_password: row.get::<_, i64>(4)? != 0,
            session_epoch: row.get(5)?,
            guest: row.get::<_, i64>(6)? != 0,
            password_changed: row.get(7)?,
        })
    }
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}

/// Over https the session lives in a `__Host-` cookie. Browsers refuse to let any other host
/// set one, so an app opened under a subdomain of the NAS cannot replace the session.
pub(crate) const SECURE_SESSION_COOKIE: &str = "__Host-nas_session";
const PLAIN_SESSION_COOKIE: &str = "nas_session";
pub(crate) fn session_cookie_name(secure: bool) -> &'static str {
    if secure { SECURE_SESSION_COOKIE } else { PLAIN_SESSION_COOKIE }
}

fn over_https(headers: &HeaderMap) -> bool {
    headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("https"))
}

fn session_id(headers: &HeaderMap) -> String {
    let mut cookies = parse_cookies(headers);
    let secure = cookies.remove(SECURE_SESSION_COOKIE);
    if over_https(headers) {
        return secure.unwrap_or_default();
    }
    secure.or_else(|| cookies.remove(PLAIN_SESSION_COOKIE)).unwrap_or_default()
}

pub(crate) fn login_cookie(name: &str, value: &str, remember: bool, ttl: i64, http_only: bool, secure: bool) -> String {
    let mut cookie = format!("{name}={value}");
    if remember {
        cookie.push_str(&format!("; Max-Age={}", ttl.max(0)));
    }
    if http_only {
        cookie.push_str("; HttpOnly");
    }
    cookie.push_str("; SameSite=Strict; Path=/");
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

fn request_id() -> String {
    hex::encode(rand::random::<[u8; 8]>())
}

pub fn v2_json(status: StatusCode, mut value: Value) -> Response {
    if let Value::Object(map) = &mut value {
        map.insert("request_id".into(), Value::String(request_id()));
    }
    let mut response = (status, Json(value)).into_response();
    apply_common_headers(response.headers_mut());
    response
}

pub fn v2_ok(value: Value) -> Response {
    v2_json(StatusCode::OK, value)
}
pub fn v2_error(code: &str, status: StatusCode) -> Response {
    // Only machine-readable public codes may cross the trust boundary. Never
    // echo filesystem paths, SQL diagnostics, or deserializer internals.
    let public = if !code.is_empty()
        && code.len() <= 80
        && code.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        code
    } else {
        "internal-error"
    };
    v2_json(status, json!({"error":{"code":public,"message":public}}))
}
pub fn v2_error_details(code: &str, status: StatusCode, details: Value) -> Response {
    v2_json(status, json!({"error":{"code":code,"message":code,"details":details}}))
}

pub fn apply_common_headers(headers: &mut HeaderMap) {
    headers.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=(), payment=(), usb=()"),
    );
    headers.insert("cache-control", HeaderValue::from_static("private, no-store"));
    headers.insert("vary", HeaderValue::from_static("Cookie, Authorization"));
    headers.insert("content-security-policy",HeaderValue::from_static("default-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self' blob:; style-src 'self'; script-src 'self'; object-src 'self'; base-uri 'none'; frame-ancestors 'none'"));
}

/// The bundled HWP viewer and editor are embedded by shNAS's own pages and run WebAssembly.
/// Every other document keeps the strict policy above.
pub fn embedded_viewer_headers(headers: &mut HeaderMap, inline_style: bool) {
    headers.insert("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
    headers.insert("content-security-policy",HeaderValue::from_static(if inline_style{
        "default-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; font-src 'self' data: https://cdn.jsdelivr.net; connect-src 'self' blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'wasm-unsafe-eval'; object-src 'none'; base-uri 'none'; frame-ancestors 'self'"
    }else{
        "default-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self' blob:; style-src 'self'; script-src 'self' 'wasm-unsafe-eval'; object-src 'none'; base-uri 'none'; frame-ancestors 'self'"
    }));
}

pub fn parse_cookies(headers: &HeaderMap) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for raw in headers.get_all("cookie").iter().filter_map(|v| v.to_str().ok()) {
        for part in raw.split(';') {
            if let Ok(c) = Cookie::parse(part.trim().to_owned()) {
                out.insert(c.name().to_owned(), c.value().to_owned());
            }
        }
    }
    out
}

pub fn device_cookie_name(user_id: &str) -> String {
    let digest = Sha256::digest(user_id.as_bytes());
    format!("nas_device_{}", hex::encode(digest)[..32].to_owned())
}

pub(crate) fn supplied_device(cookies: &HashMap<String, String>, user_id: &str) -> String {
    cookies.get(&device_cookie_name(user_id)).or_else(|| cookies.get("nas_device_id")).cloned().unwrap_or_default()
}

fn device_label(user_agent: &str) -> String {
    let ua = user_agent.to_ascii_lowercase();
    let platform = if ua.contains("iphone") || ua.contains("ipad") {
        "iOS"
    } else if ua.contains("android") {
        "Android"
    } else if ua.contains("windows") {
        "Windows"
    } else if ua.contains("mac os x") || ua.contains("macintosh") {
        "macOS"
    } else if ua.contains("linux") {
        "Linux"
    } else {
        "Unknown OS"
    };
    let browser = if ua.contains("edg/") {
        "Edge"
    } else if ua.contains("firefox/") {
        "Firefox"
    } else if ua.contains("chrome/") || ua.contains("chromium/") {
        "Chrome"
    } else if ua.contains("safari/") && !ua.contains("chrome/") {
        "Safari"
    } else {
        "Browser"
    };
    format!("{browser} · {platform}")
}

fn valid_client_instance(value: &str) -> bool {
    (20..=128).contains(&value.len())
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

pub(crate) fn client_instance(headers: &HeaderMap) -> String {
    headers
        .get("x-nas-client-instance")
        .and_then(|value| value.to_str().ok())
        .filter(|value| valid_client_instance(value))
        .unwrap_or("")
        .to_owned()
}

fn client_key(config: &Config, user_id: &str, instance: &str) -> Option<String> {
    if !valid_client_instance(instance) {
        return None;
    }
    let mut data = b"shnas/device-client/v1\0".to_vec();
    data.extend_from_slice(user_id.as_bytes());
    data.push(0);
    data.extend_from_slice(instance.as_bytes());
    Some(hex::encode(security::hmac_sha256(config.secret.as_ref().as_slice(), &data)))
}

fn device_cutoff(config: &Config, timestamp: i64) -> i64 {
    timestamp.saturating_sub(config.device_ttl.max(86_400))
}

fn registered_device(config: &Config, user_id: &str, supplied: &str) -> Result<Option<String>> {
    if supplied.len() < 20 || supplied.len() > 128 {
        return Ok(None);
    }
    let conn = db::open(&config.db)?;
    let timestamp = now();
    conn.query_row("SELECT d.id FROM devices d JOIN users u ON u.id=d.user_id WHERE d.id=? AND d.user_id=? AND d.revoked=0 AND d.last_seen>? AND d.trusted_epoch=u.session_epoch",params![supplied,user_id,device_cutoff(config,timestamp)],|r|r.get(0)).optional().map_err(Into::into)
}

pub fn reconcile_access_state(config: &Config, user: &SessionUser) -> Result<()> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let timestamp = now();
    let cutoff = device_cutoff(config, timestamp);
    tx.execute(
        "DELETE FROM sessions WHERE user_id=? AND (expires<=? OR revoked=1 OR epoch<>?)",
        params![user.id, timestamp, user.session_epoch],
    )?;
    tx.execute("UPDATE devices SET revoked=1 WHERE user_id=? AND revoked=0 AND last_seen<=? AND NOT EXISTS(SELECT 1 FROM sessions s WHERE s.user_id=devices.user_id AND s.device_id=devices.id AND s.revoked=0 AND s.expires>? AND s.epoch=?)",params![user.id,cutoff,timestamp,user.session_epoch])?;
    tx.execute("DELETE FROM sessions WHERE user_id=? AND (revoked=1 OR EXISTS(SELECT 1 FROM devices d WHERE d.id=sessions.device_id AND d.user_id=sessions.user_id AND d.revoked=1))",params![user.id])?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn ensure_device(
    config: &Config,
    user_id: &str,
    supplied: &str,
    user_agent: &str,
    instance: &str,
) -> Result<String> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let timestamp = now();
    let cutoff = device_cutoff(config, timestamp);
    let key = client_key(config, user_id, instance);
    tx.execute("UPDATE devices SET revoked=1 WHERE user_id=? AND revoked=0 AND last_seen<=? AND NOT EXISTS(SELECT 1 FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.user_id=devices.user_id AND s.device_id=devices.id AND s.revoked=0 AND s.expires>? AND s.epoch=u.session_epoch AND u.state NOT IN ('disabled','retired'))",params![user_id,cutoff,timestamp])?;
    tx.execute("UPDATE sessions SET revoked=1 WHERE user_id=? AND EXISTS(SELECT 1 FROM devices d WHERE d.id=sessions.device_id AND d.user_id=sessions.user_id AND d.revoked=1)",params![user_id])?;
    if let Some(ref key) = key {
        if let Some(id)=tx.query_row("SELECT id FROM devices WHERE user_id=? AND client_key=? AND revoked=0 AND last_seen>? ORDER BY last_seen DESC LIMIT 1",params![user_id,key,cutoff],|r|r.get::<_,String>(0)).optional()? {
            if supplied.len()>=20&&supplied.len()<=128&&supplied!=id {
                tx.execute("UPDATE devices SET revoked=1 WHERE id=? AND user_id=? AND revoked=0",params![supplied,user_id])?;
                tx.execute("UPDATE sessions SET revoked=1 WHERE device_id=? AND user_id=?",params![supplied,user_id])?;
            }
            tx.execute("UPDATE devices SET last_seen=?,label=?,trusted_epoch=(SELECT session_epoch FROM users WHERE id=devices.user_id) WHERE id=? AND user_id=?",params![timestamp,device_label(user_agent),id,user_id])?;tx.commit()?;return Ok(id)
        }
    }
    if supplied.len() >= 20 && supplied.len() <= 128 {
        if let Some(id) = tx
            .query_row(
                "SELECT id FROM devices WHERE id=? AND user_id=? AND revoked=0 AND last_seen>?",
                params![supplied, user_id, cutoff],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            tx.execute("UPDATE devices SET last_seen=?,label=?,client_key=COALESCE(?,client_key),trusted_epoch=(SELECT session_epoch FROM users WHERE id=devices.user_id) WHERE id=? AND user_id=?",params![timestamp,device_label(user_agent),key,id,user_id])?;
            tx.commit()?;
            return Ok(id);
        }
    }
    let id = security::random_token(24);
    tx.execute("INSERT INTO devices(id,user_id,label,created,last_seen,revoked,client_key,trusted_epoch) VALUES(?,?,?,?,?,0,?,(SELECT session_epoch FROM users WHERE id=?))",params![id,user_id,device_label(user_agent),timestamp,timestamp,key,user_id])?;
    tx.commit()?;
    Ok(id)
}

fn bind_device_client_key(
    config: &Config,
    user_id: &str,
    device_id: &str,
    user_agent: &str,
    instance: &str,
) -> Result<bool> {
    let Some(key) = client_key(config, user_id, instance) else { return Ok(false) };
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let timestamp = now();
    let current = tx
        .query_row("SELECT id FROM devices WHERE id=? AND user_id=? AND revoked=0", params![device_id, user_id], |r| {
            r.get::<_, String>(0)
        })
        .optional()?;
    let Some(current) = current else {
        tx.commit()?;
        return Ok(false);
    };
    if let Some(other)=tx.query_row("SELECT id FROM devices WHERE user_id=? AND client_key=? AND revoked=0 AND id<>? ORDER BY last_seen DESC LIMIT 1",params![user_id,key,current],|r|r.get::<_,String>(0)).optional()? {
        tx.execute("UPDATE devices SET revoked=1 WHERE id=? AND user_id=?",params![other,user_id])?;tx.execute("UPDATE sessions SET revoked=1 WHERE device_id=? AND user_id=?",params![other,user_id])?;
    }
    tx.execute(
        "UPDATE devices SET client_key=?,last_seen=?,label=? WHERE id=? AND user_id=? AND revoked=0",
        params![key, timestamp, device_label(user_agent), current, user_id],
    )?;
    tx.commit()?;
    Ok(true)
}

pub fn bind_current_device(config: &Config, user: &SessionUser, headers: &HeaderMap) -> Result<bool> {
    if user.device_id.is_empty() {
        return Ok(false);
    }
    let ua = headers.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or("");
    bind_device_client_key(config, &user.id, &user.device_id, ua, &client_instance(headers))
}

pub(crate) fn make_session(
    config: &Config,
    user: &LoginUser,
    restricted: bool,
    device_id: &str,
) -> Result<(String, String)> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let timestamp = now();
    let expires = timestamp + config.session_ttl;
    tx.execute(
        "DELETE FROM sessions WHERE user_id=? AND (expires<=? OR revoked=1 OR epoch<?)",
        params![user.id, timestamp, user.session_epoch],
    )?;
    // Sessions created before device binding have no reliable way to identify
    // their originating installation. Retire those legacy sessions as soon
    // as this account logs in through a bound device; otherwise an upgrade
    // would leave an apparently unbounded set of active sessions behind.
    if !device_id.is_empty() {
        tx.execute(
            "UPDATE sessions SET revoked=1 WHERE user_id=? AND revoked=0 AND (device_id IS NULL OR device_id='')",
            params![user.id],
        )?;
    }
    if let Some((sid,csrf))=tx.query_row("SELECT id,csrf FROM sessions WHERE user_id=? AND device_id=? AND revoked=0 AND expires>? AND epoch=? ORDER BY created DESC LIMIT 1",params![user.id,device_id,timestamp,user.session_epoch],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()? {
        tx.execute("UPDATE sessions SET revoked=1 WHERE user_id=? AND device_id=? AND revoked=0 AND id<>?",params![user.id,device_id,sid])?;
        tx.execute("UPDATE sessions SET expires=?,restricted=? WHERE id=? AND user_id=? AND revoked=0",params![expires,restricted as i64,sid,user.id])?;
        tx.commit()?; return Ok((sid,csrf))
    }
    let sid = security::random_token(32);
    let csrf = security::random_token(24);
    // The partial unique index below closes the concurrent-login race. A
    // conflict means another request won the insert, so reuse that session
    // instead of returning an internal error to the user.
    let inserted=tx.execute("INSERT INTO sessions(id,user_id,csrf,expires,epoch,revoked,restricted,created,device_id) VALUES(?,?,?,?,?,0,?,?,?) ON CONFLICT DO NOTHING",params![sid,user.id,csrf,expires,user.session_epoch,restricted as i64,timestamp,device_id])?;
    if inserted == 0 {
        let (existing_sid,existing_csrf)=tx.query_row("SELECT id,csrf FROM sessions WHERE user_id=? AND device_id=? AND revoked=0 AND expires>? AND epoch=? ORDER BY created DESC LIMIT 1",params![user.id,device_id,timestamp,user.session_epoch],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?.context("session-conflict-without-existing-row")?;
        tx.execute(
            "UPDATE sessions SET revoked=1 WHERE user_id=? AND device_id=? AND revoked=0 AND id<>?",
            params![user.id, device_id, existing_sid],
        )?;
        tx.execute(
            "UPDATE sessions SET expires=?,restricted=? WHERE id=? AND user_id=? AND revoked=0",
            params![expires, restricted as i64, existing_sid, user.id],
        )?;
        tx.commit()?;
        return Ok((existing_sid, existing_csrf));
    }
    tx.commit()?;
    Ok((sid, csrf))
}

pub(crate) fn federated_session(
    config: &Config,
    headers: &HeaderMap,
    user: &LoginUser,
    remember: bool,
) -> Result<Response> {
    if user.guest || user.state != "active" || user.must_change_password {
        bail!("oidc-account-unavailable")
    }
    let user_agent = headers.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or("");
    let cookies = parse_cookies(headers);
    let supplied = supplied_device(&cookies, &user.id);
    let device = ensure_device(config, &user.id, &supplied, user_agent, &client_instance(headers))?;
    let (sid, csrf) = make_session(config, user, false, &device)?;
    let timestamp = now();
    let conn = db::open(&config.db)?;
    conn.execute("UPDATE users SET last_seen=? WHERE id=?", params![timestamp, user.id])?;
    conn.execute(
        "UPDATE sessions SET reauthenticated=? WHERE id=? AND user_id=? AND revoked=0",
        params![timestamp, sid, user.id],
    )?;
    // OIDC is configured with an HTTPS-only redirect URI, so its authenticated
    // cookies must never be weakened merely because a proxy omitted a header.
    let mut response = StatusCode::SEE_OTHER.into_response();
    response.headers_mut().insert("location", HeaderValue::from_static("/"));
    apply_common_headers(response.headers_mut());
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&login_cookie(
            session_cookie_name(true),
            &sid,
            remember,
            config.session_ttl,
            true,
            true,
        ))?,
    );
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&login_cookie("nas_csrf", &csrf, remember, config.session_ttl, false, true))?,
    );
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&format!(
            "{}={device}; Max-Age={}; HttpOnly; SameSite=Strict; Path=/; Secure",
            device_cookie_name(&user.id),
            config.device_ttl
        ))?,
    );
    Ok(response)
}

/// True when the immediate peer is a configured reverse proxy.
///
/// Entries may be a bare address or a CIDR block. Accepting only exact string
/// matches silently ignored every CIDR entry, which left the forwarded client
/// address unused and collapsed per-IP rate limiting onto the proxy's own address.
pub(crate) fn trusted_proxy(config: &Config, peer: IpAddr) -> bool {
    config.trusted_proxies.iter().any(|raw| {
        let raw = raw.trim();
        if raw.is_empty() {
            return false;
        }
        if let Ok(network) = raw.parse::<ipnet::IpNet>() {
            return network.contains(&peer);
        }
        raw.parse::<IpAddr>().ok() == Some(peer)
    })
}

/// The visitor's address. Each proxy adds the one it was called from at the end of X-Forwarded-For, so
/// only what our own proxies wrote is believed: the last address that is not one of them. What stands
/// before it, and CF-Connecting-IP beside it, may have been made up by the visitor.
pub fn remote_ip(peer: SocketAddr, headers: &HeaderMap, config: &Config) -> IpAddr {
    if !trusted_proxy(config, peer.ip()) {
        return peer.ip();
    }
    let mut nearest = peer.ip();
    let lines = headers.get_all("x-forwarded-for").iter().rev().map(|v| v.to_str().unwrap_or("?"));
    for entry in lines.flat_map(|line| line.rsplit(',')) {
        let Ok(ip) = entry.trim().parse() else { return nearest };
        nearest = ip;
        if !trusted_proxy(config, ip) {
            return ip;
        }
    }
    headers.get("cf-connecting-ip").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(nearest)
}

/// Durable admission limits shared by local and LDAP password logins.
/// IP rotation does not reset an account budget; username rotation does not
/// reset an IP budget. Existing sessions and passkeys are not locked out.
pub(crate) fn password_login_allowed(
    config: &Config,
    peer: SocketAddr,
    headers: &HeaderMap,
    username: &str,
) -> Result<bool> {
    let account = username.trim().to_ascii_lowercase();
    let ip = remote_ip(peer, headers, config).to_string();
    if !security_budget(config, "login-peer", &ip, 30, 300)? {
        return Ok(false);
    }
    if !security_budget(config, "login-account", &account, 10, 300)? {
        return Ok(false);
    }
    if !security_budget(config, "login-account-hour", &account, 60, 3600)? {
        return Ok(false);
    }
    Ok(true)
}

/// HTTP Basic clients authenticate every request. Reserve the same durable
/// password budgets atomically, but refund only this request's reservations on
/// success. Normal DAV traffic must not spend the failed-password budget.
pub(crate) struct ProtocolPasswordBudget<'a> {
    config: &'a Config,
    debits: Vec<(String, i64)>,
}
impl ProtocolPasswordBudget<'_> {
    pub(crate) fn success(self) -> Result<()> {
        let mut conn = db::open(&self.config.db)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (key, reset_at) in self.debits {
            tx.execute(
                "UPDATE security_budgets SET hits=hits-1 WHERE bucket=? AND reset_at=? AND hits>0",
                params![key, reset_at],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
pub(crate) fn password_protocol_admission<'a>(
    config: &'a Config,
    peer: SocketAddr,
    headers: &HeaderMap,
    username: &str,
) -> Result<Option<ProtocolPasswordBudget<'a>>> {
    let ip = remote_ip(peer, headers, config).to_string();
    let account = username.trim().to_ascii_lowercase();
    let timestamp = now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("DELETE FROM security_budgets WHERE reset_at<=?", params![timestamp])?;
    let count: i64 = tx.query_row("SELECT count(*) FROM security_budgets", [], |r| r.get(0))?;
    let mut missing = 0i64;
    let mut debits = Vec::new();
    for (purpose, subject, limit, window) in [
        ("login-peer", ip, 30, 300),
        ("login-account", account.clone(), 10, 300),
        ("login-account-hour", account, 60, 3600),
    ] {
        let key = hex::encode(security::hmac_sha256(
            &config.secret,
            format!("shnas/security-budget/v1\0{purpose}\0{subject}").as_bytes(),
        ));
        let row: Option<(i64, i64)> = tx
            .query_row("SELECT hits,reset_at FROM security_budgets WHERE bucket=?", params![key], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        if row.is_some_and(|(hits, _)| hits >= limit) {
            return Ok(None);
        }
        if row.is_none() {
            missing += 1
        }
        debits.push((key, row.map_or(timestamp + window, |(_, reset)| reset)));
    }
    if count + missing > 20_000 {
        bail!("security-budget-capacity")
    }
    for (key, reset_at) in &debits {
        tx.execute("INSERT INTO security_budgets(bucket,hits,reset_at) VALUES(?,1,?) ON CONFLICT(bucket) DO UPDATE SET hits=hits+1",params![key,reset_at])?;
    }
    tx.commit()?;
    Ok(Some(ProtocolPasswordBudget { config, debits }))
}

pub(crate) fn login_rate_key(config: &Config, peer: SocketAddr, headers: &HeaderMap, username: &str) -> String {
    format!("{}\0{}", remote_ip(peer, headers, config), username.trim().to_ascii_lowercase())
}
pub(crate) fn throttled(key: &str, timestamp: i64) -> bool {
    let mut map = FAILED.lock().unwrap();
    map.retain(|_, v| {
        v.retain(|t| timestamp - *t < RATE_WINDOW);
        !v.is_empty()
    });
    map.get(key).map_or(false, |v| v.len() >= RATE_LIMIT)
}
pub(crate) fn failed(key: &str, timestamp: i64) -> bool {
    let mut map = FAILED.lock().unwrap();
    if map.len() >= 20_000 && !map.contains_key(key) {
        return false;
    }
    let list = map.entry(key.to_owned()).or_default();
    list.retain(|t| timestamp - *t < RATE_WINDOW);
    list.push(timestamp);
    list.len() < RATE_LIMIT
}
pub(crate) fn clear_failed(key: &str) {
    FAILED.lock().unwrap().remove(key);
}

fn totp_keyring(config: &Config) -> Result<HashMap<i64, [u8; 32]>> {
    let raw: HashMap<String, String> = serde_json::from_str(&config.totp_keyring).context("totp-keyring-invalid")?;
    let mut out = HashMap::new();
    for (version, value) in raw {
        let version: i64 = version.parse()?;
        let bytes = B64.decode(value)?;
        if bytes.len() != 32 || version < 1 {
            bail!("totp-keyring-invalid")
        };
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes);
        out.insert(version, key);
    }
    if !out.contains_key(&config.totp_active_version) {
        bail!("totp-active-key-unavailable")
    };
    Ok(out)
}

pub fn unprotect_totp(config: &Config, blob: &[u8], expected_version: Option<i64>) -> Result<Vec<u8>> {
    if blob.len() < 33 || blob[0] != 2 {
        bail!("totp-secret-invalid")
    };
    let version = i64::from(u32::from_be_bytes(blob[1..5].try_into()?));
    if expected_version.is_some_and(|v| v != version) {
        bail!("totp-key-version-mismatch")
    };
    let keys = totp_keyring(config)?;
    let key = keys.get(&version).context("totp-key-unavailable")?;
    let mut aad = b"shNAS-totp-v2\0".to_vec();
    aad.extend_from_slice(&blob[1..5]);
    let nonce: [u8; 12] = blob[5..17].try_into()?;
    let cipher = Aes256Gcm::new_from_slice(key)?;
    cipher
        .decrypt(&Nonce::from(nonce), Payload { msg: &blob[17..], aad: &aad })
        .map_err(|_| anyhow::anyhow!("totp-secret-invalid"))
}

fn totp(secret: &[u8], counter: i64) -> String {
    let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(secret).unwrap();
    mac.update(&(counter as u64).to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[19] & 15) as usize;
    let number = (u32::from_be_bytes(digest[offset..offset + 4].try_into().unwrap()) & 0x7fff_ffff) % 1_000_000;
    format!("{number:06}")
}
pub fn verify_totp_code(secret: &[u8], code: &str, last: i64) -> Option<i64> {
    let current = now() / 30;
    for c in [current - 1, current, current + 1] {
        if c > last && totp(secret, c).as_bytes().ct_eq(code.as_bytes()).into() {
            return Some(c);
        }
    }
    None
}

fn audit(conn: &rusqlite::Connection, actor: Option<&str>, action: &str, detail: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?, '', ?,?)",
        params![actor, action, detail, now()],
    )?;
    Ok(())
}

fn password_expired(config: &Config, user: &LoginUser) -> bool {
    config.password_max_age > 0 && user.password_changed > 0 && now() - user.password_changed >= config.password_max_age
}

pub async fn login(
    config: Arc<Config>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Response {
    if req.username.len() > 256
        || req.password.len() > 4096
        || req.totp_code.len() > 64
        || req.recovery_code.len() > 128
    {
        return v2_error("invalid-login-request", StatusCode::BAD_REQUEST);
    }
    bounded_auth(move || login_inner(&config, peer, &headers, req)).await
}

fn login_inner(config: &Config, peer: SocketAddr, headers: &HeaderMap, req: LoginRequest) -> Result<Response> {
    let username = req.username.trim();
    let timestamp = now();
    let key = login_rate_key(config, peer, headers, username);
    if !password_login_allowed(config, peer, headers, username)? || throttled(&key, timestamp) {
        let mut response = v2_error("login-throttled", StatusCode::TOO_MANY_REQUESTS);
        response.headers_mut().insert("retry-after", HeaderValue::from_static("300"));
        return Ok(response);
    }
    let conn = db::open(&config.db)?;
    let user = conn
        .query_row(
            &format!("SELECT {} FROM users WHERE username=? COLLATE NOCASE", LoginUser::COLUMNS),
            params![username],
            LoginUser::from_row,
        )
        .optional()?;
    let Some(user) = user else {
        // Pay the same normal KDF cost as an existing account, not an early
        // database-only return that discloses account existence by timing.
        let _ = security::password_hash(&req.password);
        failed(&key, timestamp);
        return Ok(v2_error("invalid-credentials", StatusCode::UNAUTHORIZED));
    };
    let setup = user.username.eq_ignore_ascii_case("admin")
        && (user.state == "password_change_required" || user.must_change_password);
    let capability = headers
        .get("x-nas-bootstrap-token")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty())
        .unwrap_or(&req.bootstrap_token);
    if setup && capability.is_empty() {
        return Ok(v2_error("bootstrap-token-required", StatusCode::UNAUTHORIZED));
    }
    let bootstrap_ok = !setup
        || (!config.bootstrap_token.is_empty()
            && capability.as_bytes().ct_eq(config.bootstrap_token.as_bytes()).into());
    if !bootstrap_ok
        || !security::verify_account_password(&req.password, &user.password_verifier)
        || matches!(user.state.as_str(), "disabled" | "retired")
    {
        failed(&key, timestamp);
        return Ok(v2_error("invalid-credentials", StatusCode::UNAUTHORIZED));
    }
    let cookies = parse_cookies(headers);
    let supplied = supplied_device(&cookies, &user.id);
    let trusted = registered_device(config, &user.id, &supplied)?.is_some();
    let credential = conn
        .query_row(
            "SELECT totp_secret,totp_key_version,totp_last_counter FROM security_credentials WHERE user_id=?",
            params![user.id],
            |r| Ok((r.get::<_, Option<Vec<u8>>>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, i64>(2)?)),
        )
        .optional()?;
    if let Some((Some(blob), version, last)) = credential {
        if !trusted {
            let secret = match unprotect_totp(config, &blob, version) {
                Ok(v) => v,
                Err(_) => return Ok(v2_error("two-factor-unavailable", StatusCode::SERVICE_UNAVAILABLE)),
            };
            if let Some(counter) = verify_totp_code(&secret, &req.totp_code, last) {
                if !consume_totp_counter(&conn, &user.id, &blob, counter)? {
                    return Ok(v2_error("two-factor-replayed", StatusCode::UNAUTHORIZED));
                };
            } else {
                let recovery = req.recovery_code.trim().to_ascii_lowercase();
                let mut matched = None;
                let mut stmt = conn.prepare("SELECT code_hash FROM recovery_codes WHERE user_id=? AND used=0")?;
                let rows = stmt.query_map(params![user.id], |r| r.get::<_, String>(0))?;
                for row in rows {
                    let hash = row?;
                    if !recovery.is_empty() && security::verify_password(&recovery, &hash) {
                        matched = Some(hash);
                        break;
                    }
                }
                if let Some(hash) = matched {
                    if !consume_recovery_code(&conn, &user.id, &hash)? {
                        return Ok(v2_error("two-factor-replayed", StatusCode::UNAUTHORIZED));
                    };
                    audit(&conn, Some(&user.id), "security.recovery.used", "")?;
                } else {
                    let supplied_factor = !req.totp_code.trim().is_empty() || !recovery.is_empty();
                    if supplied_factor {
                        audit(
                            &conn,
                            Some(&user.id),
                            "security.totp.failed",
                            &remote_ip(peer, headers, config).to_string(),
                        )?;
                        failed(&key, timestamp);
                    }
                    return Ok(v2_error_details(
                        "two-factor-required",
                        StatusCode::UNAUTHORIZED,
                        json!({"challenge":"totp-or-recovery"}),
                    ));
                }
            }
        }
    }
    if security::password_needs_rehash(&user.password_verifier) {
        // Compare-and-swap: a password changed while this request ran must win.
        conn.execute(
            "UPDATE users SET password_verifier=? WHERE id=? AND password_verifier=?",
            params![security::password_hash(&req.password), user.id, user.password_verifier],
        )?;
    }
    clear_failed(&key);
    let expired = password_expired(config, &user);
    if expired {
        conn.execute(
            "UPDATE users SET must_change_password=1,state='password_change_required' WHERE id=? AND state='active'",
            params![user.id],
        )?;
        audit(&conn, Some(&user.id), "security.password.expired", "")?;
    }
    conn.execute("UPDATE users SET last_seen=? WHERE id=?", params![timestamp, user.id])?;
    let restricted = expired || user.state == "password_change_required" || user.must_change_password;
    let user_agent = headers.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or("");
    let device = ensure_device(config, &user.id, &supplied, user_agent, &client_instance(headers))?;
    let (sid, csrf) = make_session(config, &user, restricted, &device)?;
    conn.execute(
        "UPDATE sessions SET reauthenticated=? WHERE id=? AND user_id=? AND revoked=0",
        params![timestamp, sid, user.id],
    )?;
    audit(&conn, Some(&user.id), "login", &remote_ip(peer, headers, config).to_string())?;
    let secure =
        headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("https"));
    let secure_attr = if secure { "; Secure" } else { "" };
    let body = json!({"csrf":csrf,"user":user.username,"restricted":restricted});
    let mut response = (StatusCode::OK, Json(body)).into_response();
    apply_common_headers(response.headers_mut());
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&login_cookie(
            session_cookie_name(secure),
            &sid,
            req.remember,
            config.session_ttl,
            true,
            secure,
        ))?,
    );
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&login_cookie("nas_csrf", &csrf, req.remember, config.session_ttl, false, secure))?,
    );
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&format!(
            "{}={device}; Max-Age={}; HttpOnly; SameSite=Strict; Path=/{secure_attr}",
            device_cookie_name(&user.id),
            config.device_ttl
        ))?,
    );
    Ok(response)
}

pub(crate) fn external_password_session(
    config: &Config,
    peer: SocketAddr,
    headers: &HeaderMap,
    user: &LoginUser,
    remember: bool,
    totp_code: &str,
    recovery_code: &str,
    key: &str,
) -> Result<Response> {
    if user.guest || user.state != "active" || user.must_change_password {
        return Ok(v2_error("invalid-credentials", StatusCode::UNAUTHORIZED));
    }
    let timestamp = now();
    let conn = db::open(&config.db)?;
    let cookies = parse_cookies(headers);
    let supplied = supplied_device(&cookies, &user.id);
    let trusted = registered_device(config, &user.id, &supplied)?.is_some();
    let credential = conn
        .query_row(
            "SELECT totp_secret,totp_key_version,totp_last_counter FROM security_credentials WHERE user_id=?",
            params![user.id],
            |r| Ok((r.get::<_, Option<Vec<u8>>>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, i64>(2)?)),
        )
        .optional()?;
    if let Some((Some(blob), version, last)) = credential {
        if !trusted {
            let secret = match unprotect_totp(config, &blob, version) {
                Ok(value) => value,
                Err(_) => return Ok(v2_error("two-factor-unavailable", StatusCode::SERVICE_UNAVAILABLE)),
            };
            if let Some(counter) = verify_totp_code(&secret, totp_code, last) {
                if !consume_totp_counter(&conn, &user.id, &blob, counter)? {
                    return Ok(v2_error("two-factor-replayed", StatusCode::UNAUTHORIZED));
                };
            } else {
                let recovery = recovery_code.trim().to_ascii_lowercase();
                let mut matched = None;
                let mut stmt = conn.prepare("SELECT code_hash FROM recovery_codes WHERE user_id=? AND used=0")?;
                let rows = stmt.query_map(params![user.id], |r| r.get::<_, String>(0))?;
                for row in rows {
                    let hash = row?;
                    if !recovery.is_empty() && security::verify_password(&recovery, &hash) {
                        matched = Some(hash);
                        break;
                    }
                }
                if let Some(hash) = matched {
                    if !consume_recovery_code(&conn, &user.id, &hash)? {
                        return Ok(v2_error("two-factor-replayed", StatusCode::UNAUTHORIZED));
                    };
                    audit(&conn, Some(&user.id), "security.recovery.used", "")?;
                } else {
                    let supplied_factor = !totp_code.trim().is_empty() || !recovery.is_empty();
                    if supplied_factor {
                        audit(
                            &conn,
                            Some(&user.id),
                            "security.totp.failed",
                            &remote_ip(peer, headers, config).to_string(),
                        )?;
                        failed(key, timestamp);
                    }
                    return Ok(v2_error_details(
                        "two-factor-required",
                        StatusCode::UNAUTHORIZED,
                        json!({"challenge":"totp-or-recovery"}),
                    ));
                }
            }
        }
    }
    clear_failed(key);
    conn.execute("UPDATE users SET last_seen=? WHERE id=?", params![timestamp, user.id])?;
    let ua = headers.get("user-agent").and_then(|value| value.to_str().ok()).unwrap_or("");
    let device = ensure_device(config, &user.id, &supplied, ua, &client_instance(headers))?;
    let (sid, csrf) = make_session(config, user, false, &device)?;
    conn.execute(
        "UPDATE sessions SET reauthenticated=? WHERE id=? AND user_id=? AND revoked=0",
        params![timestamp, sid, user.id],
    )?;
    audit(&conn, Some(&user.id), "login.ldap", &remote_ip(peer, headers, config).to_string())?;
    let secure = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("https"));
    let secure_attr = if secure { "; Secure" } else { "" };
    let mut response =
        (StatusCode::OK, Json(json!({"csrf":csrf,"user":user.username,"restricted":false,"identity_provider":"ldap"})))
            .into_response();
    apply_common_headers(response.headers_mut());
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&login_cookie(
            session_cookie_name(secure),
            &sid,
            remember,
            config.session_ttl,
            true,
            secure,
        ))?,
    );
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&login_cookie("nas_csrf", &csrf, remember, config.session_ttl, false, secure))?,
    );
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&format!(
            "{}={device}; Max-Age={}; HttpOnly; SameSite=Strict; Path=/{secure_attr}",
            device_cookie_name(&user.id),
            config.device_ttl
        ))?,
    );
    Ok(response)
}

pub fn guest_login(config: &Config, peer: SocketAddr, headers: &HeaderMap) -> Result<Response> {
    let timestamp = now();
    let ip = remote_ip(peer, headers, config);
    let key = format!("{}\0guest", ip);
    if !security_budget(config, "guest-login-peer", &ip.to_string(), 20, 300)? {
        let mut response = v2_error("login-throttled", StatusCode::TOO_MANY_REQUESTS);
        response.headers_mut().insert("retry-after", HeaderValue::from_static("300"));
        return Ok(response);
    }
    let conn = db::open(&config.db)?;
    let enabled = conn
        .query_row("SELECT value FROM settings WHERE name='guest_access'", [], |r| r.get::<_, String>(0))
        .optional()?
        .is_some_and(|v| v == "1");
    if !enabled {
        return Ok(v2_error("guest-access-disabled", StatusCode::FORBIDDEN));
    }
    let mut user = conn
        .query_row(&format!("SELECT {} FROM users WHERE username='guest'", LoginUser::COLUMNS), [], LoginUser::from_row)
        .optional()?;
    if user.is_none() {
        let id = uuid::Uuid::new_v4().to_string();
        let pw = security::random_token(32);
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created,guest) VALUES(?,'guest','user',?,0,'active',0,0,?,1)",params![id,security::password_hash(&pw),timestamp])?;
        fs::create_dir_all(config.root.join("homes").join(&id))?;
        user = Some(conn.query_row(
            &format!("SELECT {} FROM users WHERE id=?", LoginUser::COLUMNS),
            params![id],
            LoginUser::from_row,
        )?)
    }
    let user = user.unwrap();
    let cookies = parse_cookies(headers);
    let supplied = supplied_device(&cookies, &user.id);
    let ua = headers.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or("");
    let device = ensure_device(config, &user.id, &supplied, ua, &client_instance(headers))?;
    let (sid, csrf) = make_session(config, &user, false, &device)?;
    audit(&conn, Some(&user.id), "login.guest", &ip.to_string())?;
    clear_failed(&key);
    let secure =
        headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("https"));
    let secure_attr = if secure { "; Secure" } else { "" };
    let mut response=(StatusCode::OK,Json(json!({"request_id":hex::encode(rand::random::<[u8;8]>()),"v":1,"csrf":csrf,"user":user.username,"guest":true}))).into_response();
    apply_common_headers(response.headers_mut());
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&login_cookie(
            session_cookie_name(secure),
            &sid,
            true,
            config.session_ttl,
            true,
            secure,
        ))?,
    );
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&format!(
            "nas_csrf={csrf}; Max-Age={}; SameSite=Strict; Path=/{secure_attr}",
            config.session_ttl
        ))?,
    );
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&format!(
            "{}={device}; Max-Age={}; HttpOnly; SameSite=Strict; Path=/{secure_attr}",
            device_cookie_name(&user.id),
            config.device_ttl
        ))?,
    );
    Ok(response)
}

pub fn authenticate(
    config: &Config,
    headers: &HeaderMap,
    csrf_required: bool,
    files: bool,
    path: &str,
) -> Result<SessionUser, Response> {
    if csrf_required && lifecycle::require_writable(config).is_err() {
        return Err(v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE));
    }
    let sid = session_id(headers);
    let conn =
        db::open_readonly(&config.db).map_err(|_| v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR))?;
    let row=conn.prepare_cached("SELECT u.id,u.username,u.role,u.state,u.quota_bytes,u.must_change_password,u.session_epoch,u.guest,u.created,COALESCE(u.password_changed,0),COALESCE(u.privacy_mode,0),COALESCE(u.display_name,''),COALESCE(u.email,''),COALESCE(u.timezone,''),COALESCE(u.locale,''),s.csrf,s.expires,s.epoch,s.revoked,s.restricted,COALESCE(s.device_id,'') FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.id=?")
        .map_err(|_|v2_error("internal-error",StatusCode::INTERNAL_SERVER_ERROR))?
        .query_row(params![sid],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,i64>(4)?,r.get::<_,i64>(5)?,r.get::<_,i64>(6)?,r.get::<_,i64>(7)?,r.get::<_,i64>(8)?,r.get::<_,i64>(9)?,r.get::<_,i64>(10)?,r.get::<_,String>(11)?,r.get::<_,String>(12)?,r.get::<_,String>(13)?,r.get::<_,String>(14)?,r.get::<_,String>(15)?,r.get::<_,i64>(16)?,r.get::<_,i64>(17)?,r.get::<_,i64>(18)?,r.get::<_,i64>(19)?,r.get::<_,String>(20)?))).optional().map_err(|_|v2_error("internal-error",StatusCode::INTERNAL_SERVER_ERROR))?;
    let Some((
        id,
        username,
        role,
        state,
        quota,
        must_change,
        session_epoch,
        guest,
        created,
        password_changed,
        privacy,
        display_name,
        email,
        timezone,
        locale,
        csrf,
        expires,
        epoch,
        revoked,
        restricted,
        device_id,
    )) = row
    else {
        return Err(v2_error("authentication-required", StatusCode::UNAUTHORIZED));
    };
    if revoked != 0 || expires < now() || epoch != session_epoch || matches!(state.as_str(), "disabled" | "retired") {
        return Err(v2_error("authentication-required", StatusCode::UNAUTHORIZED));
    }
    if csrf_required
        && headers
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .map_or(true, |v| !bool::from(v.as_bytes().ct_eq(csrf.as_bytes())))
    {
        return Err(v2_error("csrf-invalid", StatusCode::FORBIDDEN));
    }
    if files && (restricted != 0 || must_change != 0 || state == "password_change_required") {
        return Err(v2_error("password-change-required", StatusCode::FORBIDDEN));
    }
    if guest != 0 && !guest_may_call(path) {
        return Err(v2_error("guest-scope-forbidden", StatusCode::FORBIDDEN));
    }
    if role == "admin"
        && path.starts_with("/api/v2/admin/")
        && !(path == "/api/v2/admin/security/mfa-policy" && !csrf_required)
        && admin_mfa_missing(&conn, &id).map_err(|_| v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR))?
    {
        return Err(v2_error("admin-mfa-required", StatusCode::FORBIDDEN));
    }
    Ok(SessionUser {
        id,
        username,
        role,
        state,
        quota_bytes: quota,
        must_change_password: must_change != 0,
        session_epoch,
        guest: guest != 0,
        created,
        password_changed,
        privacy_mode: privacy != 0,
        csrf,
        sid,
        restricted: restricted != 0,
        device_id,
        display_name,
        email,
        timezone,
        locale,
    })
}

/// Administrators must hold a strong factor (TOTP or passkey) before using admin
/// APIs when the admin_mfa_required setting is on. New installs turn it on.
pub(crate) fn admin_mfa_missing(conn: &rusqlite::Connection, user_id: &str) -> rusqlite::Result<bool> {
    let required = conn
        .query_row("SELECT value FROM settings WHERE name='admin_mfa_required'", [], |r| r.get::<_, String>(0))
        .optional()?
        .is_some_and(|v| v == "1");
    if !required {
        return Ok(false);
    }
    let present:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM security_credentials WHERE user_id=?1 AND totp_secret IS NOT NULL) OR EXISTS(SELECT 1 FROM passkeys WHERE user_id=?1 AND revoked=0)",params![user_id],|r|r.get(0))?;
    Ok(!present)
}

/// Whether an account's own password may open a protocol that cannot ask for a second
/// factor (WebDAV, CalDAV, CardDAV). When it may not, only a password made for that
/// protocol works, which takes a full sign-in to create.
pub(crate) fn password_alone_allowed(conn: &rusqlite::Connection, user_id: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM security_credentials WHERE user_id=?1 AND totp_secret IS NOT NULL) AND NOT EXISTS(SELECT 1 FROM users JOIN settings ON settings.name='admin_mfa_required' AND settings.value='1' WHERE users.id=?1 AND users.role='admin')",
        params![user_id],
        |r| r.get(0),
    )
}

pub fn issue_upload_token(config: &Config, user: &SessionUser, requested_ttl: i64) -> Result<Value> {
    if config.upload_public_base.is_empty() {
        return Ok(json!({"v":1,"enabled":false}));
    }
    let now = now();
    let conn = db::open(&config.db)?;
    let session_expires: i64 = conn.query_row(
        "SELECT expires FROM sessions WHERE id=? AND user_id=? AND revoked=0",
        params![user.sid, user.id],
        |r| r.get(0),
    )?;
    let ttl = requested_ttl.clamp(300, 3600);
    let exp = (now + ttl).min(session_expires);
    if exp <= now {
        bail!("authentication-required")
    }
    let mut tag_data = b"shnas/upload-session-tag/v1\0".to_vec();
    tag_data.extend_from_slice(user.sid.as_bytes());
    let stag = URL_SAFE_NO_PAD.encode(security::hmac_sha256(config.secret.as_ref().as_slice(), &tag_data));
    let claims = UploadTokenClaims {
        v: 1,
        uid: user.id.clone(),
        stag,
        dev: user.device_id.clone(),
        exp,
        nonce: security::random_token(18),
    };
    let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims)?);
    let mut signed = b"shnas/upload-token/v1\0".to_vec();
    signed.extend_from_slice(encoded.as_bytes());
    let signature = URL_SAFE_NO_PAD.encode(security::hmac_sha256(config.secret.as_ref().as_slice(), &signed));
    let token = format!("u1.{encoded}.{signature}");
    Ok(
        json!({"v":1,"enabled":true,"token":token,"expires":exp,"upload_base":config.upload_public_base.as_str(),"protocol":1}),
    )
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get("authorization")?.to_str().ok()?;
    let mut parts = raw.splitn(2, ' ');
    let scheme = parts.next()?;
    let token = parts.next()?.trim();
    if scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() { Some(token) } else { None }
}

fn authenticate_upload_token(config: &Config, headers: &HeaderMap, path: &str) -> Result<SessionUser, Response> {
    if config.upload_public_base.is_empty() {
        return Err(v2_error("direct-upload-disabled", StatusCode::UNAUTHORIZED));
    }
    let token = bearer(headers).ok_or_else(|| v2_error("authentication-required", StatusCode::UNAUTHORIZED))?;
    let parts = token.split('.').collect::<Vec<_>>();
    if parts.len() != 3 || parts[0] != "u1" {
        return Err(v2_error("upload-token-invalid", StatusCode::UNAUTHORIZED));
    }
    let mut signed = b"shnas/upload-token/v1\0".to_vec();
    signed.extend_from_slice(parts[1].as_bytes());
    let expected = URL_SAFE_NO_PAD.encode(security::hmac_sha256(config.secret.as_ref().as_slice(), &signed));
    if !bool::from(expected.as_bytes().ct_eq(parts[2].as_bytes())) {
        return Err(v2_error("upload-token-invalid", StatusCode::UNAUTHORIZED));
    }
    let raw =
        URL_SAFE_NO_PAD.decode(parts[1]).map_err(|_| v2_error("upload-token-invalid", StatusCode::UNAUTHORIZED))?;
    let claims: UploadTokenClaims =
        serde_json::from_slice(&raw).map_err(|_| v2_error("upload-token-invalid", StatusCode::UNAUTHORIZED))?;
    let now = now();
    if claims.v != 1 || claims.exp <= now || claims.exp > now + 3700 || claims.nonce.len() < 16 {
        return Err(v2_error("upload-token-expired", StatusCode::UNAUTHORIZED));
    }
    let conn = db::open(&config.db).map_err(|_| v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR))?;
    let candidates = {
        let mut stmt=conn.prepare("SELECT s.id FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.user_id=? AND COALESCE(s.device_id,'')=? AND s.revoked=0 AND s.expires>? AND s.epoch=u.session_epoch AND u.state NOT IN ('disabled','retired')").map_err(|_|v2_error("internal-error",StatusCode::INTERNAL_SERVER_ERROR))?;
        stmt.query_map(params![claims.uid, claims.dev, now], |r| r.get::<_, String>(0))
            .map_err(|_| v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR))?
            .filter_map(Result::ok)
            .collect::<Vec<_>>()
    };
    drop(conn);
    let mut matched = None;
    for sid in candidates {
        let mut tag_data = b"shnas/upload-session-tag/v1\0".to_vec();
        tag_data.extend_from_slice(sid.as_bytes());
        let tag = URL_SAFE_NO_PAD.encode(security::hmac_sha256(config.secret.as_ref().as_slice(), &tag_data));
        if bool::from(tag.as_bytes().ct_eq(claims.stag.as_bytes())) {
            matched = Some(sid);
            break;
        }
    }
    let Some(sid) = matched else { return Err(v2_error("upload-token-invalid", StatusCode::UNAUTHORIZED)) };
    let mut synthetic = HeaderMap::new();
    let cookie = HeaderValue::from_str(&format!("nas_session={sid}"))
        .map_err(|_| v2_error("upload-token-invalid", StatusCode::UNAUTHORIZED))?;
    synthetic.insert("cookie", cookie);
    let user = authenticate(config, &synthetic, false, true, path)?;
    if user.id != claims.uid || user.device_id != claims.dev {
        return Err(v2_error("upload-token-invalid", StatusCode::UNAUTHORIZED));
    }
    Ok(user)
}

pub fn authenticate_upload(
    config: &Config,
    headers: &HeaderMap,
    csrf_required: bool,
    path: &str,
) -> Result<SessionUser, Response> {
    if csrf_required && lifecycle::require_writable(config).is_err() {
        return Err(v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE));
    }
    if bearer(headers).is_some() {
        authenticate_upload_token(config, headers, path)
    } else {
        authenticate(config, headers, csrf_required, true, path)
    }
}

fn guest_may_call(path: &str) -> bool {
    const EXACT: &[&str] = &[
        "/api/v2/me",
        "/api/v2/logout",
        "/api/v2/capabilities",
        "/api/v2/security/policy",
        "/api/v2/shared/policy",
        "/api/v2/files/list",
        "/api/v2/files/download",
        "/api/v2/files/download-ticket",
        "/api/v2/files/preview",
        "/api/v2/files/thumbnail",
        "/api/v2/files/document",
        "/api/v2/files/archive",
        "/api/v2/files/archive-list",
        "/api/v2/files/archive-member",
        "/api/v2/files/guest-edit",
        "/api/v2/files/office-session",
        "/api/v2/files/office-save-as",
        "/api/v2/files/office-convert-save",
        "/api/v2/files/hwp-session",
        "/api/v2/files/text-session",
        "/api/v2/files/hwp-content",
        "/api/v2/files/text-content",
        "/api/v2/files/hwp-save",
        "/api/v2/files/text-save",
        "/api/v2/files/hwp-save-as",
        "/api/v2/files/text-save-as",
        "/api/v2/files/delete",
        "/api/v2/files/mkdir",
        "/api/v2/files/rename",
        "/api/v2/files/move",
        "/api/v2/storage",
        "/api/v2/info",
        "/api/v2/version",
        "/api/v2/trash",
        "/api/v2/upload-token",
        "/api/v2/uploads/resumable",
        "/api/v2/uploads/resumable/complete",
        "/api/v2/uploads/conflicts",
    ];
    EXACT.contains(&path)
        || path.starts_with("/api/v2/uploads/resumable/")
        || path.starts_with("/api/v2/uploads/conflicts/")
}

pub fn scope_root(config: &Config, user: &SessionUser, scope: &str) -> Result<std::path::PathBuf> {
    let conn = db::open_readonly(&config.db)?;
    scope_root_checked(&conn, config, user, scope, false)
}

pub fn scope_write_root(config: &Config, user: &SessionUser, scope: &str) -> Result<std::path::PathBuf> {
    let conn = db::open_readonly(&config.db)?;
    scope_root_checked(&conn, config, user, scope, true)
}

/// A single current-principal and current-grant decision shared by web, DAV,
/// sync, and delegated links. It does not create or upgrade a login session.
pub fn scope_root_checked(
    conn: &rusqlite::Connection,
    config: &Config,
    user: &SessionUser,
    scope: &str,
    write: bool,
) -> Result<std::path::PathBuf> {
    let root = scope_root_authorized(conn, config, user, scope, write)?;
    crate::namespace_move::resolve_root(
        conn,
        config,
        &crate::content_identity::namespace(&user.id, scope),
        &root,
        write,
    )
}

/// The best right a person has in a team folder: `read`, `write`, `manage` or none.
pub fn team_access(conn: &rusqlite::Connection, folder: &str, user_id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT CASE WHEN f.created_by=?1 THEN 'manage' ELSE (SELECT access FROM folder_grants g WHERE g.folder_id=f.id AND ((g.subject_kind='user' AND g.subject_id=?1) OR (g.subject_kind='group' AND g.subject_id IN (SELECT group_id FROM group_members WHERE user_id=?1))) ORDER BY CASE access WHEN 'manage' THEN 3 WHEN 'write' THEN 2 ELSE 1 END DESC LIMIT 1) END FROM team_folders f WHERE f.id=?2",
            params![user_id, folder],
            |r| r.get(0),
        )
        .optional()?
        .flatten())
}

/// Current principal/ACL decision without applying a namespace's I/O barrier.
/// Only privileged migration recovery uses this independently: it must validate
/// its own signed policy, generation and target identity before storage access.
/// Ordinary file APIs must use scope_root_checked/scope_root/scope_write_root.
pub fn scope_root_authorized(
    conn: &rusqlite::Connection,
    config: &Config,
    user: &SessionUser,
    scope: &str,
    write: bool,
) -> Result<std::path::PathBuf> {
    let current: Option<(String, bool)> = conn
        .query_row(
            "SELECT role,guest FROM users WHERE id=? AND state='active' AND must_change_password=0 AND session_epoch=?",
            params![user.id, user.session_epoch],
            |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
        )
        .optional()?;
    let (role, guest) = current.context("forbidden")?;
    if guest != user.guest {
        bail!("forbidden")
    }
    if guest {
        if scope != "shared" {
            bail!("guest-scope-forbidden")
        }
        let enabled: bool =
            conn.query_row("SELECT EXISTS(SELECT 1 FROM settings WHERE name='guest_access' AND value='1')", [], |r| {
                r.get(0)
            })?;
        if !enabled {
            bail!("guest-access-disabled")
        }
    }
    let root = if scope == "home" {
        config.root.join("homes").join(&user.id)
    } else if scope == "shared" {
        config.root.join("shared")
    } else if let Some(uid) = scope.strip_prefix("home:") {
        if role != "admin" {
            bail!("forbidden")
        };
        let exists: i64 = conn.query_row("SELECT count(*) FROM users WHERE id=?", params![uid], |r| r.get(0))?;
        if exists == 0 {
            bail!("user-not-found")
        };
        config.root.join("homes").join(uid)
    } else if let Some(folder) = scope.strip_prefix("team:") {
        let access = team_access(conn, folder, &user.id)?;
        if !matches!(access.as_deref(), Some("read" | "write" | "manage"))
            || (write && !matches!(access.as_deref(), Some("write" | "manage")))
        {
            bail!("forbidden")
        };
        let storage: String =
            conn.query_row("SELECT storage FROM team_folders WHERE id=?", params![folder], |r| r.get(0))?;
        config.root.join("teams").join(storage)
    } else {
        bail!("forbidden")
    };
    let homes = config.root.join("homes");
    if root.starts_with(&homes) {
        let exists: i64 = conn.query_row(
            "SELECT count(*) FROM users WHERE id=?",
            params![root.file_name().and_then(|v| v.to_str()).unwrap_or("")],
            |r| r.get(0),
        )?;
        if exists == 0 {
            bail!("user-not-found")
        }
    }
    Ok(root)
}

pub fn totp_available(config: &Config) -> bool {
    totp_keyring(config).is_ok()
}

pub fn protect_totp(config: &Config, secret: &[u8], key_version: Option<i64>) -> Result<(Vec<u8>, i64)> {
    let keys = totp_keyring(config)?;
    let version = key_version.unwrap_or(config.totp_active_version);
    let key = keys.get(&version).context("totp-key-unavailable")?;
    let nonce: [u8; 12] = rand::random();
    let mut version_bytes = [0u8; 4];
    version_bytes.copy_from_slice(&(version as u32).to_be_bytes());
    let mut aad = b"shNAS-totp-v2\0".to_vec();
    aad.extend_from_slice(&version_bytes);
    let cipher = Aes256Gcm::new_from_slice(key)?;
    let encrypted = cipher
        .encrypt(&Nonce::from(nonce), Payload { msg: secret, aad: &aad })
        .map_err(|_| anyhow::anyhow!("totp-secret-invalid"))?;
    let mut out = Vec::with_capacity(1 + 4 + 12 + encrypted.len());
    out.push(2);
    out.extend_from_slice(&version_bytes);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&encrypted);
    Ok((out, version))
}

pub fn recovery_codes() -> Vec<String> {
    (0..10)
        .map(|_| format!("{}-{}", hex::encode(rand::random::<[u8; 4]>()), hex::encode(rand::random::<[u8; 4]>())))
        .collect()
}

pub fn capabilities(config: &Config) -> Result<Value> {
    let conn = db::open(&config.db)?;
    let mut features = HashMap::new();
    let mut stmt = conn.prepare("SELECT name,enabled FROM feature_flags")?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0)))? {
        let (k, v) = row?;
        features.insert(k, v);
    }
    let totp = totp_keyring(config).is_ok();
    let preview = std::env::var("NAS_DOCRENDER_URL").is_ok();
    let editing = std::env::var("NAS_OFFICE_PUBLIC_URL").is_ok()
        && std::env::var("NAS_OFFICE_JWT_SECRET").is_ok()
        && std::env::var("NAS_OFFICE_CALLBACK_BASE").is_ok();
    Ok(
        json!({"v":1,"capabilities":{"media":*features.get("media").unwrap_or(&false),"resumable_upload":*features.get("resumable_upload").unwrap_or(&false),"notifications":true,"comments":true,"mentions":true,"totp":totp,"oidc":config.oidc.is_some(),"ldap":config.ldap.is_some(),"sync_tokens":true,"fulltext_search":true,"calendar":*features.get("pim").unwrap_or(&false),"contacts":*features.get("pim").unwrap_or(&false),"federation":*features.get("federation").unwrap_or(&false),"document_preview":preview,"document_editing":editing}}),
    )
}

#[cfg(test)]
mod device_identity_tests {
    use super::*;
    use crate::config::Config;
    use std::{fs, net::IpAddr, path::Path, sync::Arc};

    #[test]
    fn trusted_proxy_matches_cidr_entries_and_forwards_client_address() {
        let temporary = tempfile::tempdir().unwrap();
        let mut config = cfg(temporary.path());
        config.trusted_proxies = Arc::new(vec!["172.19.0.0/16".into(), "127.0.0.1".into()]);
        // A CIDR entry has to match, or every deployment behind a Docker bridge
        // silently attributes all traffic to the bridge gateway address.
        assert!(trusted_proxy(&config, "172.19.0.1".parse::<IpAddr>().unwrap()));
        assert!(trusted_proxy(&config, "172.19.7.9".parse::<IpAddr>().unwrap()));
        assert!(trusted_proxy(&config, "127.0.0.1".parse::<IpAddr>().unwrap()));
        assert!(!trusted_proxy(&config, "172.20.0.1".parse::<IpAddr>().unwrap()));
        assert!(!trusted_proxy(&config, "8.8.8.8".parse::<IpAddr>().unwrap()));

        let peer = "172.19.0.1:41000".parse::<std::net::SocketAddr>().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.7, 172.19.0.1"));
        assert_eq!(remote_ip(peer, &headers, &config), "203.0.113.7".parse::<IpAddr>().unwrap());

        // (X-Forwarded-For lines, CF-Connecting-IP, the visitor)
        for (forwarded, cloudflare, expected) in [
            // What a visitor made up stands before what the proxy added, or beside it.
            (vec!["198.51.100.1, 203.0.113.7"], None, "203.0.113.7"),
            (vec!["198.51.100.1", "203.0.113.7, 172.19.0.1"], None, "203.0.113.7"),
            (vec!["203.0.113.7"], Some("198.51.100.4"), "203.0.113.7"),
            (vec!["198.51.100.1, unknown"], None, "172.19.0.1"),
            // A Cloudflare Tunnel in front of a proxy that only reports the tunnel.
            (vec!["127.0.0.1"], Some("198.51.100.4"), "198.51.100.4"),
            (vec![], Some("198.51.100.4"), "198.51.100.4"),
            (vec!["2001:db8::7"], None, "2001:db8::7"),
            (vec![], None, "172.19.0.1"),
        ] {
            headers.clear();
            for line in &forwarded {
                headers.append("x-forwarded-for", HeaderValue::from_static(line));
            }
            if let Some(ip) = cloudflare {
                headers.insert("cf-connecting-ip", HeaderValue::from_static(ip));
            }
            let seen = remote_ip(peer, &headers, &config);
            assert_eq!(seen, expected.parse::<IpAddr>().unwrap(), "{forwarded:?} {cloudflare:?}");
        }

        // An untrusted peer must never be able to choose its own client address.
        let outside = "203.0.113.9:41000".parse::<std::net::SocketAddr>().unwrap();
        assert_eq!(remote_ip(outside, &headers, &config), "203.0.113.9".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn admin_mfa_policy_requires_a_strong_factor_only_when_enabled() {
        let (_tmp, config, user) = setup();
        let conn = db::open(&config.db).unwrap();
        assert!(!admin_mfa_missing(&conn, &user.id).unwrap());
        conn.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','1') ON CONFLICT(name) DO UPDATE SET value='1'",[]).unwrap();
        assert!(admin_mfa_missing(&conn, &user.id).unwrap());
        conn.execute(
            "INSERT INTO security_credentials(user_id,totp_secret,created) VALUES(?,x'00',1)",
            params![user.id],
        )
        .unwrap();
        assert!(!admin_mfa_missing(&conn, &user.id).unwrap());
    }

    #[test]
    fn a_subdomain_cannot_replace_the_https_session() {
        let with = |cookie: &str, proto: Option<&str>| {
            let mut headers = HeaderMap::new();
            headers.insert("cookie", cookie.parse().unwrap());
            if let Some(proto) = proto {
                headers.insert("x-forwarded-proto", proto.parse().unwrap());
            }
            session_id(&headers)
        };
        // Any subdomain can add `nas_session` for the parent domain; only the server can set the other one.
        for cookie in ["__Host-nas_session=mine; nas_session=planted", "nas_session=planted; __Host-nas_session=mine"] {
            assert_eq!(with(cookie, Some("https")), "mine");
            assert_eq!(with(cookie, None), "mine");
        }
        assert_eq!(with("nas_session=planted", Some("https")), "");
        assert_eq!(with("nas_session=home", None), "home");
        assert_eq!(with("nas_session=home", Some("http")), "home");
        assert_eq!(
            login_cookie(session_cookie_name(true), "abc", true, 60, true, true),
            "__Host-nas_session=abc; Max-Age=60; HttpOnly; SameSite=Strict; Path=/; Secure"
        );
    }

    #[test]
    fn remember_login_controls_cookie_persistence() {
        let transient = login_cookie("nas_session", "abc", false, 3600, true, true);
        assert!(!transient.contains("Max-Age="));
        assert!(transient.contains("HttpOnly"));
        assert!(transient.ends_with("; Secure"));
        let persistent = login_cookie("nas_session", "abc", true, 3600, true, true);
        assert!(persistent.contains("Max-Age=3600"));
        let csrf = login_cookie("nas_csrf", "xyz", false, 3600, false, true);
        assert!(!csrf.contains("HttpOnly"));
        assert!(!csrf.contains("Max-Age="));
    }

    fn cfg(root: &Path) -> Config {
        Config {
            root: root.to_path_buf(),
            db: root.join(".shnas.db"),
            static_root: root.join("web"),
            host: "127.0.0.1".parse::<IpAddr>().unwrap(),
            port: 0,
            secret: Arc::new(b"device-test-secret".to_vec()),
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
            upload_publish_attempts: 8,
            upload_public_base: Arc::new(String::new()),
            share_unlock_ttl: 1800,
            share_rate_limit: 5,
            share_failed_max_keys: 100,
            oidc: None,
            ldap: None,
        }
    }
    fn setup() -> (tempfile::TempDir, Config, LoginUser) {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = cfg(&root);
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created,password_changed) VALUES('user-1','tester','user','x',0,'active',0,0,1,1)",[]).unwrap();
        drop(conn);
        let user = LoginUser {
            id: "user-1".into(),
            username: "tester".into(),
            state: "active".into(),
            password_verifier: "x".into(),
            must_change_password: false,
            session_epoch: 0,
            guest: false,
            password_changed: 1,
        };
        (temporary, config, user)
    }

    #[test]
    fn successful_sign_in_upgrades_an_older_password_cost_and_a_failed_one_does_not() {
        let (_tmp, config, user) = setup();
        let old = security::legacy_password_hash("Correct-Horse!42");
        db::open(&config.db)
            .unwrap()
            .execute("UPDATE users SET password_verifier=? WHERE id=?", params![old, user.id])
            .unwrap();
        let stored = || {
            db::open(&config.db)
                .unwrap()
                .query_row("SELECT password_verifier,session_epoch FROM users WHERE id=?", params![user.id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                })
                .unwrap()
        };
        let login = |password: &str| {
            login_inner(
                &config,
                "127.0.0.1:4000".parse().unwrap(),
                &HeaderMap::new(),
                serde_json::from_value(json!({"username":"tester","password":password})).unwrap(),
            )
            .unwrap()
            .status()
        };
        assert_eq!(login("wrong"), StatusCode::UNAUTHORIZED);
        assert_eq!(stored().0, old, "a failed sign-in must not rewrite the verifier");
        assert_eq!(login("Correct-Horse!42"), StatusCode::OK);
        let (new, epoch) = stored();
        assert_ne!(new, old);
        assert!(!security::password_needs_rehash(&new));
        assert!(security::verify_password("Correct-Horse!42", &new));
        assert_eq!(epoch, user.session_epoch, "other sessions stay signed in");
        assert_eq!(login("Correct-Horse!42"), StatusCode::OK);
        assert_eq!(stored().0, new, "an up-to-date verifier is left alone");
    }

    #[test]
    fn guest_session_can_issue_a_token_that_remains_upload_scoped() {
        assert!(guest_may_call("/api/v2/upload-token"));
        assert!(guest_may_call("/api/v2/files/archive"));
        assert!(guest_may_call("/api/v2/files/download-ticket"));
        assert!(!guest_may_call("/api/v2/files/archive/private"));
        let (_tmp, mut config, user) = setup();
        config.upload_public_base = Arc::new("https://upload.example.test".into());
        let device = ensure_device(&config, &user.id, "", "test-agent", "guest-direct-upload-client").unwrap();
        let (sid, csrf) = make_session(&config, &user, false, &device).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE users SET guest=1 WHERE id=?", params![user.id]).unwrap();
        drop(conn);
        let guest = SessionUser {
            id: user.id,
            username: user.username,
            role: "user".into(),
            state: user.state,
            quota_bytes: 0,
            must_change_password: user.must_change_password,
            session_epoch: user.session_epoch,
            guest: true,
            created: 1,
            password_changed: user.password_changed,
            privacy_mode: false,
            csrf,
            sid,
            restricted: false,
            device_id: device,
            display_name: String::new(),
            email: String::new(),
            timezone: String::new(),
            locale: String::new(),
        };
        let issued = issue_upload_token(&config, &guest, 900).unwrap();
        assert_eq!(issued.get("enabled").and_then(Value::as_bool), Some(true));
        assert_eq!(issued.get("upload_base").and_then(Value::as_str), Some("https://upload.example.test"));
        let token = issued.get("token").and_then(Value::as_str).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("authorization", HeaderValue::from_str(&format!("Bearer {token}")).unwrap());
        let accepted = authenticate_upload(&config, &headers, false, "/api/v2/uploads/resumable").unwrap();
        assert!(accepted.guest);
        assert_eq!(accepted.id, guest.id);
        let denied = authenticate_upload(&config, &headers, false, "/api/v2/users").unwrap_err();
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        assert!(!guest_may_call("/api/v2/upload-token/extra"));
        config.upload_public_base = Arc::new(String::new());
        assert_eq!(issue_upload_token(&config, &guest, 900).unwrap()["enabled"], false);
        assert_eq!(
            authenticate_upload(&config, &headers, false, "/api/v2/uploads/resumable").unwrap_err().status(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[test]
    fn stable_client_instance_reuses_device_and_session() {
        let (_tmp, config, user) = setup();
        let ua = "Mozilla/5.0 Chrome/140 Linux";
        let first = ensure_device(&config, &user.id, "", ua, "client-installation-aaaaaaaa").unwrap();
        let second = ensure_device(&config, &user.id, "", ua, "client-installation-aaaaaaaa").unwrap();
        assert_eq!(first, second);
        let (sid1, _) = make_session(&config, &user, false, &first).unwrap();
        let (sid2, _) = make_session(&config, &user, false, &second).unwrap();
        assert_eq!(sid1, sid2);
        let conn = db::open(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM devices WHERE user_id=? AND revoked=0", params![user.id], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM sessions WHERE user_id=? AND revoked=0", params![user.id], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        drop(conn);
        let third = ensure_device(&config, &user.id, "", ua, "client-installation-bbbbbbbb").unwrap();
        assert_ne!(first, third)
    }

    #[test]
    fn client_instance_never_substitutes_for_trusted_device_cookie() {
        let (_tmp, config, user) = setup();
        let id = ensure_device(&config, &user.id, "", "Mozilla/5.0 Chrome/140 Linux", "client-installation-cccccccc")
            .unwrap();
        assert!(registered_device(&config, &user.id, "").unwrap().is_none());
        assert_eq!(registered_device(&config, &user.id, &id).unwrap().as_deref(), Some(id.as_str()));
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE devices SET last_seen=? WHERE id=?", params![now() - config.device_ttl - 1, id]).unwrap();
        drop(conn);
        assert!(registered_device(&config, &user.id, &id).unwrap().is_none())
    }

    #[test]
    fn authenticated_binding_consolidates_duplicate_legacy_devices() {
        let (_tmp, config, user) = setup();
        let ua = "Mozilla/5.0 Chrome/140 Linux";
        let old = ensure_device(&config, &user.id, "", ua, "").unwrap();
        let current = ensure_device(&config, &user.id, "", ua, "").unwrap();
        assert_ne!(old, current);
        let conn = db::open(&config.db).unwrap();
        let key = client_key(&config, &user.id, "client-installation-dddddddd").unwrap();
        conn.execute("UPDATE devices SET client_key=? WHERE id=?", params![key, old]).unwrap();
        drop(conn);
        let _ = make_session(&config, &user, false, &old).unwrap();
        let _ = make_session(&config, &user, false, &current).unwrap();
        assert!(bind_device_client_key(&config, &user.id, &current, ua, "client-installation-dddddddd").unwrap());
        let conn = db::open(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT revoked FROM devices WHERE id=?", params![old], |r| r.get::<_, i64>(0)).unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("SELECT revoked FROM devices WHERE id=?", params![current], |r| r.get::<_, i64>(0)).unwrap(),
            0
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM sessions WHERE device_id=? AND revoked=0", params![old], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        )
    }
    #[test]
    fn password_admission_blocks_ip_and_account_rotation_and_persists() {
        let (_tmp, config, _) = setup();
        let headers = HeaderMap::new();
        for n in 1..=10 {
            let peer = format!("198.51.100.{n}:4000").parse().unwrap();
            assert!(password_login_allowed(&config, peer, &headers, "  TARGET  ").unwrap());
        }
        assert!(!password_login_allowed(&config, "203.0.113.77:4000".parse().unwrap(), &headers, "target").unwrap());
        let peer = "192.0.2.99:4000".parse().unwrap();
        for n in 0..30 {
            assert!(password_login_allowed(&config, peer, &headers, &format!("different-{n}")).unwrap());
        }
        assert!(!password_login_allowed(&config, peer, &headers, "one-more").unwrap());
        let conn = db::open(&config.db).unwrap();
        let count: i64 = conn.query_row("SELECT count(*) FROM security_budgets", [], |r| r.get(0)).unwrap();
        assert!(count > 0);
        let mut q = conn.prepare("SELECT bucket FROM security_budgets").unwrap();
        for row in q.query_map([], |r| r.get::<_, String>(0)).unwrap() {
            let key = row.unwrap();
            assert_eq!(key.len(), 64);
            assert!(!key.contains("target"));
        }
    }

    #[tokio::test]
    async fn public_errors_do_not_echo_internal_diagnostics() {
        for raw in
            ["No such file or directory (os error 2)", "SELECT password_verifier FROM users", "/data/private/file"]
        {
            let response = v2_error(raw, StatusCode::NOT_FOUND);
            let bytes = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["error"]["code"], "internal-error");
            assert!(!String::from_utf8_lossy(&bytes).contains(raw));
        }
    }

    #[test]
    fn protocol_success_does_not_exhaust_shared_password_budgets() {
        let (_tmp, config, _) = setup();
        let headers = HeaderMap::new();
        let peer = "192.0.2.202:4100".parse().unwrap();
        for _ in 0..100 {
            password_protocol_admission(&config, peer, &headers, "dav-user").unwrap().unwrap().success().unwrap();
        }
        for _ in 0..10 {
            assert!(password_protocol_admission(&config, peer, &headers, "dav-user").unwrap().is_some());
        }
        assert!(password_protocol_admission(&config, peer, &headers, "DAV-USER").unwrap().is_none());
        assert!(
            !password_login_allowed(&config, "198.51.100.201:4100".parse().unwrap(), &headers, "dav-user").unwrap()
        );
    }

    #[test]
    fn protocol_refund_cannot_erase_a_new_window() {
        let (_tmp, config, _) = setup();
        let headers = HeaderMap::new();
        let peer = "192.0.2.203:4100".parse().unwrap();
        let attempt = password_protocol_admission(&config, peer, &headers, "window-user").unwrap().unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE security_budgets SET reset_at=reset_at+3600,hits=7", []).unwrap();
        attempt.success().unwrap();
        let min: i64 = conn.query_row("SELECT min(hits) FROM security_budgets", [], |r| r.get(0)).unwrap();
        assert_eq!(min, 7);
    }
}
