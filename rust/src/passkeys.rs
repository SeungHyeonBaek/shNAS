use crate::{auth, config::Config, db, security};
use anyhow::{bail, Context, Result};
use axum::{
    http::{HeaderMap, HeaderValue, StatusCode},
    response::Response,
};
use once_cell::sync::Lazy;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, net::SocketAddr, sync::Mutex};
use webauthn_rs::prelude::{
    Passkey, PasskeyAuthentication, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential, Url, Uuid, Webauthn, WebauthnBuilder,
};

const CHALLENGE_TTL: i64 = 300;
const RATE_WINDOW: i64 = 300;
const RATE_LIMIT: usize = 5;

struct PendingRegistration {
    user_id: String,
    expires: i64,
    state: PasskeyRegistration,
}
struct PendingAuthentication {
    user_id: String,
    expires: i64,
    state: PasskeyAuthentication,
}

static REGISTRATIONS: Lazy<Mutex<HashMap<String, PendingRegistration>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static AUTHENTICATIONS: Lazy<Mutex<HashMap<String, PendingAuthentication>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static FAILED: Lazy<Mutex<HashMap<String, Vec<i64>>>> = Lazy::new(|| Mutex::new(HashMap::new()));

fn build_webauthn(rp_id: &str, rp_origin: &str, android_origins: &str) -> Result<Webauthn> {
    if rp_id.is_empty() || rp_id.len() > 253 || rp_id.contains('/') || rp_id.contains(':') {
        bail!("passkey-config-invalid")
    }
    let origin = Url::parse(rp_origin).context("passkey-origin-invalid")?;
    if origin.scheme() != "https" || origin.host_str().is_none() {
        bail!("passkey-origin-invalid")
    }
    let mut builder = WebauthnBuilder::new(rp_id, &origin)
        .map_err(|_| anyhow::anyhow!("passkey-config-invalid"))?
        .rp_name("shNAS");
    for raw in android_origins.split(',').map(str::trim).filter(|v| !v.is_empty()) {
        if !raw.starts_with("android:apk-key-hash:") {
            bail!("passkey-android-origin-invalid")
        }
        let android = Url::parse(raw).context("passkey-android-origin-invalid")?;
        if android.scheme() != "android" {
            bail!("passkey-android-origin-invalid")
        }
        builder = builder.append_allowed_origin(&android);
    }
    builder.build().map_err(|_| anyhow::anyhow!("passkey-config-invalid"))
}

fn webauthn() -> Result<Webauthn> {
    let rp_id = std::env::var("NAS_PASSKEY_RP_ID").unwrap_or_else(|_| "shnas.cloud".into());
    let rp_origin = std::env::var("NAS_PASSKEY_ORIGIN").unwrap_or_else(|_| "https://shnas.cloud".into());
    let android = std::env::var("NAS_PASSKEY_ANDROID_ORIGINS").unwrap_or_default();
    build_webauthn(&rp_id, &rp_origin, &android)
}

