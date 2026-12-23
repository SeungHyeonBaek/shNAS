use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, http_clients, lifecycle, pimdav, security,
};
use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, NaiveDate, Utc};
use reqwest::{Method, StatusCode};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};
use uuid::Uuid;

const APP_ID: &str = "google-calendar";
const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
const CALENDAR_BASE: &str = "https://www.googleapis.com/calendar/v3";
const FLOW_TTL: i64 = 600;
const DEFAULT_SYNC_INTERVAL: i64 = 300;
const CALENDAR_DISCOVERY_INTERVAL: i64 = 3600;
const MAX_CALENDARS: usize = 100;
const MAX_EVENT_PAGES: usize = 100;
const SCOPES: [&str; 2] = [
    "https://www.googleapis.com/auth/calendar.events",
    "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
];

#[derive(Clone)]
struct OAuthConfig {
    client_id: String,
    client_secret: String,
    redirect_uri: String,
}
#[derive(Clone)]
struct Account {
    refresh_cipher: Vec<u8>,
    refresh_nonce: Vec<u8>,
    access_cipher: Vec<u8>,
    access_nonce: Vec<u8>,
    access_expires: i64,
    last_calendar_list: i64,
}
#[derive(Clone)]
struct Link {
    id: String,
    local_collection_id: String,
    remote_calendar_id: String,
    access_role: String,
    sync_token: String,
}
#[derive(Clone)]
struct LocalEvent {
    payload: String,
    start_ts: Option<i64>,
    end_ts: Option<i64>,
    revision: i64,
    deleted: bool,
}
#[derive(Clone)]
struct MapRow {
    local_object_id: String,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: Option<i64>,
    refresh_token: Option<String>,
    scope: Option<String>,
}

fn oauth_redirect_uri() -> Result<String> {
    // Compose passes unset options as empty strings, so empty means "not set" here.
    let redirect_uri = ["NAS_GOOGLE_CALENDAR_REDIRECT_URI", "NAS_GOOGLE_REDIRECT_URI"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .map(|value| value.trim().to_owned())
        .find(|value| !value.is_empty())
        .or_else(|| {
            crate::public_origin::configured()
                .map(|origin| format!("{origin}/api/v2/integrations/google-calendar/callback"))
        })
        .unwrap_or_default();
    if redirect_uri.is_empty() {
        bail!("google-calendar-invalid-redirect")
    }
    let parsed = url::Url::parse(&redirect_uri).context("google-calendar-invalid-redirect")?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() {
        bail!("google-calendar-invalid-redirect")
    }
    Ok(redirect_uri)
}
fn oauth_config() -> Result<OAuthConfig> {
    let client_id = std::env::var("NAS_GOOGLE_CALENDAR_CLIENT_ID")
        .or_else(|_| std::env::var("NAS_GOOGLE_CLIENT_ID"))
        .unwrap_or_default()
        .trim()
        .to_owned();
    let client_secret = std::env::var("NAS_GOOGLE_CALENDAR_CLIENT_SECRET")
        .or_else(|_| std::env::var("NAS_GOOGLE_CLIENT_SECRET"))
        .unwrap_or_default()
        .trim()
        .to_owned();
    let redirect_uri = oauth_redirect_uri()?;
    if client_id.is_empty() || client_secret.is_empty() {
        bail!("google-calendar-not-configured")
    }
    Ok(OAuthConfig { client_id, client_secret, redirect_uri })
}

pub fn configured() -> bool {
    oauth_config().is_ok()
}
fn sync_interval() -> i64 {
    std::env::var("NAS_GOOGLE_CALENDAR_SYNC_SECONDS")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(DEFAULT_SYNC_INTERVAL)
        .clamp(60, 3600)
}
fn app_state(config: &Config) -> Result<Option<String>> {
    let conn = db::open_readonly(&config.db)?;
    conn.query_row("SELECT state FROM app_installs WHERE app_id=?", params![APP_ID], |row| row.get::<_, String>(0))
        .optional()
        .map_err(Into::into)
}
pub fn installed(config: &Config) -> bool {
    app_state(config).ok().flatten().as_deref() == Some("installed")
}
fn require_enabled(config: &Config) -> Result<()> {
    if !installed(config) {
        bail!("google-calendar-app-disabled")
    }
    oauth_config()?;
    Ok(())
}

fn secret_key(config: &Config) -> [u8; 32] {
    security::hmac_sha256(config.secret.as_ref(), b"shnas/google-calendar/secret-key/v1")
}
fn encrypt_secret(config: &Config, aad: &[u8], plain: &str) -> Result<(Vec<u8>, Vec<u8>)> {
    let (cipher, nonce) = security::aes_gcm_encrypt(&secret_key(config), aad, plain.as_bytes())?;
    Ok((cipher, nonce.to_vec()))
}
fn decrypt_secret(config: &Config, aad: &[u8], cipher: &[u8], nonce: &[u8]) -> Result<String> {
    String::from_utf8(security::aes_gcm_decrypt(&secret_key(config), nonce, aad, cipher)?).map_err(Into::into)
}
fn account_aad(owner: &str, kind: &str) -> Vec<u8> {
    format!("shnas/google-calendar/account/v1\0{owner}\0{kind}").into_bytes()
}
fn flow_aad(owner: &str, state_hash: &str) -> Vec<u8> {
    format!("shnas/google-calendar/flow/v1\0{owner}\0{state_hash}").into_bytes()
}
fn state_hash(state: &str) -> String {
    hex::encode(security::sha256(state.as_bytes()))
}
fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(security::sha256(verifier.as_bytes()))
}
fn safe_color(raw: &str) -> String {
    let value = raw.trim();
    if (value.len() == 7 || value.len() == 9)
        && value.starts_with('#')
        && value[1..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        value.to_ascii_uppercase()
    } else {
        "#4285F4FF".into()
    }
}
fn safe_calendar_name(raw: &str) -> String {
    let clean = raw.chars().filter(|ch| !ch.is_control()).collect::<String>();
    let clean = clean.trim();
    if clean.is_empty() { "Google Calendar".into() } else { clean.chars().take(128).collect() }
}
fn writable(role: &str) -> bool {
    matches!(role, "owner" | "writer")
}
fn remote_slug(owner: &str, remote: &str) -> String {
    let raw = format!("{owner}\0{remote}");
    format!("gcal-{}", &hex::encode(security::sha256(raw.as_bytes()))[..16])
}
fn remote_href(remote: &str) -> String {
    format!("g-{}.ics", &hex::encode(security::sha256(remote.as_bytes()))[..28])
}
fn remote_uid(calendar: &str, event: &str) -> String {
    let raw = format!("{calendar}\0{event}");
    format!("gcal-{}@shnas", &hex::encode(security::sha256(raw.as_bytes()))[..32])
}
fn esc_ical(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace(';', "\\;")
        .replace(',', "\\,")
}
fn unesc_ical(value: &str) -> String {
    value.replace("\\n", "\n").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\")
}
fn ical_property(payload: &str, name: &str) -> String {
    payload
        .replace("\r\n ", "")
        .replace("\r\n\t", "")
        .lines()
        .find_map(|line| {
            let (head, value) = line.split_once(':')?;
            if head.split(';').next()?.eq_ignore_ascii_case(name) { Some(unesc_ical(value)) } else { None }
        })
        .unwrap_or_default()
}
fn ical_all_day(payload: &str) -> bool {
    payload.lines().any(|line| {
        line.split_once(':').is_some_and(|(head, _)| {
            head.split(';').next().is_some_and(|name| name.eq_ignore_ascii_case("DTSTART"))
                && head.split(';').skip(1).any(|v| v.eq_ignore_ascii_case("VALUE=DATE"))
        })
    })
}
fn ical_utc(ts: i64) -> Result<String> {
    Ok(DateTime::<Utc>::from_timestamp(ts, 0)
        .context("google-calendar-invalid-time")?
        .format("%Y%m%dT%H%M%SZ")
        .to_string())
}
fn google_date(ts: i64) -> Result<String> {
    Ok(DateTime::<Utc>::from_timestamp(ts, 0).context("google-calendar-invalid-time")?.format("%Y-%m-%d").to_string())
}
fn google_datetime(ts: i64) -> Result<String> {
    Ok(DateTime::<Utc>::from_timestamp(ts, 0)
        .context("google-calendar-invalid-time")?
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string())
}

