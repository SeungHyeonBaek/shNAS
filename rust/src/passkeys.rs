use crate::{auth, config::Config, db, public_origin, security, security_stepup};
use anyhow::{Context, Result, bail};
use axum::{
    http::{HeaderMap, HeaderValue, StatusCode},
    response::Response,
};
use once_cell::sync::Lazy;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, net::SocketAddr, sync::Mutex};
use webauthn_rs::prelude::{
    Passkey, PasskeyAuthentication, PasskeyRegistration, PublicKeyCredential, RegisterPublicKeyCredential, Url, Uuid,
    Webauthn, WebauthnBuilder,
};

const CHALLENGE_TTL: i64 = 300;
const RATE_WINDOW: i64 = 300;
const RATE_LIMIT: usize = 5;
const MAX_FAILURE_KEYS: usize = 10_000;
const MAX_AUTHENTICATIONS: usize = 1024;
const MAX_REGISTRATIONS: usize = 128;
const MAX_REAUTHENTICATIONS: usize = 256;
const MAX_USER_PENDING: usize = 4;
const MAX_USER_KEYS: usize = 32;

struct PendingRegistration {
    binding: security_stepup::Binding,
    expires: i64,
    state: PasskeyRegistration,
}
struct PendingAuthentication {
    user_id: String,
    account_key: String,
    expires: i64,
    session_epoch: i64,
    factor_version: i64,
    state: Option<PasskeyAuthentication>,
}
struct PendingReauthentication {
    binding: security_stepup::Binding,
    expires: i64,
    state: PasskeyAuthentication,
}

