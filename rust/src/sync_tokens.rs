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
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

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
    pub protocol_version: i64,
    pub scope: String,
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
    bearer(headers).is_some_and(|token| token.starts_with("st1.") || token.starts_with("st2."))
}

/// Return an opaque, stable account binding over the authenticated connection.
/// Token rotation and epoch changes do not change the account identity; every
/// invocation still checks the current principal and any delegated token.
pub fn capabilities(config: &Config, user: &SessionUser) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let current = principal_in(&conn, &user.id, user.session_epoch)?;
    if let Some(id) = user.sid.strip_prefix("sync-token:") {
        let record = token_record(&conn, id)?.context("sync-token-invalid")?;
        require_scope_in(&conn, config, user, &record.scope, false)?;
    }
    let mut material = b"shnas/sync-principal/v2\0".to_vec();
    material.extend_from_slice(current.id.as_bytes());
    let principal = security::hmac_sha256(config.secret.as_ref().as_slice(), &material);
    let namespace = format!("home:{}", current.id);
    let mut value = crate::sync_feed::capabilities();
    value["principal_id"] = json!(hex::encode(principal));
    value["home_namespace_tag"] = json!(hex::encode(&security::sha256(namespace.as_bytes())[..16]));
    Ok(value)
}

fn token_hash(config: &Config, version: i64, scope: &str, id: &str, secret: &str) -> [u8; 32] {
    let mut input = if version == 1 { b"shnas/sync-token/v1\0".to_vec() } else { b"shnas/sync-token/v2\0".to_vec() };
    if version == 2 {
        input.extend_from_slice(scope.as_bytes());
        input.push(0);
    }
    input.extend_from_slice(id.as_bytes());
    input.push(0);
    input.extend_from_slice(secret.as_bytes());
    security::hmac_sha256(config.secret.as_ref().as_slice(), &input)
}

fn valid_component(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.len()) && value.bytes().all(|v| v.is_ascii_alphanumeric() || matches!(v, b'_' | b'-'))
}

pub(crate) fn valid_scope(scope: &str) -> bool {
    matches!(scope, "home" | "shared") || scope.strip_prefix("team:").is_some_and(|id| valid_component(id, 1, 64))
}

pub(crate) fn version_scope(version: i64, explicit: Option<&str>) -> Result<&str> {
    match (version, explicit) {
        (1, None) => Ok("home"),
        (2, Some(scope)) if valid_scope(scope) => Ok(scope),
        _ => bail!("invalid-sync-token-scope"),
    }
}

fn allowed_path(path: &str) -> bool {
    matches!(
        path,
        "/api/v2/sync/capabilities"
            | "/api/v2/sync/changes"
            | "/api/v2/sync/rename"
            | "/api/v2/sync/delete"
            | "/api/v2/sync/download"
            | "/api/v2/sync/upload/complete"
            | "/api/v2/sync/token/self"
            | "/api/v2/uploads/resumable"
            | "/api/v2/uploads/resumable/item"
    )
}

/// Reconstruct a delegated principal using this same transaction's current data.
/// This grants no session and never upgrades a restricted account.
pub(crate) fn principal_in(conn: &Connection, owner: &str, expected_epoch: i64) -> Result<SessionUser> {
    let user = conn.query_row(
        "SELECT id,username,role,state,quota_bytes,must_change_password,session_epoch,guest,created,COALESCE(password_changed,0),COALESCE(privacy_mode,0),COALESCE(display_name,''),COALESCE(email,''),COALESCE(timezone,''),COALESCE(locale,'') FROM users WHERE id=?",
        params![owner], |r| Ok(SessionUser {
            id:r.get(0)?, username:r.get(1)?, role:r.get(2)?, state:r.get(3)?, quota_bytes:r.get(4)?,
            must_change_password:r.get::<_,i64>(5)?!=0, session_epoch:r.get(6)?, guest:r.get::<_,i64>(7)?!=0,
            created:r.get(8)?, password_changed:r.get(9)?, privacy_mode:r.get::<_,i64>(10)?!=0,
            display_name:r.get(11)?, email:r.get(12)?, timezone:r.get(13)?, locale:r.get(14)?,
            csrf:String::new(), sid:String::new(), restricted:false, device_id:String::new(),
        })).optional()?.context("sync-token-forbidden")?;
    active_user(&user)?;
    if user.session_epoch != expected_epoch {
        bail!("sync-token-forbidden")
    }
    Ok(user)
}