pub fn status(config: &Config, user: &SessionUser) -> Result<Value> {
    let state = app_state(config)?;
    let is_installed = state.as_deref() == Some("installed");
    let is_configured = configured();
    let conn = db::open_readonly(&config.db)?;
    let account = conn.query_row(
        "SELECT primary_calendar_id,account_label,state,last_sync,last_error,updated FROM google_calendar_accounts WHERE owner_id=?",
        params![user.id], |row| Ok(json!({
            "primary_calendar_id": row.get::<_, String>(0)?, "label": row.get::<_, String>(1)?,
            "state": row.get::<_, String>(2)?, "last_sync": row.get::<_, i64>(3)?,
            "last_error": row.get::<_, String>(4)?, "updated": row.get::<_, i64>(5)?
        })),
    ).optional()?;
    let calendars = if account.is_some() {
        let mut stmt = conn.prepare("SELECT local_collection_id,remote_calendar_id,access_role,color,last_sync,last_error FROM google_calendar_links WHERE owner_id=? ORDER BY remote_calendar_id LIMIT 101")?;
        stmt.query_map(params![user.id], |row| {
            let role = row.get::<_, String>(2)?;
            Ok(json!({"collection_id":row.get::<_,String>(0)?,"remote_id":row.get::<_,String>(1)?,"access_role":role,"writable":is_installed && writable(&role),"color":row.get::<_,String>(3)?,"last_sync":row.get::<_,i64>(4)?,"last_error":row.get::<_,String>(5)?}))
        })?.collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let pending:i64 = conn.query_row("SELECT count(*) FROM google_calendar_outbox o JOIN google_calendar_links l ON l.id=o.link_id WHERE l.owner_id=?", params![user.id], |row| row.get(0))?;
    let outbox_error = conn.query_row("SELECT o.last_error FROM google_calendar_outbox o JOIN google_calendar_links l ON l.id=o.link_id WHERE l.owner_id=? AND o.last_error<>'' ORDER BY o.updated DESC LIMIT 1", params![user.id], |row| row.get::<_,String>(0)).optional()?.unwrap_or_default();
    Ok(
        json!({"v":1,"app_installed":is_installed,"app_state":state.unwrap_or_else(||"available".into()),"configured":is_configured,"connected":account.is_some(),"account":account,"calendars":calendars,"outbox":{"pending":pending,"last_error":outbox_error},"redirect_uri":oauth_redirect_uri().unwrap_or_default()}),
    )
}

pub fn decorate_collections(config: &Config, owner: &str, collections: &mut [Value]) -> Result<()> {
    let integration_enabled = installed(config);
    let conn = db::open_readonly(&config.db)?;
    let mut stmt = conn.prepare(
        "SELECT local_collection_id,remote_calendar_id,access_role FROM google_calendar_links WHERE owner_id=?",
    )?;
    let rows = stmt
        .query_map(params![owner], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let map = rows.into_iter().map(|(local, remote, role)| (local, (remote, role))).collect::<HashMap<_, _>>();
    for collection in collections {
        let id = collection.get("id").and_then(Value::as_str).unwrap_or("");
        if let Some((remote, role)) = map.get(id) {
            collection["source"] = json!("google");
            collection["remote_id"] = json!(remote);
            collection["access_role"] = json!(role);
            collection["writable"] = json!(integration_enabled && writable(role));
        } else {
            collection["source"] = json!("local");
            collection["writable"] = json!(true);
        }
    }
    Ok(())
}

pub fn assert_local_write_tx(tx: &Transaction<'_>, collection_id: &str) -> Result<()> {
    let role = tx
        .query_row(
            "SELECT access_role FROM google_calendar_links WHERE local_collection_id=?",
            params![collection_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    if let Some(role) = role.as_deref() {
        let app = tx
            .query_row("SELECT state FROM app_installs WHERE app_id=?", params![APP_ID], |row| row.get::<_, String>(0))
            .optional()?;
        if app.as_deref() != Some("installed") || !writable(role) {
            bail!("pim-read-only-collection")
        }
    }
    Ok(())
}
pub fn managed_collection(config: &Config, owner: &str, collection_id: &str) -> Result<bool> {
    let conn = db::open_readonly(&config.db)?;
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM google_calendar_links WHERE owner_id=? AND local_collection_id=?)",
        params![owner, collection_id],
        |row| row.get::<_, i64>(0),
    )? != 0)
}
pub fn enqueue_change_tx(
    tx: &Transaction<'_>,
    collection_id: &str,
    object_id: &str,
    revision: i64,
    operation: &str,
) -> Result<()> {
    let link = tx
        .query_row(
            "SELECT id,access_role FROM google_calendar_links WHERE local_collection_id=?",
            params![collection_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let Some((link_id, role)) = link else { return Ok(()) };
    if !writable(&role) {
        bail!("pim-read-only-collection")
    }
    if !matches!(operation, "upsert" | "delete") {
        bail!("invalid-google-calendar-operation")
    }
    let now = auth::now();
    tx.execute("INSERT INTO google_calendar_outbox(local_object_id,link_id,operation,revision,attempts,retry_at,last_error,queued,updated) VALUES(?,?,?,?,0,0,'',?,?) ON CONFLICT(local_object_id) DO UPDATE SET link_id=excluded.link_id,operation=excluded.operation,revision=excluded.revision,attempts=0,retry_at=0,last_error='',queued=excluded.queued,updated=excluded.updated", params![object_id,link_id,operation,revision,now,now])?;
    Ok(())
}

pub fn connect_url(config: &Config, user: &SessionUser) -> Result<Value> {
    require_enabled(config)?;
    lifecycle::require_writable(config)?;
    if user.guest || user.state != "active" {
        bail!("forbidden")
    }
    let oauth = oauth_config()?;
    let state = security::random_token(32);
    let hash = state_hash(&state);
    let verifier = security::random_token(48);
    let verifier_challenge = challenge(&verifier);
    let (cipher, nonce) = encrypt_secret(config, &flow_aad(&user.id, &hash), &verifier)?;
    let now = auth::now();
    let conn = db::open(&config.db)?;
    conn.execute("DELETE FROM google_oauth_flows WHERE expires<=?", params![now])?;
    conn.execute("DELETE FROM google_oauth_flows WHERE owner_id=?", params![user.id])?;
    conn.execute("INSERT INTO google_oauth_flows(state_hash,owner_id,verifier_cipher,verifier_nonce,created,expires) VALUES(?,?,?,?,?,?)", params![hash,user.id,cipher,nonce,now,now+FLOW_TTL])?;
    let mut url = url::Url::parse(AUTH_URL)?;
    url.query_pairs_mut()
        .append_pair("client_id", &oauth.client_id)
        .append_pair("redirect_uri", &oauth.redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("scope", &SCOPES.join(" "))
        .append_pair("access_type", "offline")
        .append_pair("include_granted_scopes", "true")
        .append_pair("prompt", "consent")
        .append_pair("state", &state)
        .append_pair("code_challenge", &verifier_challenge)
        .append_pair("code_challenge_method", "S256");
    Ok(json!({"v":1,"authorization_url":url.as_str(),"expires":now+FLOW_TTL}))
}

async fn exchange_code(_config: &Config, code: &str, verifier: &str) -> Result<TokenResponse> {
    let oauth = oauth_config()?;
    let response = http_clients::google()
        .post(TOKEN_URL)
        .timeout(Duration::from_secs(20))
        .form(&[
            ("client_id", oauth.client_id.as_str()),
            ("client_secret", oauth.client_secret.as_str()),
            ("code", code),
            ("code_verifier", verifier),
            ("grant_type", "authorization_code"),
            ("redirect_uri", oauth.redirect_uri.as_str()),
        ])
        .send()
        .await
        .context("google-calendar-token-exchange")?;
    if !response.status().is_success() {
        bail!("google-calendar-token-exchange")
    }
    response.json::<TokenResponse>().await.context("google-calendar-token-exchange")
}
async fn refresh_access(config: &Config, owner: &str, refresh: &str) -> Result<TokenResponse> {
    let oauth = oauth_config()?;
    let response = http_clients::google()
        .post(TOKEN_URL)
        .timeout(Duration::from_secs(20))
        .form(&[
            ("client_id", oauth.client_id.as_str()),
            ("client_secret", oauth.client_secret.as_str()),
            ("refresh_token", refresh),
            ("grant_type", "refresh_token"),
        ])
        .send()
        .await
        .context("google-calendar-refresh-failed")?;
    if !response.status().is_success() {
        let conn = db::open(&config.db)?;
        let _ = conn.execute(
            "UPDATE google_calendar_accounts SET state='error',last_error='refresh-failed',updated=? WHERE owner_id=?",
            params![auth::now(), owner],
        );
        bail!("google-calendar-refresh-failed")
    }
    response.json::<TokenResponse>().await.context("google-calendar-refresh-failed")
}
fn load_account(config: &Config, owner: &str) -> Result<Account> {
    let conn = db::open_readonly(&config.db)?;
    conn.query_row("SELECT refresh_cipher,refresh_nonce,access_cipher,access_nonce,access_expires,last_calendar_list FROM google_calendar_accounts WHERE owner_id=?", params![owner], |row| Ok(Account { refresh_cipher:row.get(0)?,refresh_nonce:row.get(1)?,access_cipher:row.get(2)?,access_nonce:row.get(3)?,access_expires:row.get(4)?,last_calendar_list:row.get(5)? })).optional()?.context("google-calendar-not-connected")
}
async fn access_token(config: &Config, owner: &str) -> Result<String> {
    let account = load_account(config, owner)?;
    let now = auth::now();
    if account.access_expires > now + 60 && !account.access_cipher.is_empty() {
        return decrypt_secret(config, &account_aad(owner, "access"), &account.access_cipher, &account.access_nonce);
    }
    let refresh =
        decrypt_secret(config, &account_aad(owner, "refresh"), &account.refresh_cipher, &account.refresh_nonce)?;
    let token = refresh_access(config, owner, &refresh).await?;
    let (access_cipher, access_nonce) = encrypt_secret(config, &account_aad(owner, "access"), &token.access_token)?;
    let expires = now + token.expires_in.unwrap_or(3600).clamp(60, 86400);
    let conn = db::open(&config.db)?;
    if let Some(rotated) = token.refresh_token.as_deref().filter(|value| !value.trim().is_empty()) {
        let (refresh_cipher, refresh_nonce) = encrypt_secret(config, &account_aad(owner, "refresh"), rotated)?;
        conn.execute(
            "UPDATE google_calendar_accounts SET refresh_cipher=?,refresh_nonce=? WHERE owner_id=?",
            params![refresh_cipher, refresh_nonce, owner],
        )?;
    }
    conn.execute("UPDATE google_calendar_accounts SET access_cipher=?,access_nonce=?,access_expires=?,state='connected',last_error='',updated=? WHERE owner_id=?", params![access_cipher,access_nonce,expires,now,owner])?;
    Ok(token.access_token)
}

async fn google_json(method: Method, url: url::Url, token: &str, body: Option<&Value>) -> Result<(StatusCode, Value)> {
    let mut request = http_clients::google().request(method, url).bearer_auth(token).timeout(Duration::from_secs(30));
    if let Some(value) = body {
        request = request.json(value)
    }
    let response = request.send().await.context("google-calendar-unreachable")?;
    let status = response.status();
    let bytes = response.bytes().await.context("google-calendar-unreachable")?;
    let value = if bytes.is_empty() {
        json!({})
    } else {
        serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|_| json!({}))
    };
    Ok((status, value))
}
async fn calendar_list(token: &str) -> Result<Vec<Value>> {
    let mut items = Vec::new();
    let mut page_token = String::new();
    for _ in 0..8 {
        let mut url = url::Url::parse(&format!("{CALENDAR_BASE}/users/me/calendarList"))?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("maxResults", "250").append_pair("minAccessRole", "reader");
            if !page_token.is_empty() {
                query.append_pair("pageToken", &page_token);
            }
        }
        let (status, value) = google_json(Method::GET, url, token, None).await?;
        if !status.is_success() {
            bail!("google-calendar-list-failed")
        }
        items.extend(value.get("items").and_then(Value::as_array).cloned().unwrap_or_default());
        if items.len() > MAX_CALENDARS {
            bail!("google-calendar-too-many-calendars")
        }
        let Some(next) = value.get("nextPageToken").and_then(Value::as_str).filter(|value| !value.is_empty()) else {
            break;
        };
        page_token = next.to_owned();
    }
    Ok(items)
}

fn ensure_calendar_links(config: &Config, owner: &str, items: &[Value]) -> Result<usize> {
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut count = 0usize;
    let mut seen = HashSet::new();
    for item in items.iter().take(MAX_CALENDARS) {
        let remote = item.get("id").and_then(Value::as_str).unwrap_or("").trim();
        if remote.is_empty() {
            continue;
        }
        let role = item.get("accessRole").and_then(Value::as_str).unwrap_or("reader");
        if !matches!(role, "reader" | "writer" | "owner") {
            continue;
        }
        seen.insert(remote.to_owned());
        let summary = item
            .get("summaryOverride")
            .or_else(|| item.get("summary"))
            .and_then(Value::as_str)
            .unwrap_or("Google Calendar");
        let display = safe_calendar_name(summary);
        let color = safe_color(item.get("backgroundColor").and_then(Value::as_str).unwrap_or("#4285F4"));
        let existing = tx
            .query_row(
                "SELECT id,local_collection_id FROM google_calendar_links WHERE owner_id=? AND remote_calendar_id=?",
                params![owner, remote],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        let (local_id, link_id) = if let Some((link, local)) = existing {
            tx.execute(
                "UPDATE pim_collections SET display_name=?,color=?,updated=? WHERE id=? AND owner_id=?",
                params![display, color, now, local, owner],
            )?;
            (local, link)
        } else {
            let local = Uuid::new_v4().to_string();
            let link = Uuid::new_v4().to_string();
            let slug = remote_slug(owner, remote);
            tx.execute("INSERT INTO pim_collections(id,owner_id,kind,slug,display_name,description,color,created,updated) VALUES(?,?,'calendar',?,?,?,?,?,?)", params![local,owner,slug,display,"Google Calendar",color,now,now])?;
            tx.execute("INSERT INTO google_calendar_links(id,owner_id,local_collection_id,remote_calendar_id,access_role,color,selected,sync_token,last_sync,last_error,created,updated) VALUES(?,?,?,?,?,?,1,'',0,'',?,?)", params![link,owner,local,remote,role,color,now,now])?;
            (local, link)
        };
        tx.execute("UPDATE google_calendar_links SET access_role=?,color=?,selected=1,updated=? WHERE id=? AND local_collection_id=?", params![role,color,now,link_id,local_id])?;
        count += 1;
    }
    let stale = {
        let mut stmt =
            tx.prepare("SELECT remote_calendar_id,local_collection_id FROM google_calendar_links WHERE owner_id=?")?;
        stmt.query_map(params![owner], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (remote, local) in stale {
        if !seen.contains(&remote) {
            tx.execute("DELETE FROM pim_collections WHERE id=? AND owner_id=?", params![local, owner])?;
        }
    }
    tx.commit()?;
    Ok(count)
}

pub async fn complete_oauth(config: &Config, state: &str, code: &str) -> Result<String> {
    require_enabled(config)?;
    lifecycle::require_writable(config)?;
    if state.len() < 20 || state.len() > 256 || code.is_empty() || code.len() > 4096 {
        bail!("google-calendar-oauth-invalid")
    }
    let hash = state_hash(state);
    let now = auth::now();
    let conn = db::open(&config.db)?;
    let flow = conn
        .query_row(
            "SELECT owner_id,verifier_cipher,verifier_nonce,expires FROM google_oauth_flows WHERE state_hash=?",
            params![hash],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?
        .context("google-calendar-oauth-expired")?;
    if flow.3 <= now {
        let _ = conn.execute("DELETE FROM google_oauth_flows WHERE state_hash=?", params![hash]);
        bail!("google-calendar-oauth-expired")
    }
    let verifier = decrypt_secret(config, &flow_aad(&flow.0, &hash), &flow.1, &flow.2)?;
    drop(conn);
    let _ = load_user(config, &flow.0)?;
    let token = exchange_code(config, code, &verifier).await?;
    let refresh = token.refresh_token.clone().context("google-calendar-refresh-token-missing")?;
    let calendars = calendar_list(&token.access_token).await?;
    let primary = calendars
        .iter()
        .find(|item| item.get("primary").and_then(Value::as_bool) == Some(true))
        .or_else(|| calendars.first())
        .context("google-calendar-no-calendars")?;
    let primary_id = primary.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
    let label = primary
        .get("summary")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .unwrap_or(&primary_id)
        .chars()
        .take(200)
        .collect::<String>();
    let (refresh_cipher, refresh_nonce) = encrypt_secret(config, &account_aad(&flow.0, "refresh"), &refresh)?;
    let (access_cipher, access_nonce) = encrypt_secret(config, &account_aad(&flow.0, "access"), &token.access_token)?;
    let expires = now + token.expires_in.unwrap_or(3600).clamp(60, 86400);
    let scopes = token.scope.unwrap_or_else(|| SCOPES.join(" "));
    let conn = db::open(&config.db)?;
    conn.execute("INSERT INTO google_calendar_accounts(owner_id,primary_calendar_id,account_label,refresh_cipher,refresh_nonce,access_cipher,access_nonce,access_expires,scopes,state,last_sync,last_calendar_list,last_error,created,updated) VALUES(?,?,?,?,?,?,?,?,?,'connected',0,?,'',?,?) ON CONFLICT(owner_id) DO UPDATE SET primary_calendar_id=excluded.primary_calendar_id,account_label=excluded.account_label,refresh_cipher=excluded.refresh_cipher,refresh_nonce=excluded.refresh_nonce,access_cipher=excluded.access_cipher,access_nonce=excluded.access_nonce,access_expires=excluded.access_expires,scopes=excluded.scopes,state='connected',last_calendar_list=excluded.last_calendar_list,last_error='',updated=excluded.updated", params![flow.0,primary_id,label,refresh_cipher,refresh_nonce,access_cipher,access_nonce,expires,scopes,now,now,now])?;
    conn.execute("DELETE FROM google_oauth_flows WHERE state_hash=?", params![hash])?;
    drop(conn);
    ensure_calendar_links(config, &flow.0, &calendars)?;
    Ok(flow.0)
}

pub async fn disconnect(config: &Config, user: &SessionUser) -> Result<Value> {
    lifecycle::require_writable(config)?;
    if let Ok(account) = load_account(config, &user.id) {
        if let Ok(refresh) =
            decrypt_secret(config, &account_aad(&user.id, "refresh"), &account.refresh_cipher, &account.refresh_nonce)
        {
            let _ = http_clients::google()
                .post(REVOKE_URL)
                .timeout(Duration::from_secs(8))
                .form(&[("token", refresh.as_str())])
                .send()
                .await;
        }
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let collections = {
        let mut stmt = tx.prepare("SELECT local_collection_id FROM google_calendar_links WHERE owner_id=?")?;
        stmt.query_map(params![user.id], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    tx.execute("DELETE FROM google_calendar_accounts WHERE owner_id=?", params![user.id])?;
    for id in collections {
        tx.execute("DELETE FROM pim_collections WHERE id=? AND owner_id=?", params![id, user.id])?;
    }
    tx.execute("DELETE FROM google_oauth_flows WHERE owner_id=?", params![user.id])?;
    tx.commit()?;
    Ok(json!({"v":1,"connected":false}))
}

fn load_user(config: &Config, id: &str) -> Result<SessionUser> {
    let conn = db::open_readonly(&config.db)?;
    conn.query_row("SELECT id,username,role,state,quota_bytes,must_change_password,session_epoch,guest,created,COALESCE(password_changed,0),COALESCE(privacy_mode,0),COALESCE(display_name,''),COALESCE(email,''),COALESCE(timezone,''),COALESCE(locale,'') FROM users WHERE id=? AND state='active'", params![id], |r| Ok(SessionUser { id:r.get(0)?,username:r.get(1)?,role:r.get(2)?,state:r.get(3)?,quota_bytes:r.get(4)?,must_change_password:r.get::<_,i64>(5)?!=0,session_epoch:r.get(6)?,guest:r.get::<_,i64>(7)?!=0,created:r.get(8)?,password_changed:r.get(9)?,privacy_mode:r.get::<_,i64>(10)?!=0,display_name:r.get(11)?,email:r.get(12)?,timezone:r.get(13)?,locale:r.get(14)?,csrf:String::new(),sid:String::new(),restricted:false,device_id:String::new() })).optional()?.context("user-not-found")
}
fn links(config: &Config, owner: &str) -> Result<Vec<Link>> {
    let conn = db::open_readonly(&config.db)?;
    let mut stmt = conn.prepare("SELECT id,local_collection_id,remote_calendar_id,access_role,sync_token FROM google_calendar_links WHERE owner_id=? ORDER BY remote_calendar_id")?;
    stmt.query_map(params![owner], |row| {
        Ok(Link {
            id: row.get(0)?,
            local_collection_id: row.get(1)?,
            remote_calendar_id: row.get(2)?,
            access_role: row.get(3)?,
            sync_token: row.get(4)?,
        })
    })?
    .collect::<rusqlite::Result<Vec<_>>>()
    .map_err(Into::into)
}

fn google_time(value: &Value) -> Result<(i64, bool, String)> {
    if let Some(date) = value.get("date").and_then(Value::as_str) {
        let parsed = NaiveDate::parse_from_str(date, "%Y-%m-%d").context("google-calendar-invalid-event")?;
        let ts = parsed.and_hms_opt(0, 0, 0).context("google-calendar-invalid-event")?.and_utc().timestamp();
        return Ok((ts, true, date.to_owned()));
    }
    let raw = value.get("dateTime").and_then(Value::as_str).context("google-calendar-invalid-event")?;
    let parsed = DateTime::parse_from_rfc3339(raw).context("google-calendar-invalid-event")?;
    Ok((parsed.timestamp(), false, String::new()))
}
fn google_event_ics(calendar: &str, event: &Value) -> Result<String> {
    let id = event.get("id").and_then(Value::as_str).context("google-calendar-invalid-event")?;
    let (start, all_day, start_date) = google_time(event.get("start").context("google-calendar-invalid-event")?)?;
    let (end, end_all, end_date) = google_time(event.get("end").context("google-calendar-invalid-event")?)?;
    if all_day != end_all || end < start {
        bail!("google-calendar-invalid-event")
    }
    let summary = event.get("summary").and_then(Value::as_str).unwrap_or("");
    let location = event.get("location").and_then(Value::as_str).unwrap_or("");
    let description = event.get("description").and_then(Value::as_str).unwrap_or("");
    let uid = remote_uid(calendar, id);
    let (start_prop, end_prop) = if all_day {
        (
            format!("DTSTART;VALUE=DATE:{}", start_date.replace('-', "")),
            format!("DTEND;VALUE=DATE:{}", end_date.replace('-', "")),
        )
    } else {
        (format!("DTSTART:{}", ical_utc(start)?), format!("DTEND:{}", ical_utc(end)?))
    };
    Ok(format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//shNAS//Google Calendar 1.0//EN\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:{}\r\n{start_prop}\r\n{end_prop}\r\nSUMMARY:{}\r\nLOCATION:{}\r\nDESCRIPTION:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_utc(auth::now())?,
        esc_ical(summary),
        esc_ical(location),
        esc_ical(description)
    ))
}
fn local_event_google(event: &LocalEvent) -> Result<Value> {
    let start = event.start_ts.context("google-calendar-invalid-local-event")?;
    let end = event.end_ts.context("google-calendar-invalid-local-event")?;
    let all_day = ical_all_day(&event.payload);
    let (start_value, end_value) = if all_day {
        (json!({"date":google_date(start)?}), json!({"date":google_date(end)?}))
    } else {
        (
            json!({"dateTime":google_datetime(start)?,"timeZone":"UTC"}),
            json!({"dateTime":google_datetime(end)?,"timeZone":"UTC"}),
        )
    };
    Ok(
        json!({"summary":ical_property(&event.payload,"SUMMARY"),"location":ical_property(&event.payload,"LOCATION"),"description":ical_property(&event.payload,"DESCRIPTION"),"start":start_value,"end":end_value}),
    )
}

fn pending_remote_ids(config: &Config, link_id: &str) -> Result<HashSet<String>> {
    let conn = db::open_readonly(&config.db)?;
    let mut stmt = conn.prepare("SELECT m.remote_event_id FROM google_calendar_event_map m JOIN google_calendar_outbox o ON o.local_object_id=m.local_object_id WHERE m.link_id=?")?;
    Ok(stmt.query_map(params![link_id], |row| row.get::<_, String>(0))?.filter_map(Result::ok).collect())
}
fn map_for_remote(config: &Config, link_id: &str, remote: &str) -> Result<Option<MapRow>> {
    let conn = db::open_readonly(&config.db)?;
    conn.query_row(
        "SELECT local_object_id FROM google_calendar_event_map WHERE link_id=? AND remote_event_id=?",
        params![link_id, remote],
        |row| Ok(MapRow { local_object_id: row.get(0)? }),
    )
    .optional()
    .map_err(Into::into)
}
fn active_href(config: &Config, id: &str) -> Result<Option<String>> {
    let conn = db::open_readonly(&config.db)?;
    conn.query_row("SELECT href FROM pim_objects WHERE id=? AND deleted=0", params![id], |row| row.get::<_, String>(0))
        .optional()
        .map_err(Into::into)
}
fn store_map(
    config: &Config,
    link: &Link,
    local: &str,
    remote: &str,
    etag: &str,
    updated: &str,
    revision: i64,
) -> Result<()> {
    let conn = db::open(&config.db)?;
    conn.execute("INSERT INTO google_calendar_event_map(link_id,local_object_id,remote_event_id,remote_etag,remote_updated,local_revision) VALUES(?,?,?,?,?,?) ON CONFLICT(link_id,remote_event_id) DO UPDATE SET local_object_id=excluded.local_object_id,remote_etag=excluded.remote_etag,remote_updated=excluded.remote_updated,local_revision=excluded.local_revision", params![link.id,local,remote,etag,updated,revision])?;
    Ok(())
}

async fn pull_link(config: &Config, user: &SessionUser, link: &Link, token: &str) -> Result<usize> {
    let mut sync_token = link.sync_token.clone();
    let mut full = sync_token.is_empty();
    let mut page_token = String::new();
    let mut pages = 0usize;
    let mut seen = HashSet::new();
    let pending = pending_remote_ids(config, &link.id)?;
    let mut changed = 0usize;
    loop {
        pages += 1;
        if pages > MAX_EVENT_PAGES {
            bail!("google-calendar-event-limit")
        }
        let encoded = urlencoding::encode(&link.remote_calendar_id);
        let mut url = url::Url::parse(&format!("{CALENDAR_BASE}/calendars/{encoded}/events"))?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("singleEvents", "true").append_pair("showDeleted", "true").append_pair("maxResults", "2500");
            if !sync_token.is_empty() {
                q.append_pair("syncToken", &sync_token);
            }
            if !page_token.is_empty() {
                q.append_pair("pageToken", &page_token);
            }
        }
        let (status, value) = google_json(Method::GET, url, token, None).await?;
        if status == StatusCode::GONE && !sync_token.is_empty() {
            sync_token.clear();
            full = true;
            page_token.clear();
            pages = 0;
            seen.clear();
            continue;
        }
        if !status.is_success() {
            bail!("google-calendar-sync-failed")
        }
        for event in value.get("items").and_then(Value::as_array).into_iter().flatten() {
            let remote = event.get("id").and_then(Value::as_str).unwrap_or("");
            if remote.is_empty() {
                continue;
            }
            seen.insert(remote.to_owned());
            if pending.contains(remote) {
                continue;
            }
            let mapping = map_for_remote(config, &link.id, remote)?;
            if event.get("status").and_then(Value::as_str) == Some("cancelled") {
                if let Some(mapped) = mapping {
                    let _ = pimdav::sync_delete_calendar_object(config, user, &mapped.local_object_id);
                    let conn = db::open(&config.db)?;
                    conn.execute(
                        "DELETE FROM google_calendar_event_map WHERE link_id=? AND remote_event_id=?",
                        params![link.id, remote],
                    )?;
                    changed += 1;
                }
                continue;
            }
            let payload = google_event_ics(&link.remote_calendar_id, event)?;
            let href = if let Some(mapped) = mapping.as_ref() {
                active_href(config, &mapped.local_object_id)?.unwrap_or_else(|| remote_href(remote))
            } else {
                remote_href(remote)
            };
            let existing_owned = mapping.as_ref().and_then(|m| {
                active_href(config, &m.local_object_id).ok().flatten().map(|_| m.local_object_id.clone())
            });
            let result = pimdav::sync_upsert_calendar_object(
                config,
                user,
                &link.local_collection_id,
                &href,
                &payload,
                existing_owned.as_deref(),
            )?;
            store_map(
                config,
                link,
                &result.id,
                remote,
                event.get("etag").and_then(Value::as_str).unwrap_or(""),
                event.get("updated").and_then(Value::as_str).unwrap_or(""),
                result.revision,
            )?;
            changed += 1;
        }
        if let Some(next) = value.get("nextPageToken").and_then(Value::as_str) {
            page_token = next.to_owned();
            continue;
        }
        let next_sync = value
            .get("nextSyncToken")
            .and_then(Value::as_str)
            .context("google-calendar-sync-token-missing")?
            .to_owned();
        if full {
            let conn = db::open_readonly(&config.db)?;
            let mut stmt =
                conn.prepare("SELECT remote_event_id,local_object_id FROM google_calendar_event_map WHERE link_id=?")?;
            let mapped = stmt
                .query_map(params![link.id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(stmt);
            drop(conn);
            for (remote, local) in mapped {
                if !seen.contains(&remote) && !pending.contains(&remote) {
                    let _ = pimdav::sync_delete_calendar_object(config, user, &local);
                    let conn = db::open(&config.db)?;
                    conn.execute(
                        "DELETE FROM google_calendar_event_map WHERE link_id=? AND remote_event_id=?",
                        params![link.id, remote],
                    )?;
                    changed += 1;
                }
            }
        }
        let conn = db::open(&config.db)?;
        let now = auth::now();
        conn.execute(
            "UPDATE google_calendar_links SET sync_token=?,last_sync=?,last_error='',updated=? WHERE id=?",
            params![next_sync, now, now, link.id],
        )?;
        break;
    }
    Ok(changed)
}

fn load_outbox(config: &Config, owner: &str) -> Result<Vec<(String, String, i64, Link, LocalEvent, Option<String>)>> {
    let conn = db::open_readonly(&config.db)?;
    let now = auth::now();
    let mut stmt=conn.prepare("SELECT o.local_object_id,o.operation,o.revision,l.id,l.local_collection_id,l.remote_calendar_id,l.access_role,l.sync_token,p.payload,p.start_ts,p.end_ts,p.revision,p.deleted,m.remote_event_id FROM google_calendar_outbox o JOIN google_calendar_links l ON l.id=o.link_id JOIN pim_objects p ON p.id=o.local_object_id LEFT JOIN google_calendar_event_map m ON m.link_id=l.id AND m.local_object_id=o.local_object_id WHERE l.owner_id=? AND o.retry_at<=? ORDER BY o.queued LIMIT 100")?;
    stmt.query_map(params![owner, now], |row| {
        let local_id: String = row.get(0)?;
        Ok((
            local_id,
            row.get(1)?,
            row.get(2)?,
            Link {
                id: row.get(3)?,
                local_collection_id: row.get(4)?,
                remote_calendar_id: row.get(5)?,
                access_role: row.get(6)?,
                sync_token: row.get(7)?,
            },
            LocalEvent {
                payload: row.get(8)?,
                start_ts: row.get(9)?,
                end_ts: row.get(10)?,
                revision: row.get(11)?,
                deleted: row.get::<_, i64>(12)? != 0,
            },
            row.get(13)?,
        ))
    })?
    .collect::<rusqlite::Result<Vec<_>>>()
    .map_err(Into::into)
}
fn outbox_fail(config: &Config, local: &str, revision: i64, error: &str) -> Result<()> {
    let conn = db::open(&config.db)?;
    let attempts: i64 = conn
        .query_row("SELECT attempts FROM google_calendar_outbox WHERE local_object_id=?", params![local], |row| {
            row.get(0)
        })
        .optional()?
        .unwrap_or(0)
        + 1;
    let delay = (30i64.saturating_mul(1i64 << attempts.min(8))).min(3600);
    conn.execute("UPDATE google_calendar_outbox SET attempts=?,retry_at=?,last_error=?,updated=? WHERE local_object_id=? AND revision=?",params![attempts,auth::now()+delay,error.chars().take(200).collect::<String>(),auth::now(),local,revision])?;
    Ok(())
}
async fn push_outbox(config: &Config, owner: &str, token: &str) -> Result<usize> {
    let rows = load_outbox(config, owner)?;
    let mut pushed = 0usize;
    for (local, op, out_rev, link, event, remote) in rows {
        if !writable(&link.access_role) {
            let _ = outbox_fail(config, &local, out_rev, "calendar-read-only");
            continue;
        }
        let result = async {
            let encoded_calendar = urlencoding::encode(&link.remote_calendar_id);
            if op == "delete" || event.deleted {
                if let Some(remote_id) = remote.as_deref() {
                    let url = url::Url::parse(&format!(
                        "{CALENDAR_BASE}/calendars/{encoded_calendar}/events/{}",
                        urlencoding::encode(remote_id)
                    ))?;
                    let (status, _) = google_json(Method::DELETE, url, token, None).await?;
                    if !(status.is_success() || matches!(status, StatusCode::NOT_FOUND | StatusCode::GONE)) {
                        bail!("google-calendar-delete-failed")
                    }
                }
                let conn = db::open(&config.db)?;
                conn.execute(
                    "DELETE FROM google_calendar_event_map WHERE link_id=? AND local_object_id=?",
                    params![link.id, local],
                )?;
                return Ok::<_, anyhow::Error>(());
            }
            let body = local_event_google(&event)?;
            let (method, url) = if let Some(remote_id) = remote.as_deref() {
                (
                    Method::PATCH,
                    url::Url::parse(&format!(
                        "{CALENDAR_BASE}/calendars/{encoded_calendar}/events/{}",
                        urlencoding::encode(remote_id)
                    ))?,
                )
            } else {
                (Method::POST, url::Url::parse(&format!("{CALENDAR_BASE}/calendars/{encoded_calendar}/events"))?)
            };
            let (status, value) = google_json(method, url, token, Some(&body)).await?;
            if !status.is_success() {
                bail!("google-calendar-write-failed")
            }
            let remote_id = value
                .get("id")
                .and_then(Value::as_str)
                .or(remote.as_deref())
                .context("google-calendar-write-failed")?;
            store_map(
                config,
                &link,
                &local,
                remote_id,
                value.get("etag").and_then(Value::as_str).unwrap_or(""),
                value.get("updated").and_then(Value::as_str).unwrap_or(""),
                event.revision,
            )?;
            Ok(())
        }
        .await;
        match result {
            Ok(()) => {
                let conn = db::open(&config.db)?;
                conn.execute(
                    "DELETE FROM google_calendar_outbox WHERE local_object_id=? AND revision=?",
                    params![local, out_rev],
                )?;
                pushed += 1
            }
            Err(error) => {
                let _ = outbox_fail(config, &local, out_rev, &error.to_string());
            }
        }
    }
    Ok(pushed)
}

async fn rediscover(config: &Config, owner: &str, token: &str, force: bool) -> Result<usize> {
    let account = load_account(config, owner)?;
    if !force && account.last_calendar_list + CALENDAR_DISCOVERY_INTERVAL > auth::now() {
        return Ok(0);
    }
    let items = calendar_list(token).await?;
    let count = ensure_calendar_links(config, owner, &items)?;
    let conn = db::open(&config.db)?;
    let now = auth::now();
    conn.execute(
        "UPDATE google_calendar_accounts SET last_calendar_list=?,updated=? WHERE owner_id=?",
        params![now, now, owner],
    )?;
    Ok(count)
}

pub async fn sync_owner(config: &Config, owner: &str, force_discovery: bool) -> Result<Value> {
    require_enabled(config)?;
    if lifecycle::is_read_only(config) {
        bail!("read-only")
    };
    let user = load_user(config, owner)?;
    if user.guest {
        bail!("forbidden")
    }
    let token = access_token(config, owner).await?;
    let _ = rediscover(config, owner, &token, force_discovery).await?;
    let pushed = push_outbox(config, owner, &token).await?;
    let mut pulled = 0usize;
    let mut errors = Vec::new();
    for link in links(config, owner)? {
        match pull_link(config, &user, &link, &token).await {
            Ok(n) => pulled += n,
            Err(error) => {
                let message = error.to_string().chars().take(200).collect::<String>();
                let conn = db::open(&config.db)?;
                let _ = conn.execute(
                    "UPDATE google_calendar_links SET last_error=?,updated=? WHERE id=?",
                    params![message, auth::now(), link.id],
                );
                errors.push(format!("{}:{message}", link.remote_calendar_id));
            }
        }
    }
    let now = auth::now();
    let conn = db::open(&config.db)?;
    let last_error = errors.first().cloned().unwrap_or_default();
    conn.execute(
        "UPDATE google_calendar_accounts SET last_sync=?,state=?,last_error=?,updated=? WHERE owner_id=?",
        params![now, if errors.is_empty() { "connected" } else { "error" }, last_error, now, owner],
    )?;
    Ok(json!({"v":1,"pushed":pushed,"pulled":pulled,"errors":errors,"last_sync":now}))
}
pub async fn sync_user(config: &Config, user: &SessionUser) -> Result<Value> {
    sync_owner(config, &user.id, true).await
}
pub async fn sync_due(config: Arc<Config>) -> Result<usize> {
    if !installed(&config) || !configured() || lifecycle::is_read_only(&config) {
        return Ok(0);
    }
    let cutoff = auth::now() - sync_interval();
    let owners = {
        let conn = db::open_readonly(&config.db)?;
        let mut stmt=conn.prepare("SELECT owner_id FROM google_calendar_accounts WHERE state IN ('connected','error') AND last_sync<=? ORDER BY last_sync LIMIT 4")?;
        stmt.query_map(params![cutoff], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut done = 0;
    for owner in owners {
        if sync_owner(&config, &owner, false).await.is_ok() {
            done += 1
        }
    }
    Ok(done)
}
pub fn spawn_sync_loop(config: Arc<Config>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            let _ = sync_due(Arc::clone(&config)).await;
        }
    });
}

pub fn purge_app_data(config: &Config) -> Result<()> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let collections = {
        let mut stmt = tx.prepare("SELECT local_collection_id FROM google_calendar_links")?;
        stmt.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    tx.execute("DELETE FROM google_calendar_accounts", [])?;
    tx.execute("DELETE FROM google_oauth_flows", [])?;
    for id in collections {
        tx.execute("DELETE FROM pim_collections WHERE id=?", params![id])?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pkce_and_secret_storage_are_domain_separated() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        let verifier = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~";
        assert_eq!(challenge(verifier), URL_SAFE_NO_PAD.encode(security::sha256(verifier.as_bytes())));
        let aad = account_aad("u1", "refresh");
        let (cipher, nonce) = encrypt_secret(&config, &aad, "refresh-secret").unwrap();
        assert_ne!(cipher, b"refresh-secret");
        assert_eq!(decrypt_secret(&config, &aad, &cipher, &nonce).unwrap(), "refresh-secret");
        assert!(decrypt_secret(&config, &account_aad("u2", "refresh"), &cipher, &nonce).is_err());
    }
    #[test]
    fn local_google_event_projection_preserves_all_day_and_text() {
        let event=LocalEvent{payload:"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART;VALUE=DATE:20260902\r\nDTEND;VALUE=DATE:20260903\r\nSUMMARY:Plan\\, review\r\nLOCATION:Seoul\r\nDESCRIPTION:Line\\nTwo\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n".into(),start_ts:Some(1788307200),end_ts:Some(1788393600),revision:1,deleted:false};
        let value = local_event_google(&event).unwrap();
        assert_eq!(value["summary"], "Plan, review");
        assert_eq!(value["start"]["date"], "2026-09-02");
        assert_eq!(value["end"]["date"], "2026-09-03");
    }
    #[test]
    fn google_timed_event_becomes_valid_utc_ical() {
        let event = json!({"id":"evt-1","summary":"Meeting\r\nSecond line","start":{"dateTime":"2026-09-02T10:00:00+09:00"},"end":{"dateTime":"2026-09-02T11:00:00+09:00"}});
        let payload = google_event_ics("primary", &event).unwrap();
        assert!(payload.contains("DTSTART:20260902T010000Z"));
        assert!(payload.contains("SUMMARY:Meeting\\nSecond line"));
        assert!(!payload.contains("Meeting\r"));
    }
    #[test]
    fn calendar_discovery_decorates_roles_and_prunes_removed_links() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('g-user','g_user','user','x',0,'active',1)",[]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='pim'", []).unwrap();
        drop(conn);
        let long_name = format!("{}\nignored", "X".repeat(180));
        let first = json!([{"id":"primary@example.test","summary":long_name,"primary":true,"accessRole":"owner","backgroundColor":"#4285F4"},{"id":"shared@example.test","summary":"Shared","accessRole":"reader","backgroundColor":"#34A853"}]);
        ensure_calendar_links(&config, "g-user", first.as_array().unwrap()).unwrap();
        let mut collections = pimdav::api_collections(
            &config,
            &load_user(&config, "g-user").unwrap(),
            Some("calendar"),
        )
        .unwrap()["collections"]
            .as_array()
            .unwrap()
            .clone();
        decorate_collections(&config, "g-user", &mut collections).unwrap();
        let primary = collections.iter().find(|v| v["remote_id"] == "primary@example.test").unwrap();
        assert_eq!(primary["writable"], false);
        assert!(primary["display_name"].as_str().unwrap().chars().count() <= 128);
        assert!(!primary["display_name"].as_str().unwrap().chars().any(char::is_control));
        crate::apps::install_for_test(&config, APP_ID, "").unwrap();
        decorate_collections(&config, "g-user", &mut collections).unwrap();
        let primary = collections.iter().find(|v| v["remote_id"] == "primary@example.test").unwrap();
        assert_eq!(primary["writable"], true);
        let shared = collections.iter().find(|v| v["remote_id"] == "shared@example.test").unwrap();
        assert_eq!(shared["writable"], false);
        assert_eq!(shared["source"], "google");
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE app_installs SET state='disabled' WHERE app_id=?", params![APP_ID]).unwrap();
        drop(conn);
        decorate_collections(&config, "g-user", &mut collections).unwrap();
        let primary = collections.iter().find(|v| v["remote_id"] == "primary@example.test").unwrap();
        assert_eq!(primary["writable"], false);
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE app_installs SET state='installed' WHERE app_id=?", params![APP_ID]).unwrap();
        drop(conn);
        let second = json!([{"id":"primary@example.test","summary":"Primary renamed","primary":true,"accessRole":"writer","backgroundColor":"#4285F4"}]);
        ensure_calendar_links(&config, "g-user", second.as_array().unwrap()).unwrap();
        let conn = db::open_readonly(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM google_calendar_links WHERE owner_id='g-user'", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM pim_collections WHERE owner_id='g-user' AND display_name='Shared'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }
}