static REGISTRATIONS: Lazy<Mutex<HashMap<String, PendingRegistration>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static AUTHENTICATIONS: Lazy<Mutex<HashMap<String, PendingAuthentication>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static REAUTHENTICATIONS: Lazy<Mutex<HashMap<String, PendingReauthentication>>> =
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
    let mut builder =
        WebauthnBuilder::new(rp_id, &origin).map_err(|_| anyhow::anyhow!("passkey-config-invalid"))?.rp_name("shNAS");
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
    let (rp_id, rp_origin) = public_origin::passkey()?;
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
    let mut stmt =
        conn.prepare("SELECT id,credential_json FROM passkeys WHERE user_id=? AND revoked=0 ORDER BY created,id")?;
    let rows = stmt.query_map(params![user_id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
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
    REAUTHENTICATIONS.lock().unwrap_or_else(|p| p.into_inner()).retain(|_, v| v.expires > now);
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
    push_failure(&mut map, key, now);
}
fn push_failure(map: &mut HashMap<String, Vec<i64>>, key: &str, now: i64) {
    map.retain(|_, values| {
        values.retain(|at| *at <= now && now - *at < RATE_WINDOW);
        !values.is_empty()
    });
    if !map.contains_key(key) && map.len() >= MAX_FAILURE_KEYS {
        return;
    }
    let values = map.entry(key.to_owned()).or_default();
    if values.len() < RATE_LIMIT {
        values.push(now);
    }
}

fn clear_failure(key: &str) {
    FAILED.lock().unwrap_or_else(|p| p.into_inner()).remove(key);
}

// Count successful starts and completions too; all budgets are persistent and
// shared by processes using the same database. Pending maps also have hard caps.
fn public_admission(config: &Config, peer: SocketAddr, headers: &HeaderMap, username: &str, stage: &str) -> Result<()> {
    let ip = auth::remote_ip(peer, headers, config).to_string();
    let account = username.trim().to_lowercase();
    for (purpose, subject, limit) in [
        (format!("passkey-{stage}-global"), "all".to_owned(), 600),
        (format!("passkey-{stage}-ip"), ip, 120),
        (format!("passkey-{stage}-account"), account, 20),
    ] {
        if !auth::security_budget(config, &purpose, &subject, limit, 60)? {
            bail!("passkey-login-throttled")
        }
    }
    Ok(())
}
fn private_admission(config: &Config, user: &auth::SessionUser, stage: &str) -> Result<()> {
    if !auth::security_budget(config, &format!("passkey-{stage}-private-global"), "all", 300, 60)?
        || !auth::security_budget(config, &format!("passkey-{stage}-private-user"), &user.id, 12, 60)?
    {
        bail!("passkey-login-throttled")
    }
    Ok(())
}
fn padded_auth_options(config: &Config, username: &str, mut options: Value) -> Value {
    options["timeout"] = json!(300000);
    options["userVerification"] = json!("required");
    let descriptors = options.as_object_mut().unwrap().entry("allowCredentials").or_insert_with(|| json!([]));
    if let Some(values) = descriptors.as_array_mut() {
        for descriptor in values.iter_mut() {
            if let Some(object) = descriptor.as_object_mut() {
                object.remove("transports");
            }
        }
        while values.len() < MAX_USER_KEYS {
            use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
            let id = security::hmac_sha256(
                &config.secret,
                format!("shnas/passkey-padding/v1\0{}\0{}", username.to_lowercase(), values.len()).as_bytes(),
            );
            values.push(json!({"type":"public-key","id":URL_SAFE_NO_PAD.encode(id)}));
        }
    }
    options
}
fn dummy_auth_options(config: &Config, rp_id: &str, username: &str) -> Value {
    padded_auth_options(
        config,
        username,
        json!({"challenge":security::random_token(32),"timeout":300000,
        "rpId":rp_id,"allowCredentials":[],"userVerification":"preferred"}),
    )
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
        "passkey-login-throttled" | "passkey-capacity" | "security-budget-capacity" => {
            (StatusCode::TOO_MANY_REQUESTS, "passkey-login-throttled")
        }
        "step-up-required"
        | "step-up-session-invalid"
        | "step-up-existing-factor-required"
        | "step-up-forbidden"
        | "step-up-method-unavailable" => (StatusCode::FORBIDDEN, code.as_str()),
        "invalid-step-up-purpose" | "invalid-step-up-target" | "invalid-step-up-dto" => {
            (StatusCode::BAD_REQUEST, code.as_str())
        }
        "passkey-not-configured" | "public-origin-invalid" => (StatusCode::CONFLICT, "passkey-not-configured"),
        "passkey-limit" => (StatusCode::CONFLICT, "passkey-limit"),
        "step-up-capacity" | "step-up-throttled" => (StatusCode::TOO_MANY_REQUESTS, "step-up-throttled"),
        _ => {
            eprintln!("passkey error: {error:#}");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal-error")
        }
    };
    let mut response = auth::v2_error(public, status);
    if status == StatusCode::TOO_MANY_REQUESTS {
        response.headers_mut().insert("retry-after", HeaderValue::from_static("60"));
    }
    response
}

pub fn registration_start(config: &Config, headers: &HeaderMap) -> Response {
    let user = match auth::authenticate(config, headers, true, false, "/api/v2/passkeys/register/start") {
        Ok(user) => user,
        Err(response) => return response,
    };
    match registration_start_inner(
        config,
        &user,
        headers.get("x-shnas-step-up").and_then(|v| v.to_str().ok()).unwrap_or(""),
    ) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => error_response(error),
    }
}