pub(crate) fn require_approval_session(conn: &Connection, user: &SessionUser, sid: &str, now: i64) -> Result<()> {
    let active: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND user_id=? AND epoch=? AND revoked=0 AND restricted=0 AND expires>?)",
        params![sid,user.id,user.session_epoch,now], |r| r.get(0))?;
    if sid.is_empty() || !active {
        bail!("sync-enrollment-forbidden")
    }
    Ok(())
}

pub(crate) fn scope_name(conn: &Connection, scope: &str) -> Result<String> {
    Ok(match scope {
        "home" => "Home".to_owned(),
        "shared" => "Shared".to_owned(),
        _ => conn
            .query_row(
                "SELECT name FROM team_folders WHERE id=?",
                params![scope.strip_prefix("team:").context("invalid-sync-token-scope")?],
                |r| r.get(0),
            )
            .optional()?
            .context("sync-token-scope-forbidden")?,
    })
}

#[derive(Debug)]
struct TokenRecord {
    hash: Vec<u8>,
    owner: String,
    epoch: i64,
    created: i64,
    expires: i64,
    revoked: bool,
    last_used: i64,
    version: i64,
    scope: String,
}

fn token_record(conn: &Connection, id: &str) -> Result<Option<TokenRecord>> {
    Ok(conn.query_row(
        "SELECT t.secret_hash,t.owner_id,t.session_epoch,t.created,t.expires,t.revoked,t.last_used,COALESCE(s.protocol_version,1),COALESCE(s.scope,t.scope) FROM sync_tokens t LEFT JOIN sync_token_scopes s ON s.token_id=t.id WHERE t.id=? AND t.scope='home'",
        params![id], |r| Ok(TokenRecord { hash:r.get(0)?,owner:r.get(1)?,epoch:r.get(2)?,created:r.get(3)?,expires:r.get(4)?,revoked:r.get::<_,i64>(5)?!=0,last_used:r.get(6)?,version:r.get(7)?,scope:r.get(8)? })).optional()?)
}

fn bound_device(id: &str, version: i64, scope: &str) -> String {
    if version == 1 { format!("sync-token:{id}") } else { format!("sync-token:{id}:{scope}") }
}

/// Enforce the credential's one namespace again at the operation boundary.
/// Cookie principals keep normal ACLs. Bearer principals must also have a live
/// token row, matching epoch, and the scope fixed during authentication.
pub fn require_scope(config: &Config, user: &SessionUser, scope: &str, write: bool) -> Result<()> {
    let conn = db::open_readonly(&config.db)?;
    require_scope_in(&conn, config, user, scope, write)
}

pub(crate) fn require_scope_in(
    conn: &Connection,
    config: &Config,
    user: &SessionUser,
    scope: &str,
    write: bool,
) -> Result<()> {
    if let Some(id) = user.sid.strip_prefix("sync-token:") {
        if !valid_component(id, 20, 64) || !valid_scope(scope) {
            bail!("sync-token-scope-forbidden")
        }
        let row = token_record(conn, id)?.context("sync-token-invalid")?;
        let now = auth::now();
        if row.owner != user.id
            || row.revoked
            || row.created > now
            || row.expires <= now
            || row.epoch != user.session_epoch
        {
            bail!("sync-token-invalid")
        }
        if row.scope != scope
            || (row.version == 1 && scope != "home")
            || !matches!(row.version, 1 | 2)
            || user.device_id != bound_device(id, row.version, &row.scope)
        {
            bail!("sync-token-scope-forbidden")
        }
    }
    auth::scope_root_checked(conn, config, user, scope, write)
        .map_err(|_| anyhow::anyhow!("sync-token-scope-forbidden"))?;
    Ok(())
}

