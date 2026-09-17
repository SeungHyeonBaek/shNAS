use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, lifecycle, security,
};
use anyhow::{Context, Result, bail};
use axum::{
    http::{HeaderMap, StatusCode},
    response::Response,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

const PREFIX: &str = "st1";
const MAX_ACTIVE: i64 = 16;
const DEFAULT_TTL_DAYS: i64 = 90;
const MIN_TTL_DAYS: i64 = 1;
const MAX_TTL_DAYS: i64 = 365;
const LAST_USED_GRANULARITY: i64 = 3600;

pub(crate) struct IssuedSyncToken {
    pub id: String,
    pub token: String,
    pub created: i64,
    pub expires: i64,
    pub name: String,
}

fn open(config: &Config) -> Result<db::DbConnection> {
    db::open(&config.db)
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get("authorization")?.to_str().ok()?;
    let mut parts = raw.splitn(2, ' ');
    let scheme = parts.next()?;
    let token = parts.next()?.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

pub fn has_sync_bearer(headers: &HeaderMap) -> bool {
    bearer(headers).is_some_and(|token| token.starts_with("st1."))
}

fn token_hash(config: &Config, id: &str, secret: &str) -> [u8; 32] {
    let mut input = b"shnas/sync-token/v1\0".to_vec();
    input.extend_from_slice(id.as_bytes());
    input.push(0);
    input.extend_from_slice(secret.as_bytes());
    security::hmac_sha256(config.secret.as_ref().as_slice(), &input)
}

fn valid_component(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.len())
        && value
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || matches!(v, b'_' | b'-'))
}

fn allowed_path(path: &str) -> bool {
    matches!(
        path,
        "/api/v2/sync/changes"
            | "/api/v2/sync/rename"
            | "/api/v2/sync/delete"
            | "/api/v2/sync/download"
            | "/api/v2/sync/upload/complete"
            | "/api/v2/sync/token/self"
            | "/api/v2/uploads/resumable"
            | "/api/v2/uploads/resumable/item"
    )
}

pub fn require_home_upload(config: &Config, user: &SessionUser, id: &str) -> Result<()> {
    let conn = open(config)?;
    let scope = conn
        .query_row(
            "SELECT scope FROM upload_sessions WHERE id=? AND owner_id=?",
            params![id, user.id],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .context("upload-session-not-found")?;
    if scope != "home" {
        bail!("sync-token-scope-forbidden")
    }
    Ok(())
}

fn invalid() -> Response {
    auth::v2_error("sync-token-invalid", StatusCode::UNAUTHORIZED)
}

pub fn authenticate(
    config: &Config,
    headers: &HeaderMap,
    writable: bool,
    path: &str,
) -> Result<SessionUser, Response> {
    if writable && lifecycle::require_writable(config).is_err() {
        return Err(auth::v2_error(
            "emergency-read-only",
            StatusCode::SERVICE_UNAVAILABLE,
        ));
    }
    if !allowed_path(path) {
        return Err(auth::v2_error(
            "sync-token-scope-forbidden",
            StatusCode::FORBIDDEN,
        ));
    }
    let token = bearer(headers).ok_or_else(invalid)?;
    let mut parts = token.split('.');
    let (prefix, Some(id), Some(secret)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(invalid());
    };
    if prefix != Some(PREFIX)
        || parts.next().is_some()
        || !valid_component(id, 20, 64)
        || !valid_component(secret, 40, 64)
    {
        return Err(invalid());
    }
    let now = auth::now();
    let conn = open(config)
        .map_err(|_| auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR))?;
    let row=conn.query_row(
        "SELECT t.secret_hash,t.owner_id,t.session_epoch,t.expires,t.revoked,u.username,u.role,u.state,u.quota_bytes,u.must_change_password,u.session_epoch,u.guest,u.created,COALESCE(u.password_changed,0),COALESCE(u.privacy_mode,0),COALESCE(u.display_name,''),COALESCE(u.email,''),COALESCE(u.timezone,''),COALESCE(u.locale,''),t.last_used FROM sync_tokens t JOIN users u ON u.id=t.owner_id WHERE t.id=? AND t.scope='home'",
        params![id],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?,r.get::<_,i64>(8)?,r.get::<_,i64>(9)?,r.get::<_,i64>(10)?,r.get::<_,i64>(11)?,r.get::<_,i64>(12)?,r.get::<_,i64>(13)?,r.get::<_,i64>(14)?,r.get::<_,String>(15)?,r.get::<_,String>(16)?,r.get::<_,String>(17)?,r.get::<_,String>(18)?,r.get::<_,i64>(19)?))
    ).optional().map_err(|_|auth::v2_error("internal-error",StatusCode::INTERNAL_SERVER_ERROR))?;
    let Some((
        stored,
        owner,
        token_epoch,
        expires,
        revoked,
        username,
        role,
        state,
        quota,
        must_change,
        user_epoch,
        guest,
        created,
        password_changed,
        privacy,
        display_name,
        email,
        timezone,
        locale,
        last_used,
    )) = row
    else {
        return Err(invalid());
    };
    let expected = token_hash(config, id, secret);
    if stored.len() != 32
        || !bool::from(stored.as_slice().ct_eq(expected.as_slice()))
        || revoked != 0
        || expires <= now
        || token_epoch != user_epoch
        || guest != 0
        || state != "active"
        || must_change != 0
    {
        return Err(invalid());
    }
    if last_used <= now.saturating_sub(LAST_USED_GRANULARITY) && !lifecycle::is_read_only(config) {
        let _ = conn.execute(
            "UPDATE sync_tokens SET last_used=? WHERE id=? AND owner_id=? AND last_used<=?",
            params![now, id, owner, now.saturating_sub(LAST_USED_GRANULARITY)],
        );
    }
    Ok(SessionUser {
        id: owner,
        username,
        role,
        state,
        quota_bytes: quota,
        must_change_password: false,
        session_epoch: user_epoch,
        guest: false,
        created,
        password_changed,
        privacy_mode: privacy != 0,
        csrf: String::new(),
        sid: format!("sync-token:{id}"),
        restricted: false,
        device_id: format!("sync-token:{id}"),
        display_name,
        email,
        timezone,
        locale,
    })
}

