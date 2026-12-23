use crate::{
    auth::{self, LoginUser, SessionUser},
    config::{Config, OidcConfig},
    db, http_clients, security,
};
use anyhow::{Context, Result, bail};
use axum::{
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use cookie::Cookie;
use futures_util::StreamExt;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    net::IpAddr,
    os::unix::fs::DirBuilderExt,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use subtle::ConstantTimeEq;
use url::Url;

const STATE_TTL: i64 = 600;
const JSON_LIMIT: usize = 1024 * 1024;
const ID_TOKEN_LIMIT: usize = 64 * 1024;
const STATE_CAPACITY: i64 = 2048;
const START_RATE_LIMIT: usize = 20;
const START_RATE_WINDOW: i64 = 60;
const START_RATE_KEYS: usize = 10_000;
const PKCE_AAD: &[u8] = b"shNAS-oidc-pkce-v1\0";
static START_ATTEMPTS: LazyLock<Mutex<HashMap<IpAddr, Vec<i64>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Clone, Debug, Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    #[serde(default)]
    id_token_signing_alg_values_supported: Vec<String>,
    #[serde(default)]
    token_endpoint_auth_methods_supported: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    id_token: String,
    token_type: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}
impl OneOrMany {
    fn values(&self) -> Vec<&str> {
        match self {
            Self::One(v) => vec![v],
            Self::Many(v) => v.iter().map(String::as_str).collect(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: OneOrMany,
    exp: u64,
    #[serde(default)]
    iat: Option<u64>,
    nonce: String,
    #[serde(default)]
    azp: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: Option<bool>,
    #[serde(default)]
    preferred_username: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    groups: Option<OneOrMany>,
}

#[derive(Debug)]
struct LoginState {
    nonce_hash: Vec<u8>,
    ciphertext: Vec<u8>,
    cipher_nonce: Vec<u8>,
    link_user_id: Option<String>,
    remember: bool,
}

fn configured(config: &Config) -> Result<Arc<OidcConfig>> {
    config.oidc.clone().context("oidc-disabled")
}
fn state_hash(config: &Config, state: &str) -> [u8; 32] {
    let mut data = b"shNAS-oidc-state-v1\0".to_vec();
    data.extend_from_slice(state.as_bytes());
    security::hmac_sha256(&config.secret, &data)
}
fn nonce_hash(config: &Config, nonce: &str) -> [u8; 32] {
    let mut data = b"shNAS-oidc-nonce-v1\0".to_vec();
    data.extend_from_slice(nonce.as_bytes());
    security::hmac_sha256(&config.secret, &data)
}
fn state_key(config: &Config) -> [u8; 32] {
    let mut data = b"shNAS-oidc-state-key-v1\0".to_vec();
    data.extend_from_slice(&config.secret);
    security::sha256(&data)
}
fn pkce_aad(hash: &[u8]) -> Vec<u8> {
    let mut aad = PKCE_AAD.to_vec();
    aad.extend_from_slice(hash);
    aad
}

fn allow_url(url: &Url) -> bool {
    if url.scheme() == "https" {
        return url.host_str().is_some() && url.username().is_empty() && url.password().is_none();
    }
    cfg!(test)
        && url.scheme() == "http"
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| {
            host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
        })
}

fn endpoint(raw: &str) -> Result<Url> {
    let url = Url::parse(raw)?;
    if !allow_url(&url) || url.fragment().is_some() {
        bail!("oidc-insecure-endpoint")
    }
    Ok(url)
}

fn discovery_url(oidc: &OidcConfig) -> Result<Url> {
    let issuer = endpoint(&oidc.issuer)?;
    if issuer.query().is_some() {
        bail!("oidc-invalid-issuer")
    }
    let mut raw = oidc.issuer.trim_end_matches('/').to_owned();
    raw.push_str("/.well-known/openid-configuration");
    endpoint(&raw)
}

async fn response_bytes(response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    if !response.status().is_success() {
        bail!("oidc-upstream-status")
    }
    if response.content_length().is_some_and(|value| value > limit as u64) {
        bail!("oidc-upstream-too-large")
    }
    let mut stream = response.bytes_stream();
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if out.len().saturating_add(chunk.len()) > limit {
            bail!("oidc-upstream-too-large")
        }
        out.extend_from_slice(&chunk)
    }
    Ok(out)
}

async fn get_json(url: Url) -> Result<Value> {
    let response = http_clients::internal()
        .get(url)
        .header("accept", "application/json")
        .timeout(Duration::from_secs(15))
        .send()
        .await?;
    let bytes = response_bytes(response, JSON_LIMIT).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn validate_discovery(oidc: &OidcConfig, value: Value) -> Result<Discovery> {
    let metadata: Discovery = serde_json::from_value(value)?;
    if metadata.issuer != oidc.issuer {
        bail!("oidc-issuer-mismatch")
    }
    for raw in [&metadata.authorization_endpoint, &metadata.token_endpoint, &metadata.jwks_uri] {
        endpoint(raw)?;
    }
    if !metadata.id_token_signing_alg_values_supported.is_empty()
        && !metadata.id_token_signing_alg_values_supported.iter().any(|alg| {
            matches!(
                alg.as_str(),
                "RS256" | "RS384" | "RS512" | "PS256" | "PS384" | "PS512" | "ES256" | "ES384" | "EdDSA"
            )
        })
    {
        bail!("oidc-no-supported-signing-algorithm")
    }
    if !metadata.token_endpoint_auth_methods_supported.is_empty()
        && !metadata
            .token_endpoint_auth_methods_supported
            .iter()
            .any(|method| matches!(method.as_str(), "client_secret_basic" | "client_secret_post"))
    {
        bail!("oidc-client-auth-unsupported")
    }
    Ok(metadata)
}

async fn discovery(oidc: &OidcConfig) -> Result<Discovery> {
    let url = discovery_url(oidc)?;
    validate_discovery(oidc, get_json(url).await?)
}

fn oidc_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all("cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|raw| Cookie::split_parse(raw).filter_map(Result::ok))
        .find(|cookie| cookie.name() == "shnas_oidc_state")
        .map(|cookie| cookie.value().to_owned())
}

fn state_cookie(state: &str) -> Result<HeaderValue> {
    HeaderValue::from_str(&format!(
        "shnas_oidc_state={state}; Max-Age={STATE_TTL}; HttpOnly; Secure; SameSite=Lax; Path=/api/v2/oidc/callback"
    ))
    .map_err(Into::into)
}
fn clear_state_cookie() -> HeaderValue {
    HeaderValue::from_static("shnas_oidc_state=; Max-Age=0; HttpOnly; Secure; SameSite=Lax; Path=/api/v2/oidc/callback")
}

fn redirect(location: &str) -> Result<Response> {
    let mut response = StatusCode::SEE_OTHER.into_response();
    response.headers_mut().insert("location", HeaderValue::from_str(location)?);
    auth::apply_common_headers(response.headers_mut());
    Ok(response)
}
fn error_redirect(code: &str) -> Response {
    let safe = if !code.is_empty()
        && code.len() <= 64
        && code.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        code
    } else {
        "oidc-failed"
    };
    let mut response =
        redirect(&format!("/?oidc_error={safe}")).unwrap_or_else(|_| StatusCode::BAD_REQUEST.into_response());
    response.headers_mut().append("set-cookie", clear_state_cookie());
    response
}

fn store_state(config: &Config, link_user_id: Option<&str>, remember: bool) -> Result<(String, String, String)> {
    let state = security::random_token(32);
    let nonce = security::random_token(32);
    let verifier = security::random_token(32);
    let hash = state_hash(config, &state);
    let nonce_digest = nonce_hash(config, &nonce);
    let challenge = URL_SAFE_NO_PAD.encode(security::sha256(verifier.as_bytes()));
    let (ciphertext, cipher_nonce) =
        security::aes_gcm_encrypt(&state_key(config), &pkce_aad(&hash), verifier.as_bytes())?;
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("DELETE FROM oidc_login_states WHERE expires<=?", params![now])?;
    let count: i64 = tx.query_row("SELECT count(*) FROM oidc_login_states", [], |row| row.get(0))?;
    if count >= STATE_CAPACITY {
        bail!("oidc-state-capacity")
    };
    tx.execute("INSERT INTO oidc_login_states(state_hash,nonce_hash,verifier_ciphertext,verifier_nonce,link_user_id,remember,created,expires) VALUES(?,?,?,?,?,?,?,?)",params![hash.as_slice(),nonce_digest.as_slice(),ciphertext,cipher_nonce.as_slice(),link_user_id,remember as i64,now,now+STATE_TTL])?;
    tx.commit()?;
    Ok((state, nonce, challenge))
}

fn consume_state(config: &Config, state: &str) -> Result<LoginState> {
    if state.len() < 32 || state.len() > 128 {
        bail!("oidc-state-invalid")
    };
    let hash = state_hash(config, state);
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("DELETE FROM oidc_login_states WHERE expires<=?", params![now])?;
    let row=tx.query_row("SELECT nonce_hash,verifier_ciphertext,verifier_nonce,link_user_id,remember FROM oidc_login_states WHERE state_hash=? AND expires>?",params![hash.as_slice(),now],|r|Ok(LoginState{nonce_hash:r.get(0)?,ciphertext:r.get(1)?,cipher_nonce:r.get(2)?,link_user_id:r.get(3)?,remember:r.get::<_,i64>(4)?!=0})).optional()?.context("oidc-state-invalid")?;
    tx.execute("DELETE FROM oidc_login_states WHERE state_hash=?", params![hash.as_slice()])?;
    tx.commit()?;
    Ok(row)
}

async fn authorization_url(config: &Config, link_user_id: Option<&str>, remember: bool) -> Result<(String, String)> {
    let oidc = configured(config)?;
    let metadata = discovery(&oidc).await?;
    let (state, nonce, challenge) = store_state(config, link_user_id, remember)?;
    let mut url = endpoint(&metadata.authorization_endpoint)?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &oidc.client_id)
        .append_pair("redirect_uri", &oidc.redirect_uri)
        .append_pair("scope", "openid profile email")
        .append_pair("state", &state)
        .append_pair("nonce", &nonce)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    Ok((url.into(), state))
}

