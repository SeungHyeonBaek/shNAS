use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, security, sync_tokens,
};
use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use data_encoding::BASE32_NOPAD;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{LazyLock, Mutex},
};
use subtle::ConstantTimeEq;

const ENROLLMENT_TTL: i64 = 600;
const POLL_INTERVAL: i64 = 5;
const CAPACITY: i64 = 2048;
const RATE_WINDOW: i64 = 60;
const START_RATE_LIMIT: usize = 10;
const APPROVAL_RATE_LIMIT: usize = 20;
const POLL_RATE_LIMIT: usize = 180;
const RATE_KEYS: usize = 10_000;

static START_ATTEMPTS: LazyLock<Mutex<HashMap<IpAddr, Vec<i64>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static APPROVAL_ATTEMPTS: LazyLock<Mutex<HashMap<String, Vec<i64>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static POLL_ATTEMPTS: LazyLock<Mutex<HashMap<IpAddr, Vec<i64>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartRequest {
    pub v: i64,
    pub name: String,
    pub ttl_days: i64,
    pub secret_challenge: String,
    #[serde(default)]
    pub scope: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PollRequest {
    pub v: i64,
    pub id: String,
    pub client_secret: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeRequest {
    pub v: i64,
    pub user_code: String,
    #[serde(default)]
    pub scope: Option<String>,
}

fn check_rate<K: Eq + std::hash::Hash + Clone>(
    map: &Mutex<HashMap<K, Vec<i64>>>,
    key: K,
    limit: usize,
    now: i64,
) -> Result<()> {
    let mut values = map.lock().map_err(|_| anyhow!("sync-enrollment-rate-unavailable"))?;
    values.retain(|_, attempts| {
        attempts.retain(|time| now - *time < RATE_WINDOW);
        !attempts.is_empty()
    });
    if !values.contains_key(&key) && values.len() >= RATE_KEYS {
        bail!("sync-enrollment-busy")
    }
    let attempts = values.entry(key).or_default();
    if attempts.len() >= limit {
        bail!("sync-enrollment-rate-limited")
    }
    attempts.push(now);
    Ok(())
}

fn secret_challenge(secret: &str) -> [u8; 32] {
    security::sha256(secret.as_bytes())
}
fn code_hash(config: &Config, normalized: &str) -> [u8; 32] {
    let mut data = b"shnas/sync-enrollment/code/v1\0".to_vec();
    data.extend_from_slice(normalized.as_bytes());
    security::hmac_sha256(config.secret.as_ref(), &data)
}
fn id_hint(id: &str) -> String {
    hex::encode(&security::sha256(id.as_bytes())[..6])
}
fn delivery_key(secret: &str) -> [u8; 32] {
    let mut data = b"shnas/sync-enrollment/delivery/v1\0".to_vec();
    data.extend_from_slice(secret.as_bytes());
    security::sha256(&data)
}
fn delivery_aad(id: &str) -> Vec<u8> {
    let mut data = b"shnas/sync-enrollment/token/v1\0".to_vec();
    data.extend_from_slice(id.as_bytes());
    data
}

fn normalize_code(raw: &str) -> Result<String> {
    let value = raw.chars().filter(|value| !matches!(*value, '-' | ' ')).collect::<String>().to_ascii_uppercase();
    if value.len() != 8 || !value.bytes().all(|value| value.is_ascii_uppercase() || value.is_ascii_digit()) {
        bail!("sync-enrollment-not-found")
    }
    Ok(value)
}
fn display_code(normalized: &str) -> String {
    format!("{}-{}", &normalized[..4], &normalized[4..])
}
fn new_code() -> String {
    let seed = security::random_token(32);
    BASE32_NOPAD.encode(&security::sha256(seed.as_bytes())[..5])
}
fn valid_id(value: &str) -> bool {
    (20..=64).contains(&value.len())
        && value.bytes().all(|value| value.is_ascii_alphanumeric() || matches!(value, b'_' | b'-'))
}
fn valid_secret(value: &str) -> bool {
    (43..=128).contains(&value.len()) && !value.chars().any(char::is_whitespace) && value.is_ascii()
}

fn prune(tx: &Transaction<'_>, now: i64) -> Result<usize> {
    tx.execute("UPDATE sync_tokens SET revoked=1 WHERE revoked=0 AND id IN (SELECT issued_token_id FROM sync_device_enrollments WHERE expires<=? AND state!='acknowledged' AND issued_token_id IS NOT NULL)",params![now])?;
    Ok(tx.execute("DELETE FROM sync_device_enrollments WHERE expires<=?", params![now])?)
}

fn response(version: i64, scope: &str, mut value: Value) -> Value {
    value["v"] = json!(version);
    if version == 2 {
        value["scope"] = json!(scope)
    };
    value
}

struct Enrollment {
    id: String,
    challenge: Vec<u8>,
    name: String,
    ttl: i64,
    state: String,
    owner: Option<String>,
    epoch: Option<i64>,
    created: i64,
    expires: i64,
    approved: i64,
    last_poll: i64,
    ciphertext: Option<Vec<u8>>,
    nonce: Option<Vec<u8>>,
    token_id: Option<String>,
    version: i64,
    scope: String,
    approval_sid: Option<String>,
    approval_seal: Option<Vec<u8>>,
}

fn load(conn: &Connection, id: &str) -> Result<Enrollment> {
    let row=conn.query_row("SELECT id,secret_challenge,device_name,ttl_days,state,owner_id,session_epoch,created,expires,approved,last_poll,token_ciphertext,token_nonce,issued_token_id,protocol_version,scope,approval_session_id,approval_seal FROM sync_device_enrollments WHERE id=?",params![id],|r|Ok(Enrollment{
        id:r.get(0)?,challenge:r.get(1)?,name:r.get(2)?,ttl:r.get(3)?,state:r.get(4)?,owner:r.get(5)?,epoch:r.get(6)?,created:r.get(7)?,expires:r.get(8)?,approved:r.get(9)?,last_poll:r.get(10)?,ciphertext:r.get(11)?,nonce:r.get(12)?,token_id:r.get(13)?,version:r.get(14)?,scope:r.get(15)?,approval_sid:r.get(16)?,approval_seal:r.get(17)?,
    })).optional()?.context("sync-enrollment-invalid")?;
    if !matches!(row.version, 1 | 2)
        || !sync_tokens::valid_scope(&row.scope)
        || (row.version == 1 && row.scope != "home")
    {
        bail!("sync-enrollment-invalid")
    }
    Ok(row)
}

fn by_code(conn: &Connection, config: &Config, code: &str) -> Result<Enrollment> {
    let hash = code_hash(config, code);
    let id: String = conn
        .query_row("SELECT id FROM sync_device_enrollments WHERE user_code_hash=?", params![hash.as_slice()], |r| {
            r.get(0)
        })
        .optional()?
        .context("sync-enrollment-not-found")?;
    load(conn, &id)
}

fn approval_seal(
    config: &Config,
    row: &Enrollment,
    owner: &str,
    epoch: i64,
    sid: &str,
    approved: i64,
) -> Result<[u8; 32]> {
    let mut data = b"shnas/sync-enrollment/approval/v2\0".to_vec();
    data.extend(serde_json::to_vec(&(
        row.version,
        &row.id,
        &row.challenge,
        &row.name,
        row.ttl,
        &row.scope,
        row.created,
        row.expires,
        owner,
        epoch,
        sid,
        approved,
    ))?);
    Ok(security::hmac_sha256(config.secret.as_ref(), &data))
}

fn approved_principal(conn: &Connection, config: &Config, row: &Enrollment, now: i64) -> Result<SessionUser> {
    let owner = row.owner.as_deref().context("sync-enrollment-invalid")?;
    let epoch = row.epoch.context("sync-enrollment-invalid")?;
    let sid = row.approval_sid.as_deref().context("sync-enrollment-forbidden")?;
    let expected = approval_seal(config, row, owner, epoch, sid, row.approved)?;
    if row
        .approval_seal
        .as_deref()
        .is_none_or(|stored| stored.len() != 32 || !bool::from(stored.ct_eq(expected.as_slice())))
    {
        bail!("sync-enrollment-forbidden")
    }
    let user = sync_tokens::principal_in(conn, owner, epoch)?;
    sync_tokens::require_approval_session(conn, &user, sid, now)?;
    auth::scope_root_checked(conn, config, &user, &row.scope, false)
        .map_err(|_| anyhow!("sync-token-scope-forbidden"))?;
    Ok(user)
}

pub fn start(config: &Config, ip: IpAddr, request: StartRequest) -> Result<Value> {
    let now = auth::now();
    check_rate(&START_ATTEMPTS, ip, START_RATE_LIMIT, now)?;
    let scope = sync_tokens::version_scope(request.v, request.scope.as_deref())
        .map_err(|_| anyhow!("invalid-sync-enrollment-dto"))?;
    let name = request.name.trim();
    if !sync_tokens::valid_name(name) {
        bail!("invalid-sync-token-name")
    }
    if !(1..=365).contains(&request.ttl_days) {
        bail!("invalid-sync-token-ttl")
    }
    let challenge = URL_SAFE_NO_PAD
        .decode(request.secret_challenge.as_bytes())
        .map_err(|_| anyhow!("invalid-sync-enrollment-secret"))?;
    if challenge.len() != 32 {
        bail!("invalid-sync-enrollment-secret")
    }
    let expires = now + ENROLLMENT_TTL;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    prune(&tx, now)?;
    let count: i64 = tx.query_row("SELECT count(*) FROM sync_device_enrollments", [], |row| row.get(0))?;
    if count >= CAPACITY {
        bail!("sync-enrollment-busy")
    }
    let mut created = None;
    for _ in 0..8 {
        let id = security::random_token(18);
        let code = new_code();
        let hash = code_hash(config, &code);
        let inserted=tx.execute("INSERT INTO sync_device_enrollments(id,secret_challenge,user_code_hash,device_name,ttl_days,state,created,expires,protocol_version,scope) VALUES(?,?,?,?,?,'pending',?,?,?,?) ON CONFLICT DO NOTHING",params![id,challenge,hash.as_slice(),name,request.ttl_days,now,expires,request.v,scope])?;
        if inserted == 1 {
            created = Some((id, code));
            break;
        }
    }
    let (id, code) = created.context("sync-enrollment-random-collision")?;
    tx.commit()?;
    Ok(response(
        request.v,
        scope,
        json!({"id":id,"user_code":display_code(&code),"verification_uri":"/","verification_uri_complete":format!("/?sync_enroll={}",display_code(&code)),"expires_in":ENROLLMENT_TTL,"interval":POLL_INTERVAL}),
    ))
}

pub fn browser_status(config: &Config, user: &SessionUser, rate_key: String, raw_code: &str) -> Result<Value> {
    if user.guest || user.restricted || user.must_change_password || user.state != "active" {
        bail!("sync-enrollment-forbidden")
    }
    let now = auth::now();
    check_rate(&APPROVAL_ATTEMPTS, rate_key, APPROVAL_RATE_LIMIT, now)?;
    let code = normalize_code(raw_code)?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    prune(&tx, now)?;
    let row = by_code(&tx, config, &code)?;
    auth::scope_root_checked(&tx, config, user, &row.scope, false)
        .map_err(|_| anyhow!("sync-token-scope-forbidden"))?;
    let name = sync_tokens::scope_name(&tx, &row.scope)?;
    tx.commit()?;
    let mut result = response(
        row.version,
        &row.scope,
        json!({"user_code":display_code(&code),"name":row.name,"ttl_days":row.ttl,"state":row.state,"created":row.created,"expires":row.expires}),
    );
    if row.version == 2 {
        result["scope_name"] = json!(name)
    }
    Ok(result)
}

fn decide(config: &Config, user: &SessionUser, rate_key: String, request: CodeRequest, approve: bool) -> Result<Value> {
    if user.guest || user.restricted || user.must_change_password || user.state != "active" {
        bail!("sync-enrollment-forbidden")
    }
    let requested_scope = sync_tokens::version_scope(request.v, request.scope.as_deref())
        .map_err(|_| anyhow!("invalid-sync-enrollment-dto"))?;
    let now = auth::now();
    check_rate(&APPROVAL_ATTEMPTS, rate_key, APPROVAL_RATE_LIMIT, now)?;
    let code = normalize_code(&request.user_code)?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    prune(&tx, now)?;
    let row = by_code(&tx, config, &code)?;
    if request.v != row.version || requested_scope != row.scope {
        bail!("sync-enrollment-scope-mismatch")
    }
    if row.state != "pending" {
        bail!("sync-enrollment-not-pending")
    }
    let current = sync_tokens::principal_in(&tx, &user.id, user.session_epoch)?;
    sync_tokens::require_approval_session(&tx, &current, &user.sid, now)?;
    auth::scope_root_checked(&tx, config, &current, &row.scope, false)
        .map_err(|_| anyhow!("sync-token-scope-forbidden"))?;
    let seal = approval_seal(config, &row, &user.id, user.session_epoch, &user.sid, now)?;
    let state = if approve { "approved" } else { "denied" };
    let changed=tx.execute("UPDATE sync_device_enrollments SET state=?,owner_id=?,session_epoch=?,approved=?,approval_session_id=?,approval_seal=? WHERE id=? AND state='pending'",params![state,user.id,user.session_epoch,now,user.sid,seal.as_slice(),row.id])?;
    if changed != 1 {
        bail!("sync-enrollment-not-pending")
    }
    tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)",params![user.id,if approve{"sync.enrollment.approve"}else{"sync.enrollment.deny"},"",json!({"enrollment_hint":id_hint(&row.id),"device_name":row.name,"protocol_version":row.version,"scope":row.scope}).to_string(),now])?;
    tx.commit()?;
    Ok(response(row.version, &row.scope, json!({"user_code":display_code(&code),"state":state,"approved":approve})))
}

pub fn approve(config: &Config, user: &SessionUser, rate_key: String, request: CodeRequest) -> Result<Value> {
    decide(config, user, rate_key, request, true)
}
pub fn deny(config: &Config, user: &SessionUser, rate_key: String, request: CodeRequest) -> Result<Value> {
    decide(config, user, rate_key, request, false)
}

fn verify_secret(stored: &[u8], secret: &str) -> Result<()> {
    if !valid_secret(secret) || stored.len() != 32 || !bool::from(stored.ct_eq(secret_challenge(secret).as_slice())) {
        bail!("sync-enrollment-invalid")
    }
    Ok(())
}

pub fn poll(config: &Config, ip: IpAddr, request: PollRequest) -> Result<(u16, Value)> {
    if !matches!(request.v, 1 | 2) || !valid_id(&request.id) {
        bail!("sync-enrollment-invalid")
    }
    let now = auth::now();
    check_rate(&POLL_ATTEMPTS, ip, POLL_RATE_LIMIT, now)?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    prune(&tx, now)?;
    let row = load(&tx, &request.id)?;
    verify_secret(&row.challenge, &request.client_secret)?;
    if request.v != row.version {
        bail!("sync-enrollment-invalid")
    }
    if row.expires <= now {
        bail!("sync-enrollment-expired")
    }
    if row.last_poll > 0 && now < row.last_poll + POLL_INTERVAL {
        bail!("sync-enrollment-slow-down")
    }
    tx.execute("UPDATE sync_device_enrollments SET last_poll=? WHERE id=?", params![now, request.id])?;
    match row.state.as_str() {
        "pending" => {
            tx.commit()?;
            Ok((
                202,
                response(
                    row.version,
                    &row.scope,
                    json!({"status":"pending","interval":POLL_INTERVAL,"expires_in":row.expires-now}),
                ),
            ))
        }
        "denied" => {
            tx.execute("DELETE FROM sync_device_enrollments WHERE id=?", params![request.id])?;
            tx.commit()?;
            Ok((403, response(row.version, &row.scope, json!({"status":"denied"}))))
        }
        "approved" => {
            let user = approved_principal(&tx, config, &row, now)?;
            let issued = sync_tokens::issue_scoped_in_transaction(
                config,
                &tx,
                &user.id,
                user.session_epoch,
                &row.name,
                row.ttl,
                now,
                true,
                row.version,
                &row.scope,
            )?;
            let (ciphertext, nonce) = security::aes_gcm_encrypt(
                &delivery_key(&request.client_secret),
                &delivery_aad(&request.id),
                issued.token.as_bytes(),
            )?;
            let changed=tx.execute("UPDATE sync_device_enrollments SET state='delivered',token_ciphertext=?,token_nonce=?,issued_token_id=?,delivered=? WHERE id=? AND state='approved'",params![ciphertext,nonce.as_slice(),issued.id,now,request.id])?;
            if changed != 1 {
                bail!("sync-enrollment-invalid")
            }
            tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'sync.enrollment.deliver','',?,?)",params![user.id,json!({"enrollment_hint":id_hint(&request.id),"token_id":issued.id,"device_name":row.name,"scope":row.scope,"protocol_version":row.version,"expires":issued.expires}).to_string(),now])?;
            tx.commit()?;
            Ok((
                200,
                response(
                    row.version,
                    &row.scope,
                    json!({"status":"authorized","token":issued.token,"token_id":issued.id,"expires":issued.expires,"name":issued.name}),
                ),
            ))
        }
        "delivered" => {
            let user = approved_principal(&tx, config, &row, now)?;
            let token_id = row.token_id.as_deref().context("sync-enrollment-invalid")?;
            validate_delivery_token(&tx, &row, &user, token_id, now, true)?;
            let token = security::aes_gcm_decrypt(
                &delivery_key(&request.client_secret),
                row.nonce.as_deref().context("sync-enrollment-invalid")?,
                &delivery_aad(&request.id),
                row.ciphertext.as_deref().context("sync-enrollment-invalid")?,
            )?;
            let token = String::from_utf8(token)?;
            tx.commit()?;
            Ok((
                200,
                response(
                    row.version,
                    &row.scope,
                    json!({"status":"authorized","token":token,"token_id":token_id,"name":row.name}),
                ),
            ))
        }
        _ => bail!("sync-enrollment-invalid"),
    }
}