fn active_user(user: &SessionUser) -> Result<()> {
    if user.guest || user.restricted || user.must_change_password || user.state != "active" {
        bail!("sync-token-forbidden")
    }
    Ok(())
}
pub(crate) fn valid_name(value: &str) -> bool {
    !value.is_empty() && value.chars().count() <= 64 && !value.chars().any(char::is_control)
}

pub(crate) fn issue_in_transaction(
    config: &Config,
    tx: &rusqlite::Transaction<'_>,
    owner_id: &str,
    expected_epoch: i64,
    name: &str,
    ttl_days: i64,
    now: i64,
    initially_revoked: bool,
) -> Result<IssuedSyncToken> {
    if !valid_name(name) {
        bail!("invalid-sync-token-name")
    }
    if !(MIN_TTL_DAYS..=MAX_TTL_DAYS).contains(&ttl_days) {
        bail!("invalid-sync-token-ttl")
    }
    let expires = now
        .checked_add(ttl_days * 86_400)
        .context("invalid-sync-token-ttl")?;
    let current: (String, i64, i64, i64) = tx.query_row(
        "SELECT state,must_change_password,session_epoch,guest FROM users WHERE id=?",
        params![owner_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    if current.0 != "active" || current.1 != 0 || current.2 != expected_epoch || current.3 != 0 {
        bail!("sync-token-forbidden")
    }
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM sync_tokens WHERE owner_id=? AND expires>? AND (revoked=0 OR id IN (SELECT issued_token_id FROM sync_device_enrollments WHERE owner_id=? AND state='delivered'))",
        params![owner_id, now, owner_id],
        |r| r.get(0),
    )?;
    if count >= MAX_ACTIVE {
        bail!("sync-token-capacity")
    }
    let mut created = None;
    for _ in 0..4 {
        let id = security::random_token(18);
        let secret = security::random_token(32);
        let hash = token_hash(config, &id, &secret);
        let inserted=tx.execute("INSERT INTO sync_tokens(id,owner_id,secret_hash,name,scope,session_epoch,created,expires,revoked) VALUES(?,?,?,?,'home',?,?,?,?) ON CONFLICT DO NOTHING",params![id,owner_id,hash.as_slice(),name,current.2,now,expires,i64::from(initially_revoked)])?;
        if inserted == 1 {
            created = Some((id, secret));
            break;
        }
    }
    let (id, secret) = created.context("sync-token-random-collision")?;
    Ok(IssuedSyncToken {
        token: format!("{PREFIX}.{id}.{secret}"),
        id,
        created: now,
        expires,
        name: name.to_owned(),
    })
}

pub fn list(config: &Config, user: &SessionUser) -> Result<Value> {
    active_user(user)?;
    let conn = open(config)?;
    let now = auth::now();
    let mut stmt=conn.prepare("SELECT id,name,scope,created,expires,last_used,revoked FROM sync_tokens WHERE owner_id=? ORDER BY created DESC,id DESC LIMIT 100")?;
    let items=stmt.query_map(params![user.id],|r|{let expires=r.get::<_,i64>(4)?;let revoked=r.get::<_,i64>(6)?!=0;Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"scope":r.get::<_,String>(2)?,"created":r.get::<_,i64>(3)?,"expires":expires,"last_used":r.get::<_,i64>(5)?,"revoked":revoked,"active":!revoked&&expires>now}))})?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"v":1,"items":items,"max_active":MAX_ACTIVE,"default_ttl_days":DEFAULT_TTL_DAYS}))
}