pub fn require_upload_scope(config: &Config, user: &SessionUser, id: &str) -> Result<()> {
    let conn = db::open_readonly(&config.db)?;
    let scope = conn
        .query_row("SELECT scope FROM upload_sessions WHERE id=? AND owner_id=?", params![id, user.id], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
        .context("upload-session-not-found")?;
    require_scope_in(&conn, config, user, &scope, true)
}

/// Compatibility name for older route wiring; v1 credentials remain home-only.
pub fn require_home_upload(config: &Config, user: &SessionUser, id: &str) -> Result<()> {
    require_upload_scope(config, user, id)
}

fn invalid() -> Response {
    auth::v2_error("sync-token-invalid", StatusCode::UNAUTHORIZED)
}

pub fn authenticate(config: &Config, headers: &HeaderMap, writable: bool, path: &str) -> Result<SessionUser, Response> {
    if writable && lifecycle::require_writable(config).is_err() {
        return Err(auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE));
    }
    if !allowed_path(path) {
        return Err(auth::v2_error("sync-token-scope-forbidden", StatusCode::FORBIDDEN));
    }
    let token = bearer(headers).ok_or_else(invalid)?;
    let mut parts = token.split('.');
    let (prefix, Some(id), Some(secret)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(invalid());
    };
    let version = match prefix {
        Some("st1") => 1,
        Some("st2") => 2,
        _ => return Err(invalid()),
    };
    if parts.next().is_some() || !valid_component(id, 20, 64) || !valid_component(secret, 40, 64) {
        return Err(invalid());
    }
    let conn = open(config).map_err(|_| auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR))?;
    let row = token_record(&conn, id)
        .map_err(|_| auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR))?
        .ok_or_else(invalid)?;
    let now = auth::now();
    let expected = token_hash(config, version, &row.scope, id, secret);
    if row.version != version
        || !valid_scope(&row.scope)
        || (version == 1 && row.scope != "home")
        || row.hash.len() != 32
        || !bool::from(row.hash.as_slice().ct_eq(expected.as_slice()))
        || row.revoked
        || row.created > now
        || row.expires <= now
    {
        return Err(invalid());
    }
    let mut user = principal_in(&conn, &row.owner, row.epoch).map_err(|_| invalid())?;
    user.sid = format!("sync-token:{id}");
    user.device_id = bound_device(id, version, &row.scope);
    if path != "/api/v2/sync/token/self"
        && auth::scope_root_checked(&conn, config, &user, &row.scope, writable).is_err()
    {
        return Err(auth::v2_error("sync-token-scope-forbidden", StatusCode::FORBIDDEN));
    }
    if row.last_used <= now.saturating_sub(LAST_USED_GRANULARITY) && !lifecycle::is_read_only(config) {
        let _ = conn.execute(
            "UPDATE sync_tokens SET last_used=? WHERE id=? AND owner_id=? AND last_used<=?",
            params![now, id, row.owner, now.saturating_sub(LAST_USED_GRANULARITY)],
        );
    }
    Ok(user)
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
    issue_scoped_in_transaction(config, tx, owner_id, expected_epoch, name, ttl_days, now, initially_revoked, 1, "home")
}

pub(crate) fn issue_scoped_in_transaction(
    config: &Config,
    tx: &rusqlite::Transaction<'_>,
    owner_id: &str,
    expected_epoch: i64,
    name: &str,
    ttl_days: i64,
    now: i64,
    initially_revoked: bool,
    version: i64,
    scope: &str,
) -> Result<IssuedSyncToken> {
    if !valid_name(name) {
        bail!("invalid-sync-token-name")
    }
    if !(MIN_TTL_DAYS..=MAX_TTL_DAYS).contains(&ttl_days) {
        bail!("invalid-sync-token-ttl")
    }
    if !valid_scope(scope) || !matches!(version, 1 | 2) || (version == 1 && scope != "home") {
        bail!("invalid-sync-token-scope")
    }
    let expires = now.checked_add(ttl_days * 86_400).context("invalid-sync-token-ttl")?;
    let current = principal_in(tx, owner_id, expected_epoch)?;
    auth::scope_root_checked(tx, config, &current, scope, false)
        .map_err(|_| anyhow::anyhow!("sync-token-scope-forbidden"))?;
    let count:i64=tx.query_row("SELECT count(*) FROM sync_tokens WHERE owner_id=? AND expires>? AND (revoked=0 OR id IN (SELECT issued_token_id FROM sync_device_enrollments WHERE owner_id=? AND state='delivered'))",params![owner_id,now,owner_id],|r|r.get(0))?;
    if count >= MAX_ACTIVE {
        bail!("sync-token-capacity")
    }
    let mut created = None;
    for _ in 0..4 {
        let id = security::random_token(18);
        let secret = security::random_token(32);
        let hash = token_hash(config, version, scope, &id, &secret);
        let inserted=tx.execute("INSERT INTO sync_tokens(id,owner_id,secret_hash,name,scope,session_epoch,created,expires,revoked) VALUES(?,?,?,?,'home',?,?,?,?) ON CONFLICT DO NOTHING",params![id,owner_id,hash.as_slice(),name,current.session_epoch,now,expires,i64::from(initially_revoked)])?;
        if inserted == 1 {
            if version == 2 {
                tx.execute(
                    "INSERT INTO sync_token_scopes(token_id,protocol_version,scope) VALUES(?,2,?)",
                    params![id, scope],
                )?;
            }
            created = Some((id, secret));
            break;
        }
    }
    let (id, secret) = created.context("sync-token-random-collision")?;
    Ok(IssuedSyncToken {
        token: format!("st{version}.{id}.{secret}"),
        id,
        created: now,
        expires,
        name: name.to_owned(),
        protocol_version: version,
        scope: scope.to_owned(),
    })
}