fn registration_start_inner(config: &Config, user: &auth::SessionUser, proof: &str) -> Result<Value> {
    private_admission(config, user, "register-start")?;
    let mut conn = db::open(&config.db)?;
    let keys = load_passkeys(&conn, &user.id)?;
    if keys.len() >= MAX_USER_KEYS {
        bail!("passkey-limit")
    }
    let exclude =
        if keys.is_empty() { None } else { Some(keys.iter().map(|(_, key)| key.cred_id().clone()).collect()) };
    let (challenge, state) = webauthn()?
        .start_passkey_registration(user_uuid(&user.id), &user.username, &user.username, exclude)
        .map_err(|_| anyhow::anyhow!("passkey-registration-failed"))?;
    let id = security::random_token(24);
    let now = auth::now();
    clean_pending(now);
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let binding = security_stepup::consume(&tx, config, user, "passkey-register", "", proof)?;
    let mut map = REGISTRATIONS.lock().unwrap_or_else(|p| p.into_inner());
    if map.len() >= MAX_REGISTRATIONS
        || map.values().filter(|p| p.binding.user_id == user.id).count() >= MAX_USER_PENDING
    {
        bail!("passkey-capacity")
    }
    tx.commit()?;
    map.insert(id.clone(), PendingRegistration { binding, expires: now + CHALLENGE_TTL, state });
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
    private_admission(config, user, "register-finish")?;
    if body.get("v").and_then(Value::as_i64) != Some(1) {
        bail!("invalid-passkey-dto")
    }
    let challenge_id = body.get("challenge_id").and_then(Value::as_str).unwrap_or("");
    if challenge_id.len() < 20 || challenge_id.len() > 128 {
        bail!("invalid-passkey-dto")
    }
    let pending = {
        let mut map = REGISTRATIONS.lock().unwrap_or_else(|p| p.into_inner());
        let entry = map.get(challenge_id).context("passkey-challenge-invalid")?;
        if entry.binding.user_id != user.id || entry.binding.session_id != user.sid || entry.expires <= auth::now() {
            bail!("passkey-challenge-invalid")
        }
        map.remove(challenge_id).context("passkey-challenge-invalid")?
    };
    let conn = db::open(&config.db)?;
    security_stepup::check_binding(&conn, user, &pending.binding)?;
    drop(conn);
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
    security_stepup::check_binding(&tx, user, &pending.binding)?;
    let count: i64 =
        tx.query_row("SELECT count(*) FROM passkeys WHERE user_id=? AND revoked=0", params![user.id], |r| r.get(0))?;
    if count >= MAX_USER_KEYS as i64 {
        bail!("passkey-limit")
    }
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
    security_stepup::changed_factor(&tx, &user.id, Some(&user.sid))?;
    tx.commit()?;
    Ok(json!({"v":1,"id":row_id,"label":label,"created":true}))
}

pub fn authentication_start(config: &Config, peer: SocketAddr, headers: &HeaderMap, body: &Value) -> Response {
    // Checked for every account alike, so an unconfigured server reveals nothing about accounts.
    match public_origin::passkey()
        .and_then(|(rp_id, _)| authentication_start_inner(config, &rp_id, peer, headers, body))
    {
        Ok(value) => auth::v2_ok(value),
        Err(error) => error_response(error),
    }
}