pub fn create(config: &Config, user: &SessionUser, body: &Value) -> Result<Value> {
    active_user(user)?;
    let object = body.as_object().context("invalid-sync-token-dto")?;
    if object.len() != 3 || object.get("v").and_then(Value::as_i64) != Some(1) {
        bail!("invalid-sync-token-dto")
    }
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| valid_name(v))
        .context("invalid-sync-token-name")?
        .to_owned();
    let ttl_days = object
        .get("ttl_days")
        .and_then(Value::as_i64)
        .unwrap_or(DEFAULT_TTL_DAYS);
    if !(MIN_TTL_DAYS..=MAX_TTL_DAYS).contains(&ttl_days) {
        bail!("invalid-sync-token-ttl")
    }
    let now = auth::now();
    let mut conn = open(config)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let issued=issue_in_transaction(config,&tx,&user.id,user.session_epoch,&name,ttl_days,now,false)?;
    let detail = serde_json::to_string(
        &json!({"token_id":issued.id,"name":issued.name,"scope":"home","expires":issued.expires}),
    )?;
    tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'sync.token.create','',?,?)",params![user.id,detail,now])?;
    tx.commit()?;
    Ok(
        json!({"v":1,"id":issued.id,"name":issued.name,"scope":"home","created":issued.created,"expires":issued.expires,"token":issued.token}),
    )
}

pub fn revoke_self(config:&Config,user:&SessionUser)->Result<Value>{
    let id=user.sid.strip_prefix("sync-token:").context("sync-token-forbidden")?;
    if !valid_component(id,20,64){bail!("sync-token-forbidden")}
    let now=auth::now();let mut conn=open(config)?;let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed=tx.execute("UPDATE sync_tokens SET revoked=1 WHERE id=? AND owner_id=? AND revoked=0",params![id,user.id])?;
    if changed==0{bail!("sync-token-not-found")}
    tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'sync.token.self_revoke','',?,?)",params![user.id,json!({"token_id":id}).to_string(),now])?;
    tx.commit()?;Ok(json!({"v":1,"id":id,"revoked":true}))
}