pub fn list(config: &Config, user: &SessionUser) -> Result<Value> {
    active_user(user)?;
    let conn = open(config)?;
    principal_in(&conn, &user.id, user.session_epoch)?;
    let now = auth::now();
    let mut stmt=conn.prepare("SELECT t.id,t.name,COALESCE(s.scope,t.scope),t.created,t.expires,t.last_used,t.revoked,COALESCE(s.protocol_version,1) FROM sync_tokens t LEFT JOIN sync_token_scopes s ON s.token_id=t.id WHERE t.owner_id=? ORDER BY t.created DESC,t.id DESC LIMIT 100")?;
    let items=stmt.query_map(params![user.id],|r|{let expires=r.get::<_,i64>(4)?;let revoked=r.get::<_,i64>(6)?!=0;Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"scope":r.get::<_,String>(2)?,"created":r.get::<_,i64>(3)?,"expires":expires,"last_used":r.get::<_,i64>(5)?,"revoked":revoked,"active":!revoked&&expires>now,"protocol_version":r.get::<_,i64>(7)?}))})?.collect::<rusqlite::Result<Vec<_>>>()?;
    let version = if items.iter().any(|item| item["protocol_version"] == 2) { 2 } else { 1 };
    Ok(json!({"v":version,"items":items,"max_active":MAX_ACTIVE,"default_ttl_days":DEFAULT_TTL_DAYS}))
}

pub fn create(config: &Config, user: &SessionUser, body: &Value) -> Result<Value> {
    active_user(user)?;
    let object = body.as_object().context("invalid-sync-token-dto")?;
    let version = object.get("v").and_then(Value::as_i64).context("invalid-sync-token-dto")?;
    if (version == 1 && object.len() != 3)
        || (version == 2 && object.len() != 4)
        || !matches!(version, 1 | 2)
        || object.keys().any(|key| !matches!(key.as_str(), "v" | "name" | "ttl_days" | "scope"))
    {
        bail!("invalid-sync-token-dto")
    }
    let scope = version_scope(version, object.get("scope").and_then(Value::as_str))?;
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| valid_name(v))
        .context("invalid-sync-token-name")?;
    let ttl_days = object.get("ttl_days").and_then(Value::as_i64).context("invalid-sync-token-ttl")?;
    let now = auth::now();
    let mut conn = open(config)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let issued = issue_scoped_in_transaction(
        config,
        &tx,
        &user.id,
        user.session_epoch,
        name,
        ttl_days,
        now,
        false,
        version,
        scope,
    )?;
    tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'sync.token.create','',?,?)",params![user.id,json!({"token_id":issued.id,"name":issued.name,"scope":issued.scope,"protocol_version":issued.protocol_version,"expires":issued.expires}).to_string(),now])?;
    tx.commit()?;
    Ok(
        json!({"v":issued.protocol_version,"id":issued.id,"name":issued.name,"scope":issued.scope,"created":issued.created,"expires":issued.expires,"token":issued.token}),
    )
}