fn authentication_start_inner(
    config: &Config,
    rp_id: &str,
    peer: SocketAddr,
    headers: &HeaderMap,
    body: &Value,
) -> Result<Value> {
    if body.get("v").and_then(Value::as_i64) != Some(1) {
        bail!("invalid-passkey-dto")
    }
    let username = body.get("username").and_then(Value::as_str).unwrap_or("").trim();
    if username.is_empty() || username.len() > 128 {
        bail!("invalid-passkey-dto")
    }
    public_admission(config, peer, headers, username, "start")?;
    let now = auth::now();
    let conn = db::open(&config.db)?;
    let row:Option<(String,i64,i64)>=conn.query_row("SELECT id,session_epoch,factor_version FROM users WHERE username=? COLLATE NOCASE AND guest=0 AND state NOT IN ('disabled','retired')",params![username],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    let (user_id, session_epoch, factor_version) = row.unwrap_or((String::new(), 0, 0));
    let keys = load_passkeys(&conn, &user_id)?;
    let (options, state) = if keys.is_empty() {
        // The same successful DTO and descriptor count for an unknown account
        // and an account with credentials. The dummy can never authenticate.
        (dummy_auth_options(config, rp_id, username), None)
    } else {
        let values = keys.iter().map(|(_, value)| value.clone()).collect::<Vec<_>>();
        let (challenge, state) =
            webauthn()?.start_passkey_authentication(&values).map_err(|_| anyhow::anyhow!("passkey-unavailable"))?;
        (padded_auth_options(config, username, serde_json::to_value(challenge.public_key)?), Some(state))
    };
    let id = security::random_token(24);
    clean_pending(now);
    let account_key = hex::encode(security::hmac_sha256(&config.secret, username.to_lowercase().as_bytes()));
    let mut map = AUTHENTICATIONS.lock().unwrap_or_else(|p| p.into_inner());
    if map.len() >= MAX_AUTHENTICATIONS
        || map.values().filter(|p| p.account_key == account_key).count() >= MAX_USER_PENDING
    {
        bail!("passkey-capacity")
    }
    map.insert(
        id.clone(),
        PendingAuthentication {
            user_id,
            account_key,
            session_epoch,
            factor_version,
            expires: now + CHALLENGE_TTL,
            state,
        },
    );
    Ok(json!({"v":1,"challenge_id":id,"options":options,"expires":now+CHALLENGE_TTL}))
}

pub fn authentication_finish(config: &Config, peer: SocketAddr, headers: &HeaderMap, body: &Value) -> Response {
    match authentication_finish_inner(config, peer, headers, body) {
        Ok(response) => response,
        Err(error) => error_response(error),
    }
}

fn authentication_finish_inner(
    config: &Config,
    peer: SocketAddr,
    headers: &HeaderMap,
    body: &Value,
) -> Result<Response> {
    if body.get("v").and_then(Value::as_i64) != Some(1) {
        bail!("invalid-passkey-dto")
    }
    let username = body.get("username").and_then(Value::as_str).unwrap_or("").trim();
    let challenge_id = body.get("challenge_id").and_then(Value::as_str).unwrap_or("");
    if username.is_empty() || username.len() > 128 || challenge_id.len() < 20 || challenge_id.len() > 128 {
        bail!("invalid-passkey-dto")
    }
    public_admission(config, peer, headers, username, "finish")?;
    let now = auth::now();
    let rate = rate_key(config, peer, headers, username);
    if throttled(&rate, now) {
        bail!("passkey-login-throttled")
    }
    let pending = AUTHENTICATIONS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(challenge_id)
        .context("passkey-challenge-invalid")?;
    if pending.expires <= now {
        record_failure(&rate, now);
        bail!("passkey-challenge-invalid")
    }
    if pending.state.is_none() {
        record_failure(&rate, now);
        bail!("passkey-verification-failed")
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
        bail!("passkey-verification-failed")
    };
    let factor_version: i64 =
        conn.query_row("SELECT factor_version FROM users WHERE id=?", params![user.id], |r| r.get(0))?;
    if pending.user_id != user.id
        || pending.session_epoch != user.session_epoch
        || pending.factor_version != factor_version
        || user.guest
        || matches!(user.state.as_str(), "disabled" | "retired")
    {
        record_failure(&rate, now);
        bail!("passkey-verification-failed")
    }
    let credential: PublicKeyCredential =
        match body.get("credential").cloned().and_then(|raw| serde_json::from_value(raw).ok()) {
            Some(value) => value,
            None => {
                record_failure(&rate, now);
                bail!("passkey-verification-failed")
            }
        };
    let result = match webauthn()?
        .finish_passkey_authentication(&credential, pending.state.as_ref().context("passkey-challenge-invalid")?)
    {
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
    )? != 1
    {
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

    let secure =
        headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("https"));
    let secure_attr = if secure { "; Secure" } else { "" };
    let mut response = auth::v2_json(
        StatusCode::OK,
        json!({"v":1,"csrf":csrf,"user":user.username,"restricted":restricted,"passkey":true}),
    );
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&auth::login_cookie(
            auth::session_cookie_name(secure),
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
            auth::device_cookie_name(&user.id),
            config.device_ttl
        ))?,
    );
    Ok(response)
}