fn check_start_rate(ip: IpAddr) -> Result<()> {
    let now = auth::now();
    let mut attempts = START_ATTEMPTS.lock().map_err(|_| anyhow::anyhow!("oidc-rate-unavailable"))?;
    attempts.retain(|_, values| {
        values.retain(|timestamp| now - *timestamp < START_RATE_WINDOW);
        !values.is_empty()
    });
    if !attempts.contains_key(&ip) && attempts.len() >= START_RATE_KEYS {
        bail!("oidc-busy")
    };
    let values = attempts.entry(ip).or_default();
    if values.len() >= START_RATE_LIMIT {
        bail!("oidc-rate-limited")
    };
    values.push(now);
    Ok(())
}

pub fn public_config(config: &Config) -> Value {
    match &config.oidc {
        Some(oidc) => json!({"v":1,"enabled":true,"label":oidc.label,"start_url":"/api/v2/oidc/start"}),
        None => json!({"v":1,"enabled":false}),
    }
}

pub async fn start(config: Arc<Config>, remember: bool, ip: IpAddr) -> Result<Response> {
    check_start_rate(ip)?;
    let (url, state) = authorization_url(&config, None, remember).await?;
    let mut response = redirect(&url)?;
    response.headers_mut().append("set-cookie", state_cookie(&state)?);
    Ok(response)
}

pub async fn link_start(config: Arc<Config>, user: &SessionUser) -> Result<Response> {
    if user.guest || user.state != "active" {
        bail!("forbidden")
    };
    let (url, state) = authorization_url(&config, Some(&user.id), true).await?;
    let mut response = auth::v2_ok(json!({"v":1,"authorization_url":url}));
    response.headers_mut().append("set-cookie", state_cookie(&state)?);
    Ok(response)
}