fn user_uuid(user_id: &str) -> Uuid {
    if let Ok(value) = Uuid::parse_str(user_id) {
        return value;
    }
    let mut material = b"shNAS/passkey-user/v1\0".to_vec();
    material.extend_from_slice(user_id.as_bytes());
    let digest = Sha256::digest(material);
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

fn passkey_id(passkey: &Passkey) -> Result<String> {
    let value = serde_json::to_value(passkey.cred_id())?;
    value.as_str().map(ToOwned::to_owned).context("passkey-credential-id-invalid")
}

fn load_passkeys(conn: &Connection, user_id: &str) -> Result<Vec<(String, Passkey)>> {
    let mut stmt = conn.prepare(
        "SELECT id,credential_json FROM passkeys WHERE user_id=? AND revoked=0 ORDER BY created,id",
    )?;
    let rows = stmt.query_map(params![user_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, raw) = row?;
        let key: Passkey = serde_json::from_str(&raw).context("passkey-record-invalid")?;
        out.push((id, key));
    }
    Ok(out)
}

fn clean_pending(now: i64) {
    REGISTRATIONS.lock().unwrap_or_else(|p| p.into_inner()).retain(|_, v| v.expires > now);
    AUTHENTICATIONS.lock().unwrap_or_else(|p| p.into_inner()).retain(|_, v| v.expires > now);
}

fn rate_key(config: &Config, peer: SocketAddr, headers: &HeaderMap, username: &str) -> String {
    format!("{}\0{}", auth::remote_ip(peer, headers, config), username.to_ascii_lowercase())
}
fn throttled(key: &str, now: i64) -> bool {
    let mut map = FAILED.lock().unwrap_or_else(|p| p.into_inner());
    map.retain(|_, values| {
        values.retain(|at| now - *at < RATE_WINDOW);
        !values.is_empty()
    });
    map.get(key).is_some_and(|values| values.len() >= RATE_LIMIT)
}
fn record_failure(key: &str, now: i64) {
    let mut map = FAILED.lock().unwrap_or_else(|p| p.into_inner());
    let values = map.entry(key.to_owned()).or_default();
    values.retain(|at| now - *at < RATE_WINDOW);
    values.push(now);
}
fn clear_failure(key: &str) {
    FAILED.lock().unwrap_or_else(|p| p.into_inner()).remove(key);
}

fn recent_session(config: &Config, user: &auth::SessionUser) -> Result<()> {
    if user.guest || user.restricted || user.state != "active" {
        bail!("passkey-registration-forbidden")
    }
    let conn = db::open(&config.db)?;
    let reauthenticated: Option<i64> = conn
        .query_row(
            "SELECT reauthenticated FROM sessions WHERE id=? AND user_id=? AND revoked=0 AND expires>?",
            params![user.sid, user.id, auth::now()],
            |row| row.get(0),
        )
        .optional()?;
    if !reauthenticated.is_some_and(|at| at > 0 && auth::now().saturating_sub(at) <= 600) {
        bail!("passkey-recent-login-required")
    }
    Ok(())
}

fn error_response(error: anyhow::Error) -> Response {
    let code = error.to_string();
    let (status, public) = match code.as_str() {
        "invalid-passkey-dto" => (StatusCode::BAD_REQUEST, "invalid-passkey-dto"),
        "passkey-recent-login-required" => (StatusCode::FORBIDDEN, "passkey-recent-login-required"),
        "passkey-registration-forbidden" => (StatusCode::FORBIDDEN, "passkey-registration-forbidden"),
        "passkey-already-registered" => (StatusCode::CONFLICT, "passkey-already-registered"),
        "passkey-unavailable" => (StatusCode::UNAUTHORIZED, "passkey-unavailable"),
        "passkey-challenge-invalid" => (StatusCode::UNAUTHORIZED, "passkey-challenge-invalid"),
        "passkey-verification-failed" => (StatusCode::UNAUTHORIZED, "passkey-verification-failed"),
        "passkey-login-throttled" => (StatusCode::TOO_MANY_REQUESTS, "passkey-login-throttled"),
        _ => {
            eprintln!("passkey error: {error:#}");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal-error")
        }
    };
    auth::v2_error(public, status)
}

pub fn registration_start(config: &Config, headers: &HeaderMap) -> Response {
    let user = match auth::authenticate(config, headers, true, false, "/api/v2/passkeys/register/start") {
        Ok(user) => user,
        Err(response) => return response,
    };
    match registration_start_inner(config, &user) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => error_response(error),
    }
}

fn registration_start_inner(config: &Config, user: &auth::SessionUser) -> Result<Value> {
    recent_session(config, user)?;
    let conn = db::open(&config.db)?;
    let keys = load_passkeys(&conn, &user.id)?;
    let exclude = if keys.is_empty() {
        None
    } else {
        Some(keys.iter().map(|(_, key)| key.cred_id().clone()).collect())
    };
    let (challenge, state) = webauthn()?
        .start_passkey_registration(user_uuid(&user.id), &user.username, &user.username, exclude)
        .map_err(|_| anyhow::anyhow!("passkey-registration-failed"))?;
    let id = security::random_token(24);
    let now = auth::now();
    clean_pending(now);
    REGISTRATIONS.lock().unwrap_or_else(|p| p.into_inner()).insert(
        id.clone(),
        PendingRegistration { user_id: user.id.clone(), expires: now + CHALLENGE_TTL, state },
    );
    Ok(json!({"v":1,"challenge_id":id,"options":challenge.public_key,"expires":now+CHALLENGE_TTL}))
}

pub fn registration_finish(config: &Config, headers: &HeaderMap, body: &Value) -> Response {
    let user = match auth::authenticate(config, headers, true, false, "/api/v2/passkeys/register/finish") {
        Ok(user) => user,
        Err(response) => return response,
    };
    match registration_finish_inner(config, &user, body) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => error_response(error),
    }
}