/// WebAuthn step-up is a separate flow: login challenges cannot be redeemed as
/// a proof, and the proof is bound to the original active session and purpose.
pub fn reauthentication_start(config: &Config, peer: SocketAddr, headers: &HeaderMap, body: &Value) -> Response {
    let user = match auth::authenticate(config, headers, true, false, "/api/v2/passkeys/reauth/start") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let result = (|| -> Result<Value> {
        if body.get("v").and_then(Value::as_i64) != Some(1) {
            bail!("invalid-step-up-dto")
        }
        public_admission(config, peer, headers, &user.username, "reauth-start")?;
        private_admission(config, &user, "reauth-start")?;
        let conn = db::open(&config.db)?;
        let binding = security_stepup::binding(
            &conn,
            &user,
            body.get("purpose").and_then(Value::as_str).unwrap_or(""),
            body.get("target").and_then(Value::as_str).unwrap_or(""),
        )?;
        let keys = load_passkeys(&conn, &user.id)?;
        if keys.is_empty() {
            bail!("step-up-method-unavailable")
        }
        let values = keys.iter().map(|(_, value)| value.clone()).collect::<Vec<_>>();
        let (challenge, state) =
            webauthn()?.start_passkey_authentication(&values).map_err(|_| anyhow::anyhow!("passkey-unavailable"))?;
        let now = auth::now();
        let id = security::random_token(24);
        clean_pending(now);
        let mut map = REAUTHENTICATIONS.lock().unwrap_or_else(|p| p.into_inner());
        if map.len() >= MAX_REAUTHENTICATIONS
            || map.values().filter(|p| p.binding.user_id == user.id).count() >= MAX_USER_PENDING
        {
            bail!("passkey-capacity")
        }
        map.insert(id.clone(), PendingReauthentication { binding, expires: now + CHALLENGE_TTL, state });
        Ok(json!({"v":1,"challenge_id":id,"options":challenge.public_key,"expires":now+CHALLENGE_TTL}))
    })();
    match result {
        Ok(v) => auth::v2_ok(v),
        Err(e) => error_response(e),
    }
}