async fn exchange_code(oidc: &OidcConfig, metadata: &Discovery, code: &str, verifier: &str) -> Result<TokenResponse> {
    if code.is_empty() || code.len() > 4096 {
        bail!("oidc-code-invalid")
    }
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", oidc.redirect_uri.as_str()),
        ("code_verifier", verifier),
    ];
    let post_auth = metadata.token_endpoint_auth_methods_supported.iter().any(|v| v == "client_secret_post")
        && !metadata.token_endpoint_auth_methods_supported.iter().any(|v| v == "client_secret_basic");
    if post_auth {
        form.push(("client_id", oidc.client_id.as_str()));
        form.push(("client_secret", oidc.client_secret.as_str()))
    }
    let mut request = http_clients::internal()
        .post(endpoint(&metadata.token_endpoint)?)
        .header("accept", "application/json")
        .form(&form)
        .timeout(Duration::from_secs(20));
    if !post_auth {
        request = request.basic_auth(&oidc.client_id, Some(oidc.client_secret.as_str()))
    }
    let response = request.send().await?;
    let bytes = response_bytes(response, JSON_LIMIT).await?;
    let token: TokenResponse = serde_json::from_slice(&bytes)?;
    if token.id_token.len() > ID_TOKEN_LIMIT {
        bail!("oidc-id-token-too-large")
    };
    if token.access_token.as_ref().is_some_and(|value| value.len() > ID_TOKEN_LIMIT) {
        bail!("oidc-access-token-too-large")
    };
    if token.token_type.as_ref().is_some_and(|kind| !kind.eq_ignore_ascii_case("bearer")) {
        bail!("oidc-token-type-invalid")
    }
    Ok(token)
}

fn algorithm_name(algorithm: Algorithm) -> &'static str {
    match algorithm {
        Algorithm::RS256 => "RS256",
        Algorithm::RS384 => "RS384",
        Algorithm::RS512 => "RS512",
        Algorithm::PS256 => "PS256",
        Algorithm::PS384 => "PS384",
        Algorithm::PS512 => "PS512",
        Algorithm::ES256 => "ES256",
        Algorithm::ES384 => "ES384",
        Algorithm::EdDSA => "EdDSA",
        _ => "unsupported",
    }
}
fn allowed_algorithm(algorithm: Algorithm) -> bool {
    matches!(
        algorithm,
        Algorithm::RS256
            | Algorithm::RS384
            | Algorithm::RS512
            | Algorithm::PS256
            | Algorithm::PS384
            | Algorithm::PS512
            | Algorithm::ES256
            | Algorithm::ES384
            | Algorithm::EdDSA
    )
}

fn decoding_key(jwks: &Value, algorithm: Algorithm, kid: Option<&str>) -> Result<DecodingKey> {
    if !allowed_algorithm(algorithm) {
        bail!("oidc-signing-algorithm-rejected")
    };
    let keys = jwks.get("keys").and_then(Value::as_array).context("oidc-jwks-invalid")?;
    if keys.len() > 128 {
        bail!("oidc-jwks-too-many-keys")
    };
    let mut compatible = Vec::new();
    for key in keys {
        if kid.is_some_and(|wanted| key.get("kid").and_then(Value::as_str) != Some(wanted)) {
            continue;
        }
        if key.get("use").and_then(Value::as_str).is_some_and(|value| value != "sig") {
            continue;
        }
        if key
            .get("key_ops")
            .and_then(Value::as_array)
            .is_some_and(|values| !values.iter().any(|value| value.as_str() == Some("verify")))
        {
            continue;
        }
        if key.get("alg").and_then(Value::as_str).is_some_and(|value| value != algorithm_name(algorithm)) {
            continue;
        }
        let kty = key.get("kty").and_then(Value::as_str).unwrap_or("");
        let decoded = match algorithm {
            Algorithm::RS256
            | Algorithm::RS384
            | Algorithm::RS512
            | Algorithm::PS256
            | Algorithm::PS384
            | Algorithm::PS512
                if kty == "RSA" =>
            {
                let n = key.get("n").and_then(Value::as_str).context("oidc-jwk-rsa-invalid")?;
                let e = key.get("e").and_then(Value::as_str).context("oidc-jwk-rsa-invalid")?;
                Some(DecodingKey::from_rsa_components(n, e)?)
            }
            Algorithm::ES256 | Algorithm::ES384 if kty == "EC" => {
                let expected = if algorithm == Algorithm::ES256 { "P-256" } else { "P-384" };
                if key.get("crv").and_then(Value::as_str) != Some(expected) {
                    None
                } else {
                    let x = key.get("x").and_then(Value::as_str).context("oidc-jwk-ec-invalid")?;
                    let y = key.get("y").and_then(Value::as_str).context("oidc-jwk-ec-invalid")?;
                    Some(DecodingKey::from_ec_components(x, y)?)
                }
            }
            Algorithm::EdDSA if kty == "OKP" && key.get("crv").and_then(Value::as_str) == Some("Ed25519") => {
                let x = key.get("x").and_then(Value::as_str).context("oidc-jwk-ed-invalid")?;
                Some(DecodingKey::from_ed_components(x)?)
            }
            _ => None,
        };
        if let Some(decoded) = decoded {
            compatible.push(decoded)
        }
    }
    if compatible.len() != 1 {
        bail!("oidc-signing-key-ambiguous")
    }
    Ok(compatible.remove(0))
}

fn valid_text(value: Option<String>, max: usize) -> String {
    value.filter(|v| !v.is_empty() && v.chars().count() <= max && !v.chars().any(char::is_control)).unwrap_or_default()
}
fn valid_email(value: Option<String>) -> String {
    let value = valid_text(value, 254);
    if value
        .split_once('@')
        .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty() && domain.contains('.'))
    {
        value
    } else {
        String::new()
    }
}
fn groups(claims: &Claims) -> BTreeSet<&str> {
    claims.groups.as_ref().map(OneOrMany::values).unwrap_or_default().into_iter().collect()
}

fn auto_username(claims: &Claims) -> String {
    let source = claims
        .preferred_username
        .as_deref()
        .or_else(|| claims.email.as_deref().and_then(|email| email.split('@').next()))
        .unwrap_or("oidc");
    let mut base = source
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '.' | '_' | '-'))
        .take(44)
        .collect::<String>();
    while base.starts_with(|c: char| !c.is_ascii_alphanumeric()) {
        base.remove(0);
    }
    if base.is_empty() {
        base = "oidc".into()
    }
    let suffix = hex::encode(&security::sha256(format!("{}\0{}", claims.iss, claims.sub).as_bytes())[..6]);
    format!("{base}-{suffix}")
}