fn cancel_pending_delivery(tx: &Connection, owner: &str, id: &str) -> Result<usize> {
    Ok(tx.execute("UPDATE sync_device_enrollments SET state='denied',token_ciphertext=NULL,token_nonce=NULL WHERE owner_id=? AND issued_token_id=? AND state='delivered'",params![owner,id])?)
}

pub fn revoke_self(config: &Config, user: &SessionUser) -> Result<Value> {
    let id = user.sid.strip_prefix("sync-token:").context("sync-token-forbidden")?;
    if !valid_component(id, 20, 64) {
        bail!("sync-token-forbidden")
    }
    let now = auth::now();
    let mut conn = open(config)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    principal_in(&tx, &user.id, user.session_epoch)?;
    let changed =
        tx.execute("UPDATE sync_tokens SET revoked=1 WHERE id=? AND owner_id=? AND revoked=0", params![id, user.id])?;
    if changed == 0 {
        bail!("sync-token-not-found")
    }
    cancel_pending_delivery(&tx, &user.id, id)?;
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'sync.token.self_revoke','',?,?)",
        params![user.id, json!({"token_id":id}).to_string(), now],
    )?;
    tx.commit()?;
    Ok(json!({"v":1,"id":id,"revoked":true}))
}

pub fn revoke(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    active_user(user)?;
    if !valid_component(id, 20, 64) {
        bail!("sync-token-not-found")
    }
    let now = auth::now();
    let mut conn = open(config)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    principal_in(&tx, &user.id, user.session_epoch)?;
    let pending = cancel_pending_delivery(&tx, &user.id, id)?;
    let changed =
        tx.execute("UPDATE sync_tokens SET revoked=1 WHERE id=? AND owner_id=? AND revoked=0", params![id, user.id])?;
    if changed == 0 && pending == 0 {
        bail!("sync-token-not-found")
    }
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'sync.token.revoke','',?,?)",
        params![user.id, json!({"token_id":id}).to_string(), now],
    )?;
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
    fn capabilities_bind_the_account_across_token_rotation_and_recheck_revocation() {
        let (_temp, config, user) = setup();
        let first = create(&config, &user, &json!({"v":1,"name":"First","ttl_days":1})).unwrap();
        let second = create(&config, &user, &json!({"v":2,"scope":"home","name":"Second","ttl_days":1})).unwrap();
        let first_user =
            authenticate(&config, &header(first["token"].as_str().unwrap()), false, "/api/v2/sync/capabilities")
                .unwrap();
        let second_user =
            authenticate(&config, &header(second["token"].as_str().unwrap()), false, "/api/v2/sync/capabilities")
                .unwrap();
        let binding = capabilities(&config, &first_user).unwrap();
        assert_eq!(binding, capabilities(&config, &second_user).unwrap());
        assert_eq!(binding["principal_id"].as_str().unwrap().len(), 64);
        let qualified = crate::sync_feed::qualified_id(&format!("home:{}", user.id), "fixture");
        assert_eq!(qualified.split('.').nth(1).unwrap(), binding["home_namespace_tag"].as_str().unwrap());
        let conn = open(&config).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('other-capability-user','other-capability-user','user','x',0,'active',1)", []).unwrap();
        let other = principal_in(&conn, "other-capability-user", 0).unwrap();
        let other_binding = capabilities(&config, &other).unwrap();
        assert_ne!(other_binding["principal_id"], binding["principal_id"]);
        assert_ne!(other_binding["home_namespace_tag"], binding["home_namespace_tag"]);
        drop(conn);
        revoke(&config, &user, first["id"].as_str().unwrap()).unwrap();
        assert!(capabilities(&config, &first_user).is_err());
        assert_eq!(binding, capabilities(&config, &second_user).unwrap());
    }
    #[test]
    fn token_is_one_time_scoped_hashed_and_revocable() {
        let (_temp, config, user) = setup();
        let made = create(&config, &user, &json!({"v":1,"name":"Laptop","ttl_days":30})).unwrap();
        let token = made["token"].as_str().unwrap();
        let id = made["id"].as_str().unwrap();
        let conn = open(&config).unwrap();
        let stored: Vec<u8> =
            conn.query_row("SELECT secret_hash FROM sync_tokens WHERE id=?", params![id], |r| r.get(0)).unwrap();
        assert_eq!(stored.len(), 32);
        assert!(!String::from_utf8_lossy(&stored).contains(token));
        drop(conn);
        let got = authenticate(&config, &header(token), false, "/api/v2/sync/changes").unwrap();
        assert_eq!(got.id, user.id);
        assert_eq!(got.csrf, "");
        assert_eq!(
            authenticate(&config, &header(token), false, "/api/v2/files/list").unwrap_err().status(),
            StatusCode::FORBIDDEN
        );
        assert!(!list(&config, &user).unwrap().to_string().contains(token));
        revoke(&config, &user, id).unwrap();
        assert_eq!(
            authenticate(&config, &header(token), false, "/api/v2/sync/changes").unwrap_err().status(),
            StatusCode::UNAUTHORIZED
        );
    }
    #[test]
    fn expiry_epoch_account_state_and_secret_fail_closed() {
        let (_temp, config, user) = setup();
        let made = create(&config, &user, &json!({"v":1,"name":"Desktop","ttl_days":1})).unwrap();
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
        conn.execute("UPDATE sync_tokens SET created=?,expires=? WHERE id=?", params![now - 10, now - 1, id]).unwrap();
        drop(conn);
        assert!(authenticate(&config, &header(&token), false, "/api/v2/sync/changes").is_err());
        let made = create(&config, &user, &json!({"v":1,"name":"Epoch","ttl_days":1})).unwrap();
        let epoch_token = made["token"].as_str().unwrap();
        let conn = open(&config).unwrap();
        conn.execute("UPDATE users SET session_epoch=session_epoch+1 WHERE id=?", params![user.id]).unwrap();
        drop(conn);
        assert!(authenticate(&config, &header(epoch_token), false, "/api/v2/sync/changes").is_err());
    }
    #[test]
    fn input_and_capacity_are_bounded() {
        let (_temp, config, user) = setup();
        assert!(create(&config, &user, &json!({"v":1,"name":"","ttl_days":1})).is_err());
        assert!(create(&config, &user, &json!({"v":1,"name":"x","ttl_days":366})).is_err());
        for n in 0..MAX_ACTIVE {
            create(&config, &user, &json!({"v":1,"name":format!("Device {n}"),"ttl_days":1})).unwrap();
        }
        assert!(
            create(&config, &user, &json!({"v":1,"name":"Overflow","ttl_days":1}))
                .unwrap_err()
                .to_string()
                .contains("capacity")
        );
    }

    fn team(config: &Config, user: &SessionUser) -> String {
        let conn = open(config).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('sync-owner','sync-owner','user','x',0,'active',1)",[]).unwrap();
        conn.execute("INSERT INTO team_folders(id,name,storage,created,created_by) VALUES('sync-team','Sync Team','sync-team',1,'sync-owner')",[]).unwrap();
        conn.execute("INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES('sync-team','user',?,'write',1)",params![user.id]).unwrap();
        "team:sync-team".into()
    }

    #[test]
    fn v1_remains_home_only_and_cannot_be_upgraded_by_prefix_or_scope_row() {
        let (_temp, config, user) = setup();
        assert!(create(&config, &user, &json!({"v":1,"name":"Legacy","ttl_days":1,"scope":"shared"})).is_err());
        let made = create(&config, &user, &json!({"v":1,"name":"Legacy","ttl_days":1})).unwrap();
        let token = made["token"].as_str().unwrap();
        let id = made["id"].as_str().unwrap();
        let principal = authenticate(&config, &header(token), false, "/api/v2/sync/changes").unwrap();
        require_scope(&config, &principal, "home", false).unwrap();
        assert!(require_scope(&config, &principal, "shared", false).is_err());
        let conn = open(&config).unwrap();
        assert!(conn.execute("UPDATE sync_tokens SET scope='shared' WHERE id=?", params![id]).is_err());
        conn.execute("INSERT INTO sync_token_scopes(token_id,scope) VALUES(?,'shared')", params![id]).unwrap();
        drop(conn);
        assert!(authenticate(&config, &header(token), false, "/api/v2/sync/changes").is_err());
        assert!(
            authenticate(&config, &header(&token.replacen("st1.", "st2.", 1)), false, "/api/v2/sync/changes").is_err()
        );
        assert!(require_scope(&config, &principal, "shared", false).is_err());
    }

    #[test]
    fn v2_scope_is_hmac_bound_and_each_operation_rechecks_current_grants() {
        let (_temp, config, user) = setup();
        let scope = team(&config, &user);
        let made = create(&config, &user, &json!({"v":2,"scope":scope,"name":"Team PC","ttl_days":1})).unwrap();
        assert_eq!(made["v"], 2);
        assert_eq!(made["scope"], scope);
        let token = made["token"].as_str().unwrap();
        let id = made["id"].as_str().unwrap();
        assert!(token.starts_with("st2."));
        assert!(has_sync_bearer(&header(token)));
        let principal = authenticate(&config, &header(token), true, "/api/v2/sync/rename").unwrap();
        assert_eq!(principal.sid, format!("sync-token:{id}"));
        require_scope(&config, &principal, &scope, true).unwrap();
        assert!(require_scope(&config, &principal, "home", false).is_err());
        let conn = open(&config).unwrap();
        conn.execute("UPDATE folder_grants SET access='read' WHERE folder_id='sync-team'", []).unwrap();
        require_scope(&config, &principal, &scope, false).unwrap();
        assert!(require_scope(&config, &principal, &scope, true).is_err());
        assert_eq!(
            authenticate(&config, &header(token), true, "/api/v2/sync/rename").unwrap_err().status(),
            StatusCode::FORBIDDEN
        );
        conn.execute("DELETE FROM folder_grants WHERE folder_id='sync-team'", []).unwrap();
        assert!(require_scope(&config, &principal, &scope, false).is_err());
        assert_eq!(
            authenticate(&config, &header(token), false, "/api/v2/sync/changes").unwrap_err().status(),
            StatusCode::FORBIDDEN
        );
        conn.execute("UPDATE sync_token_scopes SET scope='shared' WHERE token_id=?", params![id]).unwrap();
        assert!(require_scope(&config, &principal, "shared", false).is_err());
        assert_eq!(
            authenticate(&config, &header(token), false, "/api/v2/sync/changes").unwrap_err().status(),
            StatusCode::UNAUTHORIZED
        );
        conn.execute("DELETE FROM sync_token_scopes WHERE token_id=?", params![id]).unwrap();
        assert!(
            authenticate(&config, &header(&token.replacen("st2.", "st1.", 1)), false, "/api/v2/sync/changes").is_err()
        );
    }

    #[test]
    fn v2_explicit_scope_validation_epoch_revoke_and_endpoint_allowlist() {
        let (_temp, config, user) = setup();
        for scope in ["", "home:someone", "team:", "team:../other", "shared/home", "team:x/y", "team:공유"] {
            assert!(create(&config, &user, &json!({"v":2,"scope":scope,"name":"Bad scope","ttl_days":1})).is_err());
        }
        assert!(create(&config, &user, &json!({"v":2,"name":"No scope","ttl_days":1})).is_err());
        let made = create(&config, &user, &json!({"v":2,"scope":"shared","name":"Shared","ttl_days":1})).unwrap();
        let token = made["token"].as_str().unwrap();
        let id = made["id"].as_str().unwrap();
        let principal = authenticate(&config, &header(token), false, "/api/v2/sync/changes").unwrap();
        assert_eq!(list(&config, &user).unwrap()["items"][0]["scope"], "shared");
        assert_eq!(
            authenticate(&config, &header(token), false, "/api/v2/admin/users").unwrap_err().status(),
            StatusCode::FORBIDDEN
        );
        open(&config).unwrap().execute("UPDATE sync_tokens SET revoked=1 WHERE id=?", params![id]).unwrap();
        assert!(require_scope(&config, &principal, "shared", false).is_err());
        open(&config).unwrap().execute("UPDATE sync_tokens SET revoked=0 WHERE id=?", params![id]).unwrap();
        open(&config).unwrap().execute("UPDATE users SET session_epoch=4 WHERE id=?", params![user.id]).unwrap();
        assert!(require_scope(&config, &principal, "shared", false).is_err());
        assert!(authenticate(&config, &header(token), false, "/api/v2/sync/changes").is_err());
    }
}