pub fn reauthentication_finish(config: &Config, peer: SocketAddr, headers: &HeaderMap, body: &Value) -> Response {
    let user = match auth::authenticate(config, headers, true, false, "/api/v2/passkeys/reauth/finish") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let result = (|| -> Result<Value> {
        if body.get("v").and_then(Value::as_i64) != Some(1) {
            bail!("invalid-step-up-dto")
        }
        public_admission(config, peer, headers, &user.username, "reauth-finish")?;
        private_admission(config, &user, "reauth-finish")?;
        let challenge_id = body.get("challenge_id").and_then(Value::as_str).unwrap_or("");
        if challenge_id.len() < 20 || challenge_id.len() > 128 {
            bail!("invalid-passkey-dto")
        }
        let pending = {
            let mut map = REAUTHENTICATIONS.lock().unwrap_or_else(|p| p.into_inner());
            let entry = map.get(challenge_id).context("passkey-challenge-invalid")?;
            if entry.binding.user_id != user.id || entry.binding.session_id != user.sid || entry.expires <= auth::now()
            {
                bail!("passkey-challenge-invalid")
            }
            map.remove(challenge_id).context("passkey-challenge-invalid")?
        };
        let raw = body.get("credential").cloned().context("invalid-passkey-dto")?;
        let credential: PublicKeyCredential =
            serde_json::from_value(raw).map_err(|_| anyhow::anyhow!("invalid-passkey-dto"))?;
        let result = webauthn()?
            .finish_passkey_authentication(&credential, &pending.state)
            .map_err(|_| anyhow::anyhow!("passkey-verification-failed"))?;
        if !result.user_verified() {
            bail!("passkey-verification-failed")
        }
        let mut conn = db::open(&config.db)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        security_stepup::check_binding(&tx, &user, &pending.binding)?;
        let mut keys = load_passkeys(&tx, &user.id)?;
        let mut matched = false;
        for (id, key) in &mut keys {
            if key.update_credential(&result).is_some() {
                if tx.execute(
                    "UPDATE passkeys SET credential_json=?,last_used=? WHERE id=? AND user_id=? AND revoked=0",
                    params![serde_json::to_string(key)?, auth::now(), id.as_str(), user.id],
                )? != 1
                {
                    bail!("passkey-verification-failed")
                }
                matched = true;
                break;
            }
        }
        if !matched {
            bail!("passkey-verification-failed")
        }
        let grant = security_stepup::issue(&tx, config, &user, &pending.binding, "passkey")?;
        tx.commit()?;
        Ok(grant)
    })();
    match result {
        Ok(v) => auth::v2_ok(v),
        Err(e) => error_response(e),
    }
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

    #[test]
    fn failure_records_and_each_bucket_have_hard_limits() {
        let now = auth::now();
        let mut map = HashMap::new();
        for index in 0..MAX_FAILURE_KEYS {
            map.insert(format!("key-{index}"), vec![now]);
        }
        push_failure(&mut map, "new-key", now);
        assert_eq!(map.len(), MAX_FAILURE_KEYS);
        for _ in 0..100 {
            push_failure(&mut map, "key-0", now);
        }
        assert_eq!(map["key-0"].len(), RATE_LIMIT);
        push_failure(&mut map, "after-expiry", now + RATE_WINDOW + 1);
        assert_eq!(map.len(), 1);
        assert_eq!(map["after-expiry"].len(), 1);
    }

    #[test]
    fn successful_starts_consume_a_budget_and_pending_capacity() {
        let tmp = tempfile::tempdir().unwrap();
        let config = Config::test(tmp.path());
        db::initialize(&config).unwrap();
        let peer: std::net::SocketAddr = "198.51.100.64:1234".parse().unwrap();
        let headers = HeaderMap::new();
        let username = format!("absent-{}", uuid::Uuid::new_v4());
        let body = json!({"v":1,"username":username});
        let mut ids = Vec::new();
        for _ in 0..MAX_USER_PENDING {
            let value = authentication_start_inner(&config, "nas.example.com", peer, &headers, &body).unwrap();
            assert_eq!(value["options"]["allowCredentials"].as_array().unwrap().len(), MAX_USER_KEYS);
            ids.push(value["challenge_id"].as_str().unwrap().to_owned());
        }
        assert_eq!(
            authentication_start_inner(&config, "nas.example.com", peer, &headers, &body).unwrap_err().to_string(),
            "passkey-capacity"
        );
        let another = json!({"v":1,"username":format!("other-{}",uuid::Uuid::new_v4())});
        let allowed = authentication_start_inner(&config, "nas.example.com", peer, &headers, &another).unwrap();
        ids.push(allowed["challenge_id"].as_str().unwrap().to_owned());
        let rejected = authentication_finish_inner(
            &config,
            peer,
            &headers,
            &json!({"v":1,"username":username,"challenge_id":ids[0],"credential":{}}),
        );
        assert!(rejected.is_err());
        let mut map = AUTHENTICATIONS.lock().unwrap();
        for id in ids {
            map.remove(&id);
        }
    }

    #[test]
    fn dummy_options_are_shape_stable_without_revealing_missing_user_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let config = Config::test(tmp.path());
        let first = dummy_auth_options(&config, "nas.example.com", "SomeUser");
        let second = dummy_auth_options(&config, "nas.example.com", "someuser");
        assert_eq!(first["allowCredentials"], second["allowCredentials"]);
        assert_ne!(first["challenge"], second["challenge"]);
        assert_eq!(first["userVerification"], "required");
        assert_eq!(first["timeout"], 300000);
    }
}