struct PendingHome(Option<std::path::PathBuf>);
impl Drop for PendingHome {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_dir(path);
        }
    }
}

fn resolve_user(config: &Config, oidc: &OidcConfig, claims: &Claims, link_user_id: Option<&str>) -> Result<LoginUser> {
    if oidc.required_group.as_ref().is_some_and(|required| !groups(claims).contains(required.as_str())) {
        bail!("oidc-required-group-missing")
    };
    let email = if claims.email_verified == Some(true) { valid_email(claims.email.clone()) } else { String::new() };
    let username_snapshot = valid_text(claims.preferred_username.clone(), 64);
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut pending_home = PendingHome(None);
    let existing=tx.query_row("SELECT u.id,u.username,u.role,u.state,u.password_verifier,u.quota_bytes,u.must_change_password,u.session_epoch,u.guest,u.created,u.password_changed FROM oidc_identities i JOIN users u ON u.id=i.user_id WHERE i.issuer=? AND i.subject=?",params![oidc.issuer,claims.sub],login_user_row).optional()?;
    let user = if let Some(link) = link_user_id {
        let local=tx.query_row("SELECT id,username,role,state,password_verifier,quota_bytes,must_change_password,session_epoch,guest,created,password_changed FROM users WHERE id=?",params![link],login_user_row).optional()?.context("oidc-link-user-missing")?;
        if local.guest || local.state != "active" || local.must_change_password {
            bail!("oidc-account-unavailable")
        }
        if existing.as_ref().is_some_and(|bound| bound.id != local.id) {
            bail!("oidc-identity-already-linked")
        };
        tx.execute("INSERT INTO oidc_identities(issuer,subject,user_id,email_snapshot,username_snapshot,created,last_login) VALUES(?,?,?,?,?,?,?) ON CONFLICT(issuer,subject) DO UPDATE SET email_snapshot=excluded.email_snapshot,username_snapshot=excluded.username_snapshot,last_login=excluded.last_login",params![oidc.issuer,claims.sub,local.id,email,username_snapshot,now,now])?;
        local
    } else if let Some(existing) = existing {
        if existing.guest || existing.state != "active" || existing.must_change_password {
            bail!("oidc-account-unavailable")
        }
        tx.execute(
            "UPDATE oidc_identities SET email_snapshot=?,username_snapshot=?,last_login=? WHERE issuer=? AND subject=?",
            params![email, username_snapshot, now, oidc.issuer, claims.sub],
        )?;
        existing
    } else {
        if !oidc.auto_provision {
            bail!("oidc-account-not-linked")
        };
        let id = uuid::Uuid::new_v4().to_string();
        let base = auto_username(claims);
        let username = (0..100)
            .find_map(|attempt| {
                let candidate = if attempt == 0 { base.clone() } else { format!("{base}-{attempt}") };
                let used = tx
                    .query_row("SELECT EXISTS(SELECT 1 FROM users WHERE username=?)", params![candidate], |row| {
                        row.get::<_, i64>(0)
                    })
                    .ok()?;
                if used == 0 { Some(candidate) } else { None }
            })
            .context("oidc-username-unavailable")?;
        let verifier = security::password_hash(&security::random_token(48));
        let display = valid_text(claims.name.clone(), 128);
        let quota = i64::try_from(config.default_quota_user).unwrap_or(i64::MAX);
        tx.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created,password_changed,last_seen,display_name,email) VALUES(?,?, 'user',?,?,'active',0,0,?,?,?,?,?)",params![id,username,verifier,quota,now,now,now,display,email])?;
        tx.execute("INSERT INTO oidc_identities(issuer,subject,user_id,email_snapshot,username_snapshot,created,last_login) VALUES(?,?,?,?,?,?,?)",params![oidc.issuer,claims.sub,id,email,username_snapshot,now,now])?;
        let home = config.root.join("homes").join(&id);
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(&home)?;
        pending_home.0 = Some(home);
        tx.query_row("SELECT id,username,role,state,password_verifier,quota_bytes,must_change_password,session_epoch,guest,created,password_changed FROM users WHERE id=?",params![id],login_user_row)?
    };
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'login.oidc','',?,?)",
        params![
            user.id,
            json!({"issuer":oidc.issuer,"subject_sha256":hex::encode(security::sha256(claims.sub.as_bytes()))})
                .to_string(),
            now
        ],
    )?;
    tx.commit()?;
    pending_home.0.take();
    Ok(user)
}

fn login_user_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LoginUser> {
    Ok(LoginUser {
        id: row.get(0)?,
        username: row.get(1)?,
        role: row.get(2)?,
        state: row.get(3)?,
        password_verifier: row.get(4)?,
        quota_bytes: row.get(5)?,
        must_change_password: row.get::<_, i64>(6)? != 0,
        session_epoch: row.get(7)?,
        guest: row.get::<_, i64>(8)? != 0,
        created: row.get(9)?,
        password_changed: row.get(10)?,
    })
}

async fn callback_inner(config: Arc<Config>, headers: &HeaderMap, query: &HashMap<String, String>) -> Result<Response> {
    let oidc = configured(&config)?;
    let state = query.get("state").context("oidc-state-missing")?;
    let cookie = oidc_cookie(headers).context("oidc-state-cookie-missing")?;
    if !bool::from(cookie.as_bytes().ct_eq(state.as_bytes())) {
        bail!("oidc-state-cookie-mismatch")
    };
    let stored = consume_state(&config, state)?;
    if query.get("error").is_some() {
        bail!("oidc-provider-error")
    };
    let code = query.get("code").context("oidc-code-missing")?;
    let hash = state_hash(&config, state);
    let verifier =
        security::aes_gcm_decrypt(&state_key(&config), &stored.cipher_nonce, &pkce_aad(&hash), &stored.ciphertext)?;
    let verifier = String::from_utf8(verifier)?;
    let metadata = discovery(&oidc).await?;
    let token = exchange_code(&oidc, &metadata, code, &verifier).await?;
    let jwks = get_json(endpoint(&metadata.jwks_uri)?).await?;
    let header = decode_header(&token.id_token)?;
    if !metadata.id_token_signing_alg_values_supported.is_empty()
        && !metadata.id_token_signing_alg_values_supported.iter().any(|value| value == algorithm_name(header.alg))
    {
        bail!("oidc-signing-algorithm-not-advertised")
    };
    let claims = validate_claims_with_config(&config, &oidc, &token.id_token, &jwks, &stored.nonce_hash)?;
    let user = resolve_user(&config, &oidc, &claims, stored.link_user_id.as_deref())?;
    let mut response = auth::federated_session(&config, headers, &user, stored.remember)?;
    response.headers_mut().append("set-cookie", clear_state_cookie());
    Ok(response)
}