fn validate_delivery_token(
    conn: &Connection,
    row: &Enrollment,
    user: &SessionUser,
    token_id: &str,
    now: i64,
    pending: bool,
) -> Result<()> {
    let valid:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM sync_tokens t LEFT JOIN sync_token_scopes s ON s.token_id=t.id WHERE t.id=? AND t.owner_id=? AND t.session_epoch=? AND t.revoked=? AND t.expires>? AND COALESCE(s.protocol_version,1)=? AND COALESCE(s.scope,t.scope)=?)",params![token_id,user.id,user.session_epoch,i64::from(pending),now,row.version,row.scope],|r|r.get(0))?;
    if !valid {
        bail!("sync-enrollment-invalid")
    };
    Ok(())
}

pub fn acknowledge(config: &Config, ip: IpAddr, request: PollRequest) -> Result<Value> {
    if !matches!(request.v, 1 | 2) || !valid_id(&request.id) {
        bail!("sync-enrollment-invalid")
    }
    let now = auth::now();
    check_rate(&POLL_ATTEMPTS, ip, POLL_RATE_LIMIT, now)?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    prune(&tx, now)?;
    let row = load(&tx, &request.id)?;
    verify_secret(&row.challenge, &request.client_secret)?;
    if request.v != row.version || !matches!(row.state.as_str(), "delivered" | "acknowledged") {
        bail!("sync-enrollment-invalid")
    }
    let user = approved_principal(&tx, config, &row, now)?;
    let token_id = row.token_id.as_deref().context("sync-enrollment-invalid")?;
    validate_delivery_token(&tx, &row, &user, token_id, now, row.state == "delivered")?;
    if row.state == "acknowledged" {
        tx.commit()?;
        return Ok(response(row.version, &row.scope, json!({"acknowledged":true})));
    }
    let activated = tx.execute(
        "UPDATE sync_tokens SET revoked=0 WHERE id=? AND owner_id=? AND session_epoch=? AND revoked=1 AND expires>?",
        params![token_id, user.id, user.session_epoch, now],
    )?;
    if activated != 1 {
        bail!("sync-enrollment-invalid")
    }
    let changed=tx.execute("UPDATE sync_device_enrollments SET state='acknowledged',token_ciphertext=NULL,token_nonce=NULL WHERE id=? AND state='delivered'",params![request.id])?;
    if changed != 1 {
        bail!("sync-enrollment-invalid")
    }
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'sync.enrollment.acknowledge','',?,?)",
        params![
            user.id,
            json!({"enrollment_hint":id_hint(&request.id),"token_id":token_id,"scope":row.scope}).to_string(),
            now
        ],
    )?;
    tx.commit()?;
    Ok(response(row.version, &row.scope, json!({"acknowledged":true})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        net::{IpAddr, Ipv4Addr},
    };
    fn setup() -> (tempfile::TempDir, Config, SessionUser) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data");
        fs::create_dir(&root).unwrap();
        let mut config = Config::test(&root);
        config.default_quota_user = 1024 * 1024;
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,guest,created) VALUES('pair-user','pair','user','x',1000,'active',0,7,0,1)",[]).unwrap();
        conn.execute(
            "INSERT INTO sessions(id,user_id,csrf,expires,epoch,created) VALUES('s','pair-user','x',?,7,1)",
            params![auth::now() + 3600],
        )
        .unwrap();
        let user = SessionUser {
            id: "pair-user".into(),
            username: "pair".into(),
            role: "user".into(),
            state: "active".into(),
            quota_bytes: 1000,
            must_change_password: false,
            session_epoch: 7,
            guest: false,
            created: 1,
            password_changed: 1,
            privacy_mode: false,
            csrf: "x".into(),
            sid: "s".into(),
            restricted: false,
            device_id: String::new(),
            display_name: String::new(),
            email: String::new(),
            timezone: String::new(),
            locale: String::new(),
        };
        (temp, config, user)
    }
    fn request(secret: &str) -> StartRequest {
        StartRequest {
            v: 1,
            scope: None,
            name: "Workstation".into(),
            ttl_days: 30,
            secret_challenge: URL_SAFE_NO_PAD.encode(secret_challenge(secret)),
        }
    }
    #[test]
    fn enrollment_is_code_hashed_approved_delivered_replayable_until_ack_and_secret_bound() {
        let (_temp, config, user) = setup();
        let ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 20));
        START_ATTEMPTS.lock().unwrap().remove(&ip);
        POLL_ATTEMPTS.lock().unwrap().remove(&ip);
        let secret = "client-secret-with-more-than-forty-three-characters-0001";
        let started = start(&config, ip, request(secret)).unwrap();
        let id = started["id"].as_str().unwrap();
        let code = started["user_code"].as_str().unwrap();
        let conn = db::open(&config.db).unwrap();
        let(raw_code_count,challenge_len):(i64,i64)=conn.query_row("SELECT count(*) FILTER(WHERE instr(hex(user_code_hash),?)>0),length(secret_challenge) FROM sync_device_enrollments",params![normalize_code(code).unwrap()],|row|Ok((row.get(0)?,row.get(1)?))).unwrap();
        assert_eq!(raw_code_count, 0);
        assert_eq!(challenge_len, 32);
        drop(conn);
        assert_eq!(
            poll(&config, ip, PollRequest { v: 1, id: id.into(), client_secret: secret.into() }).unwrap().0,
            202
        );
        approve(&config, &user, "pair-user".into(), CodeRequest { v: 1, scope: None, user_code: code.into() }).unwrap();
        db::open(&config.db)
            .unwrap()
            .execute("UPDATE sync_device_enrollments SET last_poll=0 WHERE id=?", params![id])
            .unwrap();
        let first = poll(&config, ip, PollRequest { v: 1, id: id.into(), client_secret: secret.into() }).unwrap();
        assert_eq!(first.0, 200);
        let token = first.1["token"].as_str().unwrap().to_owned();
        assert!(token.starts_with("st1."));
        let conn = db::open(&config.db).unwrap();
        let ciphertext: String =
            conn.query_row("SELECT hex(token_ciphertext) FROM sync_device_enrollments", [], |row| row.get(0)).unwrap();
        assert!(!ciphertext.to_ascii_lowercase().contains(&hex::encode(token.as_bytes())));
        assert_eq!(
            conn.query_row("SELECT revoked FROM sync_tokens WHERE owner_id='pair-user'", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        conn.execute("UPDATE sync_device_enrollments SET last_poll=0 WHERE id=?", params![id]).unwrap();
        drop(conn);
        let repeat = poll(&config, ip, PollRequest { v: 1, id: id.into(), client_secret: secret.into() }).unwrap();
        assert_eq!(repeat.1["token"], token);
        acknowledge(&config, ip, PollRequest { v: 1, id: id.into(), client_secret: secret.into() }).unwrap();
        acknowledge(&config, ip, PollRequest { v: 1, id: id.into(), client_secret: secret.into() }).unwrap();
        let conn = db::open(&config.db).unwrap();
        assert_eq!(conn.query_row("SELECT count(*) FROM sync_device_enrollments WHERE state='acknowledged' AND token_ciphertext IS NULL AND token_nonce IS NULL",[],|row|row.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(
            conn.query_row("SELECT count(*) FROM sync_tokens WHERE owner_id='pair-user' AND revoked=0", [], |row| row
                .get::<_, i64>(
                0
            ))
            .unwrap(),
            1
        )
    }
    #[test]
    fn wrong_secret_and_session_epoch_change_fail_closed() {
        let (_temp, config, user) = setup();
        let ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 21));
        START_ATTEMPTS.lock().unwrap().remove(&ip);
        let secret = "client-secret-with-more-than-forty-three-characters-0002";
        let started = start(&config, ip, request(secret)).unwrap();
        let id = started["id"].as_str().unwrap();
        let code = started["user_code"].as_str().unwrap();
        assert!(
            poll(
                &config,
                ip,
                PollRequest {
                    v: 1,
                    id: id.into(),
                    client_secret: "wrong-client-secret-with-more-than-forty-three-000".into()
                }
            )
            .is_err()
        );
        approve(&config, &user, "pair-user-epoch".into(), CodeRequest { v: 1, scope: None, user_code: code.into() })
            .unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE users SET session_epoch=8 WHERE id='pair-user'", []).unwrap();
        drop(conn);
        assert!(
            poll(&config, ip, PollRequest { v: 1, id: id.into(), client_secret: secret.into() })
                .unwrap_err()
                .to_string()
                .contains("forbidden")
        )
    }

    fn scoped_start(config: &Config, ip: IpAddr, scope: &str, secret: &str) -> Value {
        start(
            config,
            ip,
            StartRequest {
                v: 2,
                name: "Scoped PC".into(),
                ttl_days: 7,
                secret_challenge: URL_SAFE_NO_PAD.encode(secret_challenge(secret)),
                scope: Some(scope.into()),
            },
        )
        .unwrap()
    }
    fn approve_v2(config: &Config, user: &SessionUser, started: &Value, scope: &str, key: &str) {
        approve(
            config,
            user,
            key.into(),
            CodeRequest { v: 2, user_code: started["user_code"].as_str().unwrap().into(), scope: Some(scope.into()) },
        )
        .unwrap();
    }
    fn poll_request(started: &Value, secret: &str) -> PollRequest {
        PollRequest { v: 2, id: started["id"].as_str().unwrap().into(), client_secret: secret.into() }
    }

    #[test]
    fn v2_approval_displays_and_binds_exact_namespace_and_keeps_v1_separate() {
        let (_temp, config, user) = setup();
        let ip = "198.51.100.32".parse().unwrap();
        let secret = "scope-client-secret-with-at-least-forty-three-characters-001";
        let started = scoped_start(&config, ip, "shared", secret);
        let status =
            browser_status(&config, &user, "scope-status".into(), started["user_code"].as_str().unwrap()).unwrap();
        assert_eq!(status["v"], 2);
        assert_eq!(status["scope"], "shared");
        assert_eq!(status["scope_name"], "Shared");
        let code = started["user_code"].as_str().unwrap();
        assert!(
            approve(
                &config,
                &user,
                "wrong-scope".into(),
                CodeRequest { v: 2, user_code: code.into(), scope: Some("home".into()) }
            )
            .is_err()
        );
        assert!(
            approve(&config, &user, "wrong-version".into(), CodeRequest { v: 1, user_code: code.into(), scope: None })
                .is_err()
        );
        approve_v2(&config, &user, &started, "shared", "correct-scope");
        assert!(
            poll(
                &config,
                ip,
                PollRequest { v: 1, id: started["id"].as_str().unwrap().into(), client_secret: secret.into() }
            )
            .is_err()
        );
        let delivered = poll(&config, ip, poll_request(&started, secret)).unwrap();
        assert_eq!(delivered.1["scope"], "shared");
        assert!(delivered.1["token"].as_str().unwrap().starts_with("st2."));
        acknowledge(&config, ip, poll_request(&started, secret)).unwrap();
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("authorization", format!("Bearer {}", delivered.1["token"].as_str().unwrap()).parse().unwrap());
        let principal = sync_tokens::authenticate(&config, &headers, false, "/api/v2/sync/changes").unwrap();
        sync_tokens::require_scope(&config, &principal, "shared", false).unwrap();
        assert!(sync_tokens::require_scope(&config, &principal, "home", false).is_err());
    }

    #[test]
    fn approved_scope_or_approval_session_change_prevents_delivery() {
        let (_temp, config, user) = setup();
        let ip = "198.51.100.33".parse().unwrap();
        let secret = "scope-client-secret-with-at-least-forty-three-characters-002";
        let started = scoped_start(&config, ip, "home", secret);
        approve_v2(&config, &user, &started, "home", "scope-tamper");
        let conn = db::open(&config.db).unwrap();
        conn.execute(
            "UPDATE sync_device_enrollments SET scope='shared' WHERE id=?",
            params![started["id"].as_str().unwrap()],
        )
        .unwrap();
        assert!(poll(&config, ip, poll_request(&started, secret)).is_err());
        conn.execute(
            "UPDATE sync_device_enrollments SET scope='home' WHERE id=?",
            params![started["id"].as_str().unwrap()],
        )
        .unwrap();
        conn.execute("UPDATE sessions SET revoked=1 WHERE id='s'", []).unwrap();
        assert!(poll(&config, ip, poll_request(&started, secret)).is_err());
        assert_eq!(
            conn.query_row("SELECT count(*) FROM sync_tokens WHERE owner_id='pair-user'", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn revoked_delivered_token_cannot_be_reactivated_by_ack() {
        let (_temp, config, user) = setup();
        let ip = "198.51.100.34".parse().unwrap();
        let secret = "scope-client-secret-with-at-least-forty-three-characters-003";
        let started = scoped_start(&config, ip, "shared", secret);
        approve_v2(&config, &user, &started, "shared", "scope-revoke");
        let delivered = poll(&config, ip, poll_request(&started, secret)).unwrap();
        let id = delivered.1["token_id"].as_str().unwrap();
        sync_tokens::revoke(&config, &user, id).unwrap();
        assert!(acknowledge(&config, ip, poll_request(&started, secret)).is_err());
        let conn = db::open(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT revoked FROM sync_tokens WHERE id=?", params![id], |r| r.get::<_, i64>(0)).unwrap(),
            1
        );
        assert_eq!(
            conn.query_row(
                "SELECT state FROM sync_device_enrollments WHERE id=?",
                params![started["id"].as_str().unwrap()],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "denied"
        );
    }

    #[test]
    fn team_grant_revoked_after_delivery_blocks_replay_and_ack() {
        let (_temp, config, user) = setup();
        let ip = "198.51.100.35".parse().unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO team_folders(id,name,storage,created,created_by) SELECT 'pair-team','Pair Team','pair-team',1,id FROM users WHERE role='admin' LIMIT 1",[]).unwrap();
        conn.execute("INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES('pair-team','user','pair-user','write',1)",[]).unwrap();
        let secret = "scope-client-secret-with-at-least-forty-three-characters-004";
        let started = scoped_start(&config, ip, "team:pair-team", secret);
        approve_v2(&config, &user, &started, "team:pair-team", "scope-team");
        let delivered = poll(&config, ip, poll_request(&started, secret)).unwrap();
        conn.execute("DELETE FROM folder_grants WHERE folder_id='pair-team'", []).unwrap();
        conn.execute(
            "UPDATE sync_device_enrollments SET last_poll=0 WHERE id=?",
            params![started["id"].as_str().unwrap()],
        )
        .unwrap();
        assert!(poll(&config, ip, poll_request(&started, secret)).is_err());
        assert!(acknowledge(&config, ip, poll_request(&started, secret)).is_err());
        assert_eq!(
            conn.query_row(
                "SELECT revoked FROM sync_tokens WHERE id=?",
                params![delivered.1["token_id"].as_str().unwrap()],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
    }
}