pub fn revoke(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    active_user(user)?;
    if !valid_component(id, 20, 64) {
        bail!("sync-token-not-found")
    }
    let now = auth::now();
    let mut conn = open(config)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE sync_tokens SET revoked=1 WHERE id=? AND owner_id=? AND revoked=0",
        params![id, user.id],
    )?;
    if changed == 0 {
        bail!("sync-token-not-found")
    }
    let detail = serde_json::to_string(&json!({"token_id":id}))?;
    tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'sync.token.revoke','',?,?)",params![user.id,detail,now])?;
    tx.commit()?;
    Ok(json!({"v":1,"id":id,"revoked":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn setup() -> (tempfile::TempDir, Config, SessionUser) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data");
        fs::create_dir(&root).unwrap();
        let config = Config::test(&root);
        db::initialize(&config).unwrap();
        let conn = open(&config).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created,password_changed) VALUES('sync-user','alice','user','x',100,'active',0,3,1,1)",[]).unwrap();
        drop(conn);
        let user = SessionUser {
            id: "sync-user".into(),
            username: "alice".into(),
            role: "user".into(),
            state: "active".into(),
            quota_bytes: 100,
            must_change_password: false,
            session_epoch: 3,
            guest: false,
            created: 1,
            password_changed: 1,
            privacy_mode: false,
            csrf: "csrf".into(),
            sid: "sid".into(),
            restricted: false,
            device_id: "device".into(),
            display_name: String::new(),
            email: String::new(),
            timezone: String::new(),
            locale: String::new(),
        };
        (temp, config, user)
    }
    fn header(token: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("authorization", format!("Bearer {token}").parse().unwrap());
        h
    }
    #[test]
    fn token_is_one_time_scoped_hashed_and_revocable() {
        let (_temp, config, user) = setup();
        let made = create(
            &config,
            &user,
            &json!({"v":1,"name":"Laptop","ttl_days":30}),
        )
        .unwrap();
        let token = made["token"].as_str().unwrap();
        let id = made["id"].as_str().unwrap();
        let conn = open(&config).unwrap();
        let stored: Vec<u8> = conn
            .query_row(
                "SELECT secret_hash FROM sync_tokens WHERE id=?",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored.len(), 32);
        assert!(!String::from_utf8_lossy(&stored).contains(token));
        drop(conn);
        let got = authenticate(&config, &header(token), false, "/api/v2/sync/changes").unwrap();
        assert_eq!(got.id, user.id);
        assert_eq!(got.csrf, "");
        assert_eq!(
            authenticate(&config, &header(token), false, "/api/v2/files/list")
                .unwrap_err()
                .status(),
            StatusCode::FORBIDDEN
        );
        assert!(!list(&config, &user).unwrap().to_string().contains(token));
        revoke(&config, &user, id).unwrap();
        assert_eq!(
            authenticate(&config, &header(token), false, "/api/v2/sync/changes")
                .unwrap_err()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    #[test]
    fn expiry_epoch_account_state_and_secret_fail_closed() {
        let (_temp, config, user) = setup();
        let made = create(
            &config,
            &user,
            &json!({"v":1,"name":"Desktop","ttl_days":1}),
        )
        .unwrap();
        let token = made["token"].as_str().unwrap().to_owned();
        let id = made["id"].as_str().unwrap();
        // The token tail is base64url, so replacing it with a fixed character left the
        // token unchanged about one run in sixty-four. Flip to a different character
        // instead, so the forgery is always a forgery.
        let mut wrong = token.clone();
        let last = wrong.pop().expect("token is not empty");
        wrong.push(if last == 'A' { 'B' } else { 'A' });
        assert!(authenticate(&config, &header(&wrong), false, "/api/v2/sync/changes").is_err());
        let now = auth::now();
        let conn = open(&config).unwrap();
        conn.execute(
            "UPDATE sync_tokens SET created=?,expires=? WHERE id=?",
            params![now - 10, now - 1, id],
        )
        .unwrap();
        drop(conn);
        assert!(authenticate(&config, &header(&token), false, "/api/v2/sync/changes").is_err());
        let made = create(&config, &user, &json!({"v":1,"name":"Epoch","ttl_days":1})).unwrap();
        let epoch_token = made["token"].as_str().unwrap();
        let conn = open(&config).unwrap();
        conn.execute(
            "UPDATE users SET session_epoch=session_epoch+1 WHERE id=?",
            params![user.id],
        )
        .unwrap();
        drop(conn);
        assert!(
            authenticate(&config, &header(epoch_token), false, "/api/v2/sync/changes").is_err()
        );
    }
    #[test]
    fn input_and_capacity_are_bounded() {
        let (_temp, config, user) = setup();
        assert!(create(&config, &user, &json!({"v":1,"name":"","ttl_days":1})).is_err());
        assert!(create(&config, &user, &json!({"v":1,"name":"x","ttl_days":366})).is_err());
        for n in 0..MAX_ACTIVE {
            create(
                &config,
                &user,
                &json!({"v":1,"name":format!("Device {n}"),"ttl_days":1}),
            )
            .unwrap();
        }
        assert!(
            create(
                &config,
                &user,
                &json!({"v":1,"name":"Overflow","ttl_days":1})
            )
            .unwrap_err()
            .to_string()
            .contains("capacity")
        );
    }
}