fn validate_claims_with_config(
    config: &Config,
    oidc: &OidcConfig,
    token: &str,
    jwks: &Value,
    expected_nonce_hash: &[u8],
) -> Result<Claims> {
    let header = decode_header(token)?;
    let key = decoding_key(jwks, header.alg, header.kid.as_deref())?;
    let mut validation = Validation::new(header.alg);
    validation.set_audience(&[oidc.client_id.as_str()]);
    validation.set_issuer(&[oidc.issuer.as_str()]);
    validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    validation.leeway = 60;
    let claims = decode::<Claims>(token, &key, &validation)?.claims;
    if claims.iss != oidc.issuer {
        bail!("oidc-issuer-mismatch")
    };
    if claims.sub.is_empty() || claims.sub.len() > 255 || claims.sub.chars().any(char::is_control) {
        bail!("oidc-subject-invalid")
    };
    let aud = claims.aud.values();
    if aud.is_empty() || !aud.contains(&oidc.client_id.as_str()) {
        bail!("oidc-audience-invalid")
    };
    if aud.len() > 1 && claims.azp.as_deref() != Some(oidc.client_id.as_str()) {
        bail!("oidc-authorized-party-invalid")
    };
    if claims.azp.as_ref().is_some_and(|azp| azp != &oidc.client_id) {
        bail!("oidc-authorized-party-invalid")
    };
    let actual_nonce = nonce_hash(config, &claims.nonce);
    if !bool::from(actual_nonce.as_slice().ct_eq(expected_nonce_hash)) {
        bail!("oidc-nonce-invalid")
    };
    let now = auth::now().max(0) as u64;
    if claims.iat.is_some_and(|iat| iat > now + 60) {
        bail!("oidc-issued-at-invalid")
    };
    if claims.exp > now + 24 * 60 * 60 {
        bail!("oidc-expiry-too-distant")
    };
    Ok(claims)
}

pub async fn callback(config: Arc<Config>, headers: HeaderMap, query: HashMap<String, String>) -> Response {
    match callback_inner(config, &headers, &query).await {
        Ok(response) => response,
        Err(error) => {
            let message = error.to_string();
            let code = if message.starts_with("oidc-") { message.as_str() } else { "oidc-failed" };
            error_redirect(code)
        }
    }
}

pub fn status(config: &Config, user: &SessionUser) -> Result<Value> {
    let Some(oidc) = config.oidc.as_ref() else { return Ok(json!({"v":1,"enabled":false,"linked":false})) };
    let conn = db::open_readonly(&config.db)?;
    let row = conn
        .query_row(
            "SELECT subject,last_login,email_snapshot FROM oidc_identities WHERE issuer=? AND user_id=?",
            params![oidc.issuer, user.id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)),
        )
        .optional()?;
    Ok(match row {
        Some((subject, last_login, email)) => {
            json!({"v":1,"enabled":true,"linked":true,"label":oidc.label,"issuer":oidc.issuer,"subject_hint":hex::encode(&security::sha256(subject.as_bytes())[..6]),"last_login":last_login,"email":email})
        }
        None => json!({"v":1,"enabled":true,"linked":false,"label":oidc.label,"issuer":oidc.issuer}),
    })
}

pub fn admin_overview(config: &Config) -> Result<Value> {
    let Some(oidc) = config.oidc.as_ref() else { return Ok(json!({"v":1,"enabled":false,"links":[]})) };
    let conn = db::open_readonly(&config.db)?;
    let links = {
        let mut statement=conn.prepare("SELECT i.subject,i.user_id,u.username,i.email_snapshot,i.created,i.last_login FROM oidc_identities i JOIN users u ON u.id=i.user_id WHERE i.issuer=? ORDER BY u.username COLLATE NOCASE")?;
        statement.query_map(params![oidc.issuer],|r|{let subject:String=r.get(0)?;Ok(json!({"subject_hint":hex::encode(&security::sha256(subject.as_bytes())[..6]),"user_id":r.get::<_,String>(1)?,"username":r.get::<_,String>(2)?,"email":r.get::<_,String>(3)?,"created":r.get::<_,i64>(4)?,"last_login":r.get::<_,i64>(5)?}))})?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    Ok(
        json!({"v":1,"enabled":true,"issuer":oidc.issuer,"client_id":oidc.client_id,"label":oidc.label,"auto_provision":oidc.auto_provision,"required_group":oidc.required_group,"redirect_uri":oidc.redirect_uri,"links":links}),
    )
}

pub fn admin_link(config: &Config, admin: &SessionUser, user_id: &str, subject: &str) -> Result<Value> {
    if admin.role != "admin" {
        bail!("forbidden")
    }
    let oidc = configured(config)?;
    if subject.is_empty() || subject.len() > 255 || subject.chars().any(char::is_control) {
        bail!("oidc-subject-invalid")
    }
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let valid: i64 = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM users WHERE id=? AND guest=0 AND state='active')",
        params![user_id],
        |r| r.get(0),
    )?;
    if valid == 0 {
        bail!("oidc-link-user-missing")
    }
    match tx.execute(
        "INSERT INTO oidc_identities(issuer,subject,user_id,created,last_login) VALUES(?,?,?,?,0)",
        params![oidc.issuer, subject, user_id, now],
    ) {
        Ok(_) => {}
        Err(rusqlite::Error::SqliteFailure(failure, _)) if failure.code == rusqlite::ErrorCode::ConstraintViolation => {
            bail!("oidc-identity-link-conflict")
        }
        Err(error) => return Err(error.into()),
    };
    tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'admin.oidc.linked','',?,?)",params![admin.id,json!({"user_id":user_id,"issuer":oidc.issuer,"subject_sha256":hex::encode(security::sha256(subject.as_bytes()))}).to_string(),now])?;
    tx.commit()?;
    Ok(
        json!({"v":1,"linked":true,"user_id":user_id,"subject_hint":hex::encode(&security::sha256(subject.as_bytes())[..6])}),
    )
}