fn registration_finish_inner(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    recent_session(config, user)?;
    if body.get("v").and_then(Value::as_i64) != Some(1) {
        bail!("invalid-passkey-dto")
    }
    let challenge_id = body.get("challenge_id").and_then(Value::as_str).unwrap_or("");
    if challenge_id.len() < 20 || challenge_id.len() > 128 {
        bail!("invalid-passkey-dto")
    }
    let pending = REGISTRATIONS
        .lock().unwrap_or_else(|p| p.into_inner())
        .remove(challenge_id)
        .context("passkey-challenge-invalid")?;
    if pending.user_id != user.id || pending.expires <= auth::now() {
        bail!("passkey-challenge-invalid")
    }
    let raw = body.get("credential").cloned().context("invalid-passkey-dto")?;
    let credential: RegisterPublicKeyCredential =
        serde_json::from_value(raw).map_err(|_| anyhow::anyhow!("invalid-passkey-dto"))?;
    let passkey = webauthn()?
        .finish_passkey_registration(&credential, &pending.state)
        .map_err(|_| anyhow::anyhow!("passkey-verification-failed"))?;
    let credential_id = passkey_id(&passkey)?;
    let label = body.get("label").and_then(Value::as_str).unwrap_or("Android").trim();
    let label = label.chars().take(64).collect::<String>();
    let passkey_json = serde_json::to_string(&passkey)?;
    let row_id = security::random_token(18);
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if tx.execute(
        "INSERT INTO passkeys(id,user_id,credential_id,credential_json,label,created,last_used,revoked) VALUES(?,?,?,?,?,?,0,0) ON CONFLICT(credential_id) DO NOTHING",
        params![row_id, user.id, credential_id, passkey_json, label, now],
    )? != 1 {
        bail!("passkey-already-registered")
    }
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'security.passkey.created','',?,?)",
        params![user.id, serde_json::to_string(&json!({"passkey_id":row_id,"label":label}))?, now],
    )?;
    tx.commit()?;
    Ok(json!({"v":1,"id":row_id,"label":label,"created":true}))
}

pub fn authentication_start(config: &Config, peer: SocketAddr, headers: &HeaderMap, body: &Value) -> Response {
    match authentication_start_inner(config, peer, headers, body) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => error_response(error),
    }
}

fn authentication_start_inner(config: &Config, peer: SocketAddr, headers: &HeaderMap, body: &Value) -> Result<Value> {
    if body.get("v").and_then(Value::as_i64) != Some(1) {
        bail!("invalid-passkey-dto")
    }
    let username = body.get("username").and_then(Value::as_str).unwrap_or("").trim();
    if username.is_empty() || username.len() > 128 {
        bail!("invalid-passkey-dto")
    }
    let now = auth::now();
    let key = rate_key(config, peer, headers, username);
    if throttled(&key, now) {
        bail!("passkey-login-throttled")
    }
    let conn = db::open(&config.db)?;
    let user_id: Option<String> = conn
        .query_row(
            "SELECT id FROM users WHERE username=? COLLATE NOCASE AND guest=0 AND state NOT IN ('disabled','retired')",
            params![username],
            |row| row.get(0),
        )
        .optional()?;
    let Some(user_id) = user_id else {
        record_failure(&key, now);
        bail!("passkey-unavailable")
    };
    let keys = load_passkeys(&conn, &user_id)?;
    if keys.is_empty() {
        record_failure(&key, now);
        bail!("passkey-unavailable")
    }
    let values = keys.iter().map(|(_, value)| value.clone()).collect::<Vec<_>>();
    let (challenge, state) = webauthn()?
        .start_passkey_authentication(&values)
        .map_err(|_| anyhow::anyhow!("passkey-unavailable"))?;
    let id = security::random_token(24);
    clean_pending(now);
    AUTHENTICATIONS.lock().unwrap_or_else(|p| p.into_inner()).insert(
        id.clone(),
        PendingAuthentication { user_id, expires: now + CHALLENGE_TTL, state },
    );
    Ok(json!({"v":1,"challenge_id":id,"options":challenge.public_key,"expires":now+CHALLENGE_TTL}))
}

pub fn authentication_finish(config: &Config, peer: SocketAddr, headers: &HeaderMap, body: &Value) -> Response {
    match authentication_finish_inner(config, peer, headers, body) {
        Ok(response) => response,
        Err(error) => error_response(error),
    }
}