pub fn admin_unlink(config: &Config, admin: &SessionUser, user_id: &str) -> Result<Value> {
    if admin.role != "admin" {
        bail!("forbidden")
    }
    let oidc = configured(config)?;
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed =
        tx.execute("DELETE FROM oidc_identities WHERE issuer=? AND user_id=?", params![oidc.issuer, user_id])?;
    if changed == 0 {
        bail!("oidc-link-not-found")
    }
    tx.execute("UPDATE sessions SET revoked=1 WHERE user_id=?", params![user_id])?;
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'admin.oidc.unlinked','',?,?)",
        params![admin.id, json!({"user_id":user_id,"issuer":oidc.issuer}).to_string(), now],
    )?;
    tx.commit()?;
    Ok(json!({"v":1,"unlinked":true,"user_id":user_id,"sessions_revoked":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json as AxumJson, Router,
        extract::{Form, State as AxumState},
        routing::{get, post},
    };
    use std::sync::Mutex;

    const TEST_RSA_DER_B64: &str = "MIIEowIBAAKCAQEAyPXu4+F/YporrgCH6CaSYwbZ/Dy0dRA+UR4ltk1Uz26AYAchFQnrISIqFzzaMOQZ7QoFaQdmFA2fiN9PKoa/fdNFIixiVz7iQArYzpSb4kEuDNEylHF23OkIoKU+uT0gn8uKW5DiCwu+ShJaej9e7RYzxKoBuSCbZoIes2B+8VSkN5em0hAPVLX5rQmLHdwnWrXWSg1nWkc6+WTYme1IAl4nUuSbekEdaMlLvi6iCbH+94mJItoOcQoiSgMArdUNXtDbig/uxnxDFlM/0j4F+C6uEI3BD4VtohA7bDdgtnmlzckWfpOZIWBin55ebB0Bx81+J+MZJBS5j94xea70cQIDAQABAoIBABaZYZYK49Jo2ASnVqFKxSeRu63b/cc0Xm2s4DzSEXmKSbGC27uL8/8z4lveogLhg/DeMaGQDXCv34L66eI0aRBzU9D2ANEi5zqgfaUtnSIihlU2qWN8JwvMwQWfz5/xOdv+fb6yWlk3ptyZl8crnTc4SfYR0EPLYO50L5OohF4LHaFZr85Ksf6fnNpUoWrfHQ3rdugllR5reE1l33pvTZ28FdOM6/cm37q3Ja92gZQMezZGT86SmL2MjMUtUTfP55uCewXWW3Xh8AObnIHbZ9SCZffGFPd34lmo/RNVohB8Yo/PDM/sk1a2Blwrvtf27oeEpzSPsmTYBR2+rU50h+kCgYEA7iOO157PZhl6b1FWpSzgDL2vWx9RLpmoOChZI1JRGbIRje9LyeOAJ1wS1YMluweEoCrJ+2/Nm1e7APHWnw8asRvBeixpI2tT7ZEYckb6YGSVGphYXlsdGvWoQInHIazUfe1lwd1cGU4jMPLfUaaUzXqIp47mYZWzJ46FEiMBzx8CgYEA2AiGpn21OSEOQ3/7BIabQ6J+2GkImHuvhR0cNjT2+j50oS60IzbsoK8sr/COLkQsJUBvCLOXIyIEgesZ42v5qyG2BbkG92RrB5cG+UJ2O39gPvywC5qashKe5+hjaj6Q+Qvj5ka3stdt7ORRvK6LhZErmGEIJYJ8vBzdouCDGm8CgYEAviYyZsVuQc5STxSZpOaCOGo13QLSpe0Xv0+obWXLUEM5dSYAVEKOD9+bQlWoCQFlyyafhV+uwz14GrcAcp1y6LyK7u0LPrbymx1icc1vGwz1afj/hsgmI2LIaFAbay4/thWbTQNeCO61dt5XpzDmXHRdLb4TAxSvqwRICUVeqm0CgYAElPm2Ikhrs8XHrLk4OVqlrpaeJGwoP8dTPXDRvYHXgOecW486h/mw1sZN3P5HAO8mwx0XxCdaeWg7ES91YV7kQEzKBkidiqWyfYOKWdyEGomCDH33YQoS6M4yAP3KzRTqE1R8F9fhlSwhsB4DsHgJFzEjhDtWAFSA8OPKhpSBRQKBgHcmC5pF4jvwsgESb3fLVEfpG28bOIIhj8uYLakvwmtt9+X99wtGIERR2L6zt/TwV+wROUyv8ntcwI/fugT45UqgKH6v77gYugrciU3z3d4+qfsRNj1XvHyESLxcfgCTqj3NABuSiKs6DBJNEpJQ33+6W3iEbhUxcGOdx0k0ZnZh";
    const TEST_RSA_N: &str = "yPXu4-F_YporrgCH6CaSYwbZ_Dy0dRA-UR4ltk1Uz26AYAchFQnrISIqFzzaMOQZ7QoFaQdmFA2fiN9PKoa_fdNFIixiVz7iQArYzpSb4kEuDNEylHF23OkIoKU-uT0gn8uKW5DiCwu-ShJaej9e7RYzxKoBuSCbZoIes2B-8VSkN5em0hAPVLX5rQmLHdwnWrXWSg1nWkc6-WTYme1IAl4nUuSbekEdaMlLvi6iCbH-94mJItoOcQoiSgMArdUNXtDbig_uxnxDFlM_0j4F-C6uEI3BD4VtohA7bDdgtnmlzckWfpOZIWBin55ebB0Bx81-J-MZJBS5j94xea70cQ";

    fn test_oidc() -> OidcConfig {
        OidcConfig {
            issuer: "https://id.example/realm".into(),
            client_id: "client".into(),
            client_secret: Arc::new("secret".into()),
            redirect_uri: "https://nas.example/api/v2/oidc/callback".into(),
            label: "SSO".into(),
            auto_provision: false,
            required_group: None,
        }
    }
    fn signed(claims: Value) -> String {
        use base64::engine::general_purpose::STANDARD;
        use jsonwebtoken::{EncodingKey, Header, encode};
        let der = STANDARD.decode(TEST_RSA_DER_B64).unwrap();
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("test-key".into());
        encode(&header, &claims, &EncodingKey::from_rsa_der(&der)).unwrap()
    }
    fn jwks() -> Value {
        json!({"keys":[{"kty":"RSA","use":"sig","alg":"RS256","kid":"test-key","n":TEST_RSA_N,"e":"AQAB"}]})
    }

    #[derive(Clone)]
    struct ProviderFixture {
        base: String,
        exchange: Arc<Mutex<ProviderExchange>>,
    }
    #[derive(Default)]
    struct ProviderExchange {
        id_token: String,
        challenge: String,
        seen: bool,
    }
    async fn provider_discovery(AxumState(provider): AxumState<ProviderFixture>) -> AxumJson<Value> {
        AxumJson(
            json!({"issuer":provider.base,"authorization_endpoint":format!("{}/authorize",provider.base),"token_endpoint":format!("{}/token",provider.base),"jwks_uri":format!("{}/jwks",provider.base),"id_token_signing_alg_values_supported":["RS256"],"token_endpoint_auth_methods_supported":["client_secret_basic"]}),
        )
    }
    async fn provider_jwks() -> AxumJson<Value> {
        AxumJson(jwks())
    }
    async fn provider_token(
        AxumState(provider): AxumState<ProviderFixture>,
        headers: HeaderMap,
        Form(form): Form<HashMap<String, String>>,
    ) -> Response {
        use base64::engine::general_purpose::STANDARD;
        let authorization = headers.get("authorization").and_then(|value| value.to_str().ok()).unwrap_or("");
        let mut exchange = provider.exchange.lock().unwrap();
        let verifier = form.get("code_verifier").cloned().unwrap_or_default();
        let challenge = URL_SAFE_NO_PAD.encode(security::sha256(verifier.as_bytes()));
        let valid = authorization == format!("Basic {}", STANDARD.encode("client:secret"))
            && form.get("grant_type").is_some_and(|value| value == "authorization_code")
            && form.get("code").is_some_and(|value| value == "fixture-code")
            && form.get("redirect_uri").is_some_and(|value| value == "https://nas.example/api/v2/oidc/callback")
            && challenge == exchange.challenge;
        if !valid {
            return StatusCode::BAD_REQUEST.into_response();
        }
        exchange.seen = true;
        (
            StatusCode::OK,
            AxumJson(json!({"access_token":"fixture-access","token_type":"Bearer","id_token":exchange.id_token})),
        )
            .into_response()
    }

    #[test]
    fn discovery_rejects_issuer_substitution_and_insecure_remote_endpoints() {
        let oidc = test_oidc();
        let good = json!({"issuer":oidc.issuer,"authorization_endpoint":"https://id.example/auth","token_endpoint":"https://id.example/token","jwks_uri":"https://id.example/jwks","id_token_signing_alg_values_supported":["RS256"],"token_endpoint_auth_methods_supported":["client_secret_basic"]});
        assert!(validate_discovery(&oidc, good).is_ok());
        let wrong = json!({"issuer":"https://evil.example","authorization_endpoint":"https://id.example/auth","token_endpoint":"https://id.example/token","jwks_uri":"https://id.example/jwks"});
        assert!(validate_discovery(&oidc, wrong).unwrap_err().to_string().contains("issuer-mismatch"));
        let insecure = json!({"issuer":oidc.issuer,"authorization_endpoint":"http://remote.example/auth","token_endpoint":"https://id.example/token","jwks_uri":"https://id.example/jwks"});
        assert!(validate_discovery(&oidc, insecure).is_err());
    }

    #[test]
    fn state_is_single_use_encrypted_and_cookie_bound() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        db::initialize(&config).unwrap();
        let (state, nonce, challenge) = store_state(&config, None, true).unwrap();
        assert!(state.len() >= 43 && nonce.len() >= 43 && challenge.len() >= 43);
        let conn = db::open(&config.db).unwrap();
        let raw: String =
            conn.query_row("SELECT hex(verifier_ciphertext) FROM oidc_login_states", [], |r| r.get(0)).unwrap();
        assert!(!raw.to_ascii_lowercase().contains(&state.to_ascii_lowercase()));
        drop(conn);
        let consumed = consume_state(&config, &state).unwrap();
        let verifier = security::aes_gcm_decrypt(
            &state_key(&config),
            &consumed.cipher_nonce,
            &pkce_aad(&state_hash(&config, &state)),
            &consumed.ciphertext,
        )
        .unwrap();
        assert_eq!(URL_SAFE_NO_PAD.encode(security::sha256(&verifier)), challenge);
        assert!(consume_state(&config, &state).is_err());
    }

    #[test]
    fn auto_username_is_stable_bounded_and_provider_scoped() {
        let claims = Claims {
            iss: "https://id.example".into(),
            sub: "subject-1".into(),
            aud: OneOrMany::One("client".into()),
            exp: 4_000_000_000,
            iat: None,
            nonce: "n".into(),
            azp: None,
            email: Some("alice@example.com".into()),
            email_verified: Some(true),
            preferred_username: Some("Alice Admin".into()),
            name: None,
            groups: None,
        };
        let username = auto_username(&claims);
        assert!(username.starts_with("AliceAdmin-"));
        assert!(username.len() <= 64);
        assert_eq!(username, auto_username(&claims));
    }

    #[test]
    fn public_start_rate_limit_allows_twenty_then_fails_closed() {
        let ip: std::net::IpAddr = "198.51.100.247".parse().unwrap();
        START_ATTEMPTS.lock().unwrap().remove(&ip);
        for _ in 0..START_RATE_LIMIT {
            check_start_rate(ip).unwrap()
        }
        assert!(check_start_rate(ip).unwrap_err().to_string().contains("rate-limited"));
        START_ATTEMPTS.lock().unwrap().remove(&ip);
    }

    #[test]
    fn id_token_requires_asymmetric_signature_exact_issuer_audience_azp_and_nonce() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        let oidc = test_oidc();
        let now = auth::now() as u64;
        let nonce = "browser-nonce";
        let base = json!({"iss":oidc.issuer,"sub":"subject-1","aud":oidc.client_id,"exp":now+300,"iat":now,"nonce":nonce,"email":"alice@example.com","email_verified":true});
        let token = signed(base.clone());
        let claims = validate_claims_with_config(&config, &oidc, &token, &jwks(), &nonce_hash(&config, nonce)).unwrap();
        assert_eq!(claims.sub, "subject-1");
        let mut bad_nonce = base.clone();
        bad_nonce["nonce"] = json!("attacker-nonce");
        assert!(
            validate_claims_with_config(&config, &oidc, &signed(bad_nonce), &jwks(), &nonce_hash(&config, nonce))
                .unwrap_err()
                .to_string()
                .contains("nonce-invalid")
        );
        let mut bad_audience = base.clone();
        bad_audience["aud"] = json!("other-client");
        assert!(
            validate_claims_with_config(&config, &oidc, &signed(bad_audience), &jwks(), &nonce_hash(&config, nonce))
                .is_err()
        );
        let mut multi = base.clone();
        multi["aud"] = json!(["client", "another-client"]);
        assert!(
            validate_claims_with_config(&config, &oidc, &signed(multi.clone()), &jwks(), &nonce_hash(&config, nonce))
                .unwrap_err()
                .to_string()
                .contains("authorized-party-invalid")
        );
        multi["azp"] = json!("client");
        assert!(
            validate_claims_with_config(&config, &oidc, &signed(multi), &jwks(), &nonce_hash(&config, nonce)).is_ok()
        );
        let mut wrong_issuer = base.clone();
        wrong_issuer["iss"] = json!("https://evil.example");
        assert!(
            validate_claims_with_config(&config, &oidc, &signed(wrong_issuer), &jwks(), &nonce_hash(&config, nonce))
                .is_err()
        );
        assert!(!allowed_algorithm(Algorithm::HS256));
        let mut tampered = token.into_bytes();
        let last = tampered.len() - 1;
        tampered[last] = if tampered[last] == b'A' { b'B' } else { b'A' };
        assert!(
            validate_claims_with_config(
                &config,
                &oidc,
                &String::from_utf8(tampered).unwrap(),
                &jwks(),
                &nonce_hash(&config, nonce)
            )
            .is_err()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn isolated_provider_completes_pkce_login_and_rejects_state_replay() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let exchange = Arc::new(Mutex::new(ProviderExchange::default()));
        let provider = ProviderFixture { base: base.clone(), exchange: Arc::clone(&exchange) };
        let app = Router::new()
            .route("/.well-known/openid-configuration", get(provider_discovery))
            .route("/token", post(provider_token))
            .route("/jwks", get(provider_jwks))
            .with_state(provider);
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let temp = tempfile::tempdir().unwrap();
        let mut config = Config::test(temp.path());
        fs::create_dir_all(config.root.join("homes")).unwrap();
        config.default_quota_user = u64::MAX;
        config.oidc = Some(Arc::new(OidcConfig {
            issuer: base.clone(),
            client_id: "client".into(),
            client_secret: Arc::new("secret".into()),
            redirect_uri: "https://nas.example/api/v2/oidc/callback".into(),
            label: "Fixture SSO".into(),
            auto_provision: true,
            required_group: None,
        }));
        db::initialize(&config).unwrap();
        let (url, state) = authorization_url(&config, None, true).await.unwrap();
        let authorization = Url::parse(&url).unwrap();
        let parameters = authorization.query_pairs().collect::<HashMap<_, _>>();
        let nonce = parameters.get("nonce").unwrap().to_string();
        let challenge = parameters.get("code_challenge").unwrap().to_string();
        assert_eq!(parameters.get("code_challenge_method").map(|value| value.as_ref()), Some("S256"));
        assert_eq!(parameters.get("response_type").map(|value| value.as_ref()), Some("code"));
        let now = auth::now() as u64;
        let id_token = signed(
            json!({"iss":base,"sub":"fixture-subject","aud":"client","exp":now+300,"iat":now,"nonce":nonce,"email":"fixture@example.com","email_verified":true,"preferred_username":"fixture-user","name":"Fixture User"}),
        );
        {
            let mut value = exchange.lock().unwrap();
            value.id_token = id_token;
            value.challenge = challenge;
        }
        let mut headers = HeaderMap::new();
        headers.insert("cookie", HeaderValue::from_str(&format!("shnas_oidc_state={state}")).unwrap());
        headers.insert("user-agent", HeaderValue::from_static("shNAS OIDC fixture"));
        headers.insert("x-nas-client-instance", HeaderValue::from_static("fixture-client-instance-0001"));
        let query = HashMap::from([("state".into(), state.clone()), ("code".into(), "fixture-code".into())]);
        let config = Arc::new(config);
        let response = callback_inner(Arc::clone(&config), &headers, &query).await.unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        let cookies =
            response.headers().get_all("set-cookie").iter().filter_map(|value| value.to_str().ok()).collect::<Vec<_>>();
        assert!(cookies.iter().any(|value| value.starts_with("__Host-nas_session=") && value.contains("; Secure")));
        assert!(cookies.iter().any(|value| value.starts_with("nas_csrf=") && value.contains("; Secure")));
        assert!(exchange.lock().unwrap().seen, "token endpoint must validate client auth and PKCE");
        let conn = db::open(&config.db).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM oidc_identities WHERE issuer=? AND subject='fixture-subject'",
                params![base],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM users WHERE username LIKE 'fixture-user-%' AND role='user' AND state='active'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("SELECT quota_bytes FROM users WHERE username LIKE 'fixture-user-%'", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            i64::MAX
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM oidc_login_states", [], |row| row.get::<_, i64>(0)).unwrap(),
            0
        );
        drop(conn);
        assert!(
            callback_inner(Arc::clone(&config), &headers, &query)
                .await
                .unwrap_err()
                .to_string()
                .contains("state-invalid")
        );
        server.abort();
    }
}