fn authentication_finish_inner(config: &Config, peer: SocketAddr, headers: &HeaderMap, body: &Value) -> Result<Response> {
    if body.get("v").and_then(Value::as_i64) != Some(1) {
        bail!("invalid-passkey-dto")
    }
    let username = body.get("username").and_then(Value::as_str).unwrap_or("").trim();
    let challenge_id = body.get("challenge_id").and_then(Value::as_str).unwrap_or("");
    if username.is_empty() || username.len() > 128 || challenge_id.len() < 20 || challenge_id.len() > 128 {
        bail!("invalid-passkey-dto")
    }
    let now = auth::now();
    let rate = rate_key(config, peer, headers, username);
    if throttled(&rate, now) {
        bail!("passkey-login-throttled")
    }
    let pending = AUTHENTICATIONS
        .lock().unwrap_or_else(|p| p.into_inner())
        .remove(challenge_id)
        .context("passkey-challenge-invalid")?;
    if pending.expires <= now {
        record_failure(&rate, now);
        bail!("passkey-challenge-invalid")
    }
    let conn = db::open(&config.db)?;
    let user = conn
        .query_row(
            "SELECT id,username,role,state,password_verifier,quota_bytes,must_change_password,session_epoch,guest,created,COALESCE(password_changed,0) FROM users WHERE username=? COLLATE NOCASE",
            params![username],
            |r| Ok(auth::LoginUser {
                id:r.get(0)?, username:r.get(1)?, role:r.get(2)?, state:r.get(3)?, password_verifier:r.get(4)?,
                quota_bytes:r.get(5)?, must_change_password:r.get::<_,i64>(6)?!=0, session_epoch:r.get(7)?, guest:r.get::<_,i64>(8)?!=0,
                created:r.get(9)?, password_changed:r.get(10)?,
            }),
        )
        .optional()?;
    let Some(user) = user else {
        record_failure(&rate, now);
        bail!("passkey-unavailable")
    };
    if pending.user_id != user.id || user.guest || matches!(user.state.as_str(), "disabled" | "retired") {
        record_failure(&rate, now);
        bail!("passkey-verification-failed")
    }
    let raw = body.get("credential").cloned().context("invalid-passkey-dto")?;
    let credential: PublicKeyCredential =
        serde_json::from_value(raw).map_err(|_| anyhow::anyhow!("invalid-passkey-dto"))?;
    let result = match webauthn()?.finish_passkey_authentication(&credential, &pending.state) {
        Ok(result) => result,
        Err(_) => {
            let _ = conn.execute(
                "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'security.passkey.failed','',?,?)",
                params![user.id, auth::remote_ip(peer, headers, config).to_string(), now],
            );
            record_failure(&rate, now);
            bail!("passkey-verification-failed")
        }
    };
    drop(conn);

    let mut conn = db::open(&config.db)?;
    let mut keys = load_passkeys(&conn, &user.id)?;
    let mut matched = None;
    for (row_id, passkey) in &mut keys {
        if passkey.update_credential(&result).is_some() {
            matched = Some((row_id.clone(), serde_json::to_string(passkey)?));
            break;
        }
    }
    let Some((row_id, updated)) = matched else {
        record_failure(&rate, now);
        bail!("passkey-verification-failed")
    };
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if tx.execute(
        "UPDATE passkeys SET credential_json=?,last_used=? WHERE id=? AND user_id=? AND revoked=0",
        params![updated, now, row_id, user.id],
    )? != 1 {
        bail!("passkey-verification-failed")
    }
    tx.execute("UPDATE users SET last_seen=? WHERE id=?", params![now, user.id])?;
    tx.commit()?;

    let cookies = auth::parse_cookies(headers);
    let supplied = auth::supplied_device(&cookies, &user.id);
    let user_agent = headers.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or("");
    let device = auth::ensure_device(config, &user.id, &supplied, user_agent, &auth::client_instance(headers))?;
    let restricted = user.state == "password_change_required" || user.must_change_password;
    let (sid, csrf) = auth::make_session(config, &user, restricted, &device)?;
    let conn = db::open(&config.db)?;
    conn.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'security.passkey.login','',?,?)",
        params![user.id, auth::remote_ip(peer, headers, config).to_string(), now],
    )?;
    clear_failure(&rate);

    let secure = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("https"));
    let secure_attr = if secure { "; Secure" } else { "" };
    let mut response = auth::v2_json(StatusCode::OK, json!({"v":1,"csrf":csrf,"user":user.username,"restricted":restricted,"passkey":true}));
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&format!("nas_session={sid}; Max-Age={}; HttpOnly; SameSite=Strict; Path=/{secure_attr}", config.session_ttl))?,
    );
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&format!("nas_csrf={csrf}; Max-Age={}; SameSite=Strict; Path=/{secure_attr}", config.session_ttl))?,
    );
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&format!("{}={device}; Max-Age={}; HttpOnly; SameSite=Strict; Path=/{secure_attr}", auth::device_cookie_name(&user.id), config.device_ttl))?,
    );
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_android_origin_is_allowed_without_wildcards() {
        let origin = "android:apk-key-hash:1aAqOsNfMSbzbpxIDEdD6K91_TFPm_uCdDV-d3N7Jg4";
        let webauthn = build_webauthn("shnas.cloud", "https://shnas.cloud", origin).expect("valid");
        let allowed = webauthn.get_allowed_origins().iter().map(ToString::to_string).collect::<Vec<_>>();
        assert!(allowed.iter().any(|value| value == "https://shnas.cloud/"));
        assert!(allowed.iter().any(|value| value == origin));
        assert!(!allowed.iter().any(|value| value.contains('*')));
    }

    #[test]
    fn malformed_android_origin_fails_closed() {
        assert!(build_webauthn("shnas.cloud", "https://shnas.cloud", "https://evil.example").is_err());
        assert!(build_webauthn("other.example", "https://shnas.cloud", "").is_err());
    }
}
