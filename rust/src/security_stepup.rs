//! Purpose-bound proofs for changes to account authentication methods.
//!
//! An ordinary or recently-created session is not evidence that an existing
//! second factor was verified. Proofs are short lived, single use, and consumed
//! inside the transaction which changes the protected resource.
use crate::{auth, config::Config, db, security};
use anyhow::{Context, Result, bail};
use axum::http::HeaderMap;
use data_encoding::BASE32_NOPAD;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

pub const GRANT_TTL: i64 = 300;
const PENDING_TTL: i64 = 600;
const MAX_GRANTS: i64 = 10_000;
const MAX_USER_GRANTS: i64 = 12;

pub const MIGRATION_SQL: &str = r#"
ALTER TABLE users ADD COLUMN factor_version INTEGER NOT NULL DEFAULT 0;
ALTER TABLE devices ADD COLUMN trusted_epoch INTEGER NOT NULL DEFAULT 0;
ALTER TABLE security_credentials ADD COLUMN pending_session_id TEXT;
ALTER TABLE security_credentials ADD COLUMN pending_session_epoch INTEGER;
ALTER TABLE security_credentials ADD COLUMN pending_factor_version INTEGER;
ALTER TABLE security_credentials ADD COLUMN pending_id TEXT;
UPDATE security_credentials SET pending_totp_secret=NULL,pending_totp_key_version=NULL,
    pending_created=0,pending_session_id=NULL,pending_session_epoch=NULL,
    pending_factor_version=NULL,pending_id=NULL;
CREATE TABLE security_stepups(
    token_hash TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    session_id TEXT NOT NULL,
    session_epoch INTEGER NOT NULL,
    factor_version INTEGER NOT NULL,
    purpose TEXT NOT NULL,
    target TEXT NOT NULL,
    method TEXT NOT NULL,
    created INTEGER NOT NULL,
    expires INTEGER NOT NULL,
    consumed INTEGER NOT NULL DEFAULT 0 CHECK(consumed IN (0,1))
);
CREATE INDEX security_stepups_expiry_idx ON security_stepups(expires);
CREATE INDEX security_stepups_user_idx ON security_stepups(user_id,session_id,purpose,consumed);
"#;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Binding {
    pub user_id: String,
    pub session_id: String,
    pub session_epoch: i64,
    pub factor_version: i64,
    pub purpose: String,
    pub target: String,
}

/// A consumed approval carried by a durable job. The MAC covers the original
/// grant expiry and full action binding; queue payload edits cannot extend it.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QueuedBinding {
    pub binding: Binding,
    pub created: i64,
    pub expires: i64,
    version: u8,
    grant_hash: String,
    seal: String,
}

pub fn active_version(conn: &Connection, user: &auth::SessionUser) -> Result<i64> {
    if user.guest || user.restricted || user.state != "active" || user.must_change_password {
        bail!("step-up-forbidden")
    }
    conn.query_row(
        "SELECT u.factor_version FROM users u JOIN sessions s ON s.user_id=u.id
         WHERE u.id=? AND s.id=? AND u.state='active' AND u.guest=0
           AND u.must_change_password=0 AND s.restricted=0 AND s.revoked=0
           AND s.expires>? AND s.epoch=u.session_epoch AND u.session_epoch=?",
        params![user.id, user.sid, auth::now(), user.session_epoch],
        |r| r.get(0),
    )
    .optional()?
    .context("step-up-session-invalid")
}

fn strong_factor_present(conn: &Connection, user_id: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM security_credentials WHERE user_id=? AND totp_secret IS NOT NULL)
         OR EXISTS(SELECT 1 FROM passkeys WHERE user_id=? AND revoked=0)",
        params![user_id, user_id],
        |r| r.get(0),
    )?)
}

pub fn binding(conn: &Connection, user: &auth::SessionUser, purpose: &str, target: &str) -> Result<Binding> {
    let version = active_version(conn, user)?;
    let target = match purpose {
        "totp-enroll"
        | "totp-disable"
        | "recovery-regenerate"
        | "passkey-register"
        | "dav-password"
        | "network-drive-password"
        | "sftp-login" => {
            if !target.is_empty() && target != user.id {
                bail!("invalid-step-up-target")
            }
            user.id.clone()
        }
        "passkey-revoke" => {
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM passkeys WHERE id=? AND user_id=? AND revoked=0)",
                params![target, user.id],
                |r| r.get(0),
            )?;
            if !exists {
                bail!("invalid-step-up-target")
            }
            target.to_owned()
        }
        "recovery-kit" | "nfs-share" | "dlna-folder" => {
            let is_admin: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM users WHERE id=? AND role='admin' AND state='active' AND guest=0)",
                params![user.id],
                |r| r.get(0),
            )?;
            if user.role != "admin" || !is_admin {
                bail!("step-up-forbidden")
            }
            if !target.is_empty() && target != user.id {
                bail!("invalid-step-up-target")
            }
            user.id.clone()
        }
        "admin-totp-reset" => {
            let is_admin: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM users WHERE id=? AND role='admin' AND state='active' AND guest=0)",
                params![user.id],
                |r| r.get(0),
            )?;
            if user.role != "admin" || !is_admin {
                bail!("step-up-forbidden")
            }
            let exists: bool =
                conn.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE id=? AND guest=0)", params![target], |r| {
                    r.get(0)
                })?;
            if !exists {
                bail!("invalid-step-up-target")
            }
            target.to_owned()
        }
        "native-storage" => {
            let is_admin: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM users WHERE id=? AND role='admin' AND state='active' AND guest=0)",
                params![user.id],
                |r| r.get(0),
            )?;
            if user.role != "admin" || !is_admin {
                bail!("step-up-forbidden")
            }
            if target.len() != 64 || !target.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
                bail!("invalid-step-up-target")
            }
            target.to_owned()
        }
        _ => bail!("invalid-step-up-purpose"),
    };
    Ok(Binding {
        user_id: user.id.clone(),
        session_id: user.sid.clone(),
        session_epoch: user.session_epoch,
        factor_version: version,
        purpose: purpose.to_owned(),
        target,
    })
}

pub fn check_binding(conn: &Connection, user: &auth::SessionUser, expected: &Binding) -> Result<()> {
    if expected.user_id != user.id
        || expected.session_id != user.sid
        || expected.session_epoch != user.session_epoch
        || active_version(conn, user)? != expected.factor_version
    {
        bail!("step-up-session-invalid")
    }
    let current = binding(conn, user, &expected.purpose, &expected.target)?;
    if current.target != expected.target {
        bail!("invalid-step-up-target")
    }
    Ok(())
}

fn token_hash(config: &Config, token: &str) -> String {
    hex::encode(security::hmac_sha256(&config.secret, format!("shnas/step-up/v1\0{token}").as_bytes()))
}

pub fn supplied_token<'a>(headers: &'a HeaderMap, body: &'a Value) -> &'a str {
    headers
        .get("x-shnas-step-up")
        .and_then(|v| v.to_str().ok())
        .or_else(|| body.get("step_up_token").and_then(Value::as_str))
        .unwrap_or("")
}

pub fn issue(
    conn: &Connection,
    config: &Config,
    user: &auth::SessionUser,
    expected: &Binding,
    method: &str,
) -> Result<Value> {
    check_binding(conn, user, expected)?;
    if !matches!(method, "password" | "password-totp" | "totp" | "passkey") {
        bail!("step-up-method-unavailable")
    }
    if method == "password" && strong_factor_present(conn, &user.id)? {
        bail!("step-up-existing-factor-required")
    }
    let now = auth::now();
    conn.execute("DELETE FROM security_stepups WHERE expires<=? OR consumed=1", params![now])?;
    let count: i64 = conn.query_row("SELECT count(*) FROM security_stepups", [], |r| r.get(0))?;
    let own: i64 =
        conn.query_row("SELECT count(*) FROM security_stepups WHERE user_id=?", params![user.id], |r| r.get(0))?;
    if count >= MAX_GRANTS || own >= MAX_USER_GRANTS {
        bail!("step-up-capacity")
    }
    let token = security::random_token(32);
    conn.execute("INSERT INTO security_stepups(token_hash,user_id,session_id,session_epoch,factor_version,purpose,target,method,created,expires)
                  VALUES(?,?,?,?,?,?,?,?,?,?)",
        params![token_hash(config,&token),user.id,user.sid,user.session_epoch,expected.factor_version,
            expected.purpose,expected.target,method,now,now+GRANT_TTL])?;
    conn.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'security.step_up.verified','',?,?)",
        params![user.id, json!({"purpose":expected.purpose,"method":method}).to_string(), now],
    )?;
    Ok(json!({"v":1,"step_up_token":token,"purpose":expected.purpose,"target":expected.target,"expires":now+GRANT_TTL}))
}

pub fn consume(
    conn: &Connection,
    config: &Config,
    user: &auth::SessionUser,
    purpose: &str,
    target: &str,
    token: &str,
) -> Result<Binding> {
    let expected = binding(conn, user, purpose, target)?;
    if token.len() < 32 || token.len() > 128 {
        bail!("step-up-required")
    }
    let now = auth::now();
    let changed = conn.execute(
        "UPDATE security_stepups SET consumed=1 WHERE token_hash=? AND user_id=? AND session_id=?
        AND session_epoch=? AND factor_version=? AND purpose=? AND target=? AND consumed=0
        AND created<=? AND expires>? AND expires<=created+?",
        params![
            token_hash(config, token),
            user.id,
            user.sid,
            user.session_epoch,
            expected.factor_version,
            purpose,
            expected.target,
            now,
            now,
            GRANT_TTL
        ],
    )?;
    if changed != 1 {
        bail!("step-up-required")
    }
    Ok(expected)
}

fn queue_seal(config: &Config, proof: &QueuedBinding) -> Result<String> {
    let payload =
        serde_json::to_vec(&(proof.version, &proof.binding, proof.created, proof.expires, &proof.grant_hash))?;
    let mut input = b"shnas/step-up-queue/v1\0".to_vec();
    input.extend_from_slice(&payload);
    Ok(hex::encode(security::hmac_sha256(&config.secret, &input)))
}

/// The caller must enqueue the job in this same transaction. Keeping the
/// consumed row is unnecessary: expiry pruning cannot invalidate a valid job.
pub fn consume_queued(
    conn: &Connection,
    config: &Config,
    user: &auth::SessionUser,
    purpose: &str,
    target: &str,
    token: &str,
) -> Result<QueuedBinding> {
    if purpose != "native-storage" {
        bail!("invalid-step-up-purpose")
    }
    let binding = consume(conn, config, user, purpose, target, token)?;
    let grant_hash = token_hash(config, token);
    let (created, expires) = conn.query_row(
        "SELECT created,expires FROM security_stepups WHERE token_hash=? AND consumed=1",
        params![grant_hash],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut proof = QueuedBinding { binding, created, expires, version: 1, grant_hash, seal: String::new() };
    proof.seal = queue_seal(config, &proof)?;
    Ok(proof)
}

/// Call immediately before the privileged action, in addition to the job
/// worker's action hash, namespace, policy generation and execution fence checks.
pub fn check_queued(
    conn: &Connection,
    config: &Config,
    proof: &QueuedBinding,
    purpose: &str,
    target: &str,
) -> Result<()> {
    if proof.version != 1
        || purpose != "native-storage"
        || proof.binding.purpose != purpose
        || proof.binding.target != target
        || !bool::from(proof.seal.as_bytes().ct_eq(queue_seal(config, proof)?.as_bytes()))
    {
        bail!("step-up-required")
    }
    let now = auth::now();
    if proof.created > now || proof.expires <= now || proof.expires > proof.created.saturating_add(GRANT_TTL) {
        bail!("step-up-required")
    }
    let valid: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM users u JOIN sessions s ON s.user_id=u.id
        WHERE u.id=? AND s.id=? AND u.state='active' AND u.role='admin' AND u.guest=0 AND u.must_change_password=0
          AND s.restricted=0 AND s.revoked=0 AND s.expires>? AND s.epoch=u.session_epoch
          AND u.session_epoch=? AND u.factor_version=?)",
        params![
            proof.binding.user_id,
            proof.binding.session_id,
            now,
            proof.binding.session_epoch,
            proof.binding.factor_version
        ],
        |r| r.get(0),
    )?;
    if !valid {
        bail!("step-up-session-invalid")
    }
    Ok(())
}

pub fn methods(config: &Config, user: &auth::SessionUser) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    active_version(&conn, user)?;
    let totp: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM security_credentials WHERE user_id=? AND totp_secret IS NOT NULL)",
        params![user.id],
        |r| r.get(0),
    )?;
    let passkey: bool =
        conn.query_row("SELECT EXISTS(SELECT 1 FROM passkeys WHERE user_id=? AND revoked=0)", params![user.id], |r| {
            r.get(0)
        })?;
    let federated:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM oidc_identities WHERE user_id=?) OR EXISTS(SELECT 1 FROM ldap_identities WHERE user_id=?)",params![user.id,user.id],|r|r.get(0))?;
    Ok(json!({"v":1,"totp":totp,"passkey":passkey,"password":!passkey||totp,
        "existing_factor_required":totp||passkey,"federated":federated,
        "recovery":"contact-admin-or-use-enrolled-factor"}))
}

pub fn password_proof(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    if body.get("v").and_then(Value::as_i64) != Some(1) {
        bail!("invalid-step-up-dto")
    }
    let purpose = body.get("purpose").and_then(Value::as_str).unwrap_or("");
    let target = body.get("target").and_then(Value::as_str).unwrap_or("");
    if !auth::security_budget(config, "step-up-attempt-user", &user.id, 12, 300)? {
        bail!("step-up-throttled")
    }
    let mut conn = db::open(&config.db)?;
    let expected = binding(&conn, user, purpose, target)?;
    let method = body.get("method").and_then(Value::as_str).unwrap_or("password");
    let verifier: String =
        conn.query_row("SELECT password_verifier FROM users WHERE id=?", params![user.id], |r| r.get(0))?;
    if !matches!(method, "password" | "totp") {
        bail!("step-up-method-unavailable")
    }
    if method == "password" {
        let password = body.get("current_password").and_then(Value::as_str).unwrap_or("");
        if password.is_empty() || password.len() > 4096 || !security::verify_password(password, &verifier) {
            bail!("invalid-credentials")
        }
    }
    let credential = conn
        .query_row(
            "SELECT totp_secret,totp_key_version,totp_last_counter FROM security_credentials WHERE user_id=?",
            params![user.id],
            |r| Ok((r.get::<_, Option<Vec<u8>>>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, i64>(2)?)),
        )
        .optional()?;
    let proof = if let Some((Some(blob), version, last)) = credential {
        let secret =
            auth::unprotect_totp(config, &blob, version).map_err(|_| anyhow::anyhow!("two-factor-unavailable"))?;
        let code = body.get("code").or_else(|| body.get("totp_code")).and_then(Value::as_str).unwrap_or("").trim();
        let counter = auth::verify_totp_code(&secret, code, last).context("step-up-existing-factor-required")?;
        Some((blob, counter))
    } else {
        if method == "totp" || strong_factor_present(&conn, &user.id)? {
            bail!("step-up-existing-factor-required")
        }
        None
    };
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    check_binding(&tx, user, &expected)?;
    let current_verifier: String =
        tx.query_row("SELECT password_verifier FROM users WHERE id=?", params![user.id], |r| r.get(0))?;
    if current_verifier != verifier {
        bail!("step-up-session-invalid")
    }
    let verified_method = if let Some((blob, counter)) = proof {
        if !auth::consume_totp_counter(&tx, &user.id, &blob, counter)? {
            bail!("two-factor-replayed")
        }
        if method == "password" { "password-totp" } else { "totp" }
    } else {
        "password"
    };
    let value = issue(&tx, config, user, &expected, verified_method)?;
    tx.commit()?;
    Ok(value)
}

fn clear_pending(conn: &Connection, user_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE security_credentials SET pending_totp_secret=NULL,pending_totp_key_version=NULL,pending_created=0,
        pending_session_id=NULL,pending_session_epoch=NULL,pending_factor_version=NULL,pending_id=NULL WHERE user_id=?",
        params![user_id],
    )?;
    Ok(())
}

/// Takes the authenticator app, its recovery codes and all passkeys away and says how many passkeys there were.
/// A lost one asks for itself at every change, so only this lets its owner in again.
/// Connections stay open: call `changed_factor` with it.
pub fn forget_factors(conn: &Connection, user_id: &str) -> Result<usize> {
    conn.execute(
        "UPDATE security_credentials SET totp_secret=NULL,totp_key_version=NULL,pending_totp_secret=NULL,
         pending_totp_key_version=NULL,totp_last_counter=-1,pending_created=0 WHERE user_id=?",
        params![user_id],
    )?;
    conn.execute("DELETE FROM recovery_codes WHERE user_id=?", params![user_id])?;
    Ok(conn.execute("UPDATE passkeys SET revoked=1 WHERE user_id=? AND revoked=0", params![user_id])?)
}

/// Preserve the current authenticated connection to display recovery codes,
/// while invalidating other sessions, trusted devices and independent app keys.
pub fn changed_factor(conn: &Connection, user_id: &str, keep_session: Option<&str>) -> Result<()> {
    conn.execute(
        "UPDATE users SET factor_version=factor_version+1,session_epoch=session_epoch+1 WHERE id=?",
        params![user_id],
    )?;
    conn.execute(
        "UPDATE sessions SET revoked=1,reauthenticated=0 WHERE user_id=? AND (? IS NULL OR id<>?)",
        params![user_id, keep_session, keep_session],
    )?;
    if let Some(sid) = keep_session {
        conn.execute("UPDATE sessions SET epoch=(SELECT session_epoch FROM users WHERE id=?),reauthenticated=0 WHERE id=? AND user_id=? AND revoked=0",params![user_id,sid,user_id])?;
    }
    conn.execute("UPDATE devices SET trusted_epoch=-1 WHERE user_id=?", params![user_id])?;
    conn.execute("UPDATE dav_passwords SET revoked=1 WHERE owner_id=?", params![user_id])?;
    crate::smb::revoke(conn, user_id)?;
    crate::sftp::revoke(conn, user_id)?;
    conn.execute("UPDATE sync_tokens SET revoked=1 WHERE owner_id=?", params![user_id])?;
    conn.execute("DELETE FROM security_stepups WHERE user_id=?", params![user_id])?;
    clear_pending(conn, user_id)?;
    Ok(())
}

fn setup_value(user: &auth::SessionUser, secret: &[u8], id: &str) -> Value {
    let encoded = BASE32_NOPAD.encode(secret);
    let username = utf8_percent_encode(&user.username, NON_ALPHANUMERIC).to_string();
    json!({"secret":encoded,"otpauth_uri":format!("otpauth://totp/shNAS:{username}?secret={encoded}&issuer=shNAS"),"enrollment_id":id})
}

pub fn totp_enroll(config: &Config, user: &auth::SessionUser, token: &str) -> Result<Value> {
    if !auth::totp_available(config) {
        bail!("two-factor-unavailable")
    }
    let secret: [u8; 20] = rand::random();
    let (protected, version) = auth::protect_totp(config, &secret, None)?;
    let id = security::random_token(24);
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let proof = consume(&tx, config, user, "totp-enroll", "", token)?;
    tx.execute("INSERT INTO security_credentials(user_id,totp_secret,pending_totp_secret,totp_last_counter,pending_created,created,
        pending_totp_key_version,pending_session_id,pending_session_epoch,pending_factor_version,pending_id)
        VALUES(?,NULL,?,-1,?,?,?,?,?,?,?) ON CONFLICT(user_id) DO UPDATE SET
        pending_totp_secret=excluded.pending_totp_secret,pending_created=excluded.pending_created,pending_totp_key_version=excluded.pending_totp_key_version,
        pending_session_id=excluded.pending_session_id,pending_session_epoch=excluded.pending_session_epoch,
        pending_factor_version=excluded.pending_factor_version,pending_id=excluded.pending_id",
        params![user.id,protected,now,now,version,user.sid,user.session_epoch,proof.factor_version,id])?;
    tx.commit()?;
    Ok(setup_value(user, &secret, &id))
}

struct Pending {
    blob: Vec<u8>,
    key_version: Option<i64>,
    created: i64,
    id: String,
}
fn pending(conn: &Connection, user: &auth::SessionUser, id: Option<&str>) -> Result<Pending> {
    let factor = active_version(conn, user)?;
    let row=conn.query_row("SELECT pending_totp_secret,pending_totp_key_version,pending_created,pending_id
        FROM security_credentials WHERE user_id=? AND pending_session_id=? AND pending_session_epoch=? AND pending_factor_version=?",
        params![user.id,user.sid,user.session_epoch,factor],|r|Ok((r.get::<_,Option<Vec<u8>>>(0)?,r.get::<_,Option<i64>>(1)?,r.get::<_,i64>(2)?,r.get::<_,Option<String>>(3)?))).optional()?;
    let Some((Some(blob), key_version, created, Some(stored_id))) = row else { bail!("totp-enrollment-missing") };
    let now = auth::now();
    if created <= 0 || created > now || now - created >= PENDING_TTL {
        bail!("totp-enrollment-expired")
    }
    if id.is_some_and(|value| value != stored_id) {
        bail!("totp-enrollment-conflict")
    }
    Ok(Pending { blob, key_version, created, id: stored_id })
}

pub fn totp_pending(config: &Config, user: &auth::SessionUser) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let pending = pending(&conn, user, None)?;
    let secret = auth::unprotect_totp(config, &pending.blob, pending.key_version)
        .map_err(|_| anyhow::anyhow!("two-factor-unavailable"))?;
    Ok(setup_value(user, &secret, &pending.id))
}

pub fn totp_confirm(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    if !auth::security_budget(config, "totp-confirm", &user.id, 12, 300)? {
        bail!("step-up-throttled")
    }
    let id = body.get("enrollment_id").and_then(Value::as_str).unwrap_or("");
    if id.is_empty() || id.len() > 128 {
        bail!("totp-enrollment-conflict")
    }
    let mut conn = db::open(&config.db)?;
    let checked = pending(&conn, user, Some(id))?;
    let secret = auth::unprotect_totp(config, &checked.blob, checked.key_version)
        .map_err(|_| anyhow::anyhow!("two-factor-unavailable"))?;
    let code = body.get("code").and_then(Value::as_str).unwrap_or("").trim();
    let counter = auth::verify_totp_code(&secret, code, -1).context("invalid-totp")?;
    let codes = auth::recovery_codes();
    let hashes = security::password_hashes(&codes);
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    pending(&tx, user, Some(id))?;
    let changed = tx.execute(
        "UPDATE security_credentials SET totp_secret=pending_totp_secret,totp_key_version=pending_totp_key_version,
        totp_last_counter=? WHERE user_id=? AND pending_totp_secret=? AND pending_created=? AND pending_id=?
        AND pending_session_id=? AND pending_session_epoch=?",
        params![counter, user.id, checked.blob, checked.created, id, user.sid, user.session_epoch],
    )?;
    if changed != 1 {
        bail!("totp-enrollment-conflict")
    }
    tx.execute("DELETE FROM recovery_codes WHERE user_id=?", params![user.id])?;
    for hash in hashes {
        tx.execute(
            "INSERT INTO recovery_codes(user_id,code_hash,used,created) VALUES(?,?,0,?)",
            params![user.id, hash, auth::now()],
        )?;
    }
    changed_factor(&tx, &user.id, Some(&user.sid))?;
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'security.totp.enabled','','{}',?)",
        params![user.id, auth::now()],
    )?;
    tx.commit()?;
    Ok(json!({"enabled":true,"recovery_codes":codes}))
}

pub fn totp_cancel(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    let id = body.get("enrollment_id").and_then(Value::as_str).unwrap_or("");
    if id.is_empty() {
        bail!("totp-enrollment-conflict")
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    pending(&tx, user, Some(id))?;
    clear_pending(&tx, &user.id)?;
    tx.commit()?;
    Ok(json!({"cancelled":true}))
}

/// New recovery codes can stand in for the second factor, so a signed-in session alone is not enough.
pub fn recovery_regenerate(config: &Config, user: &auth::SessionUser, token: &str) -> Result<Value> {
    let mut conn = db::open(&config.db)?;
    // Refuse before the slow hashing; consuming the proof below checks it again.
    binding(&conn, user, "recovery-regenerate", "")?;
    if token.len() < 32 {
        bail!("step-up-required")
    }
    let codes = auth::recovery_codes();
    let hashes = security::password_hashes(&codes);
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    consume(&tx, config, user, "recovery-regenerate", "", token)?;
    let enabled: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM security_credentials WHERE user_id=? AND totp_secret IS NOT NULL)",
        params![user.id],
        |r| r.get(0),
    )?;
    if !enabled {
        bail!("totp-not-enabled")
    }
    tx.execute("DELETE FROM recovery_codes WHERE user_id=?", params![user.id])?;
    for hash in hashes {
        tx.execute(
            "INSERT INTO recovery_codes(user_id,code_hash,used,created) VALUES(?,?,0,?)",
            params![user.id, hash, auth::now()],
        )?;
    }
    tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'security.recovery.regenerated','','{}',?)",params![user.id,auth::now()])?;
    tx.commit()?;
    Ok(json!({"recovery_codes":codes}))
}

pub fn totp_disable(config: &Config, user: &auth::SessionUser, token: &str) -> Result<Value> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    consume(&tx, config, user, "totp-disable", "", token)?;
    let changed=tx.execute("UPDATE security_credentials SET totp_secret=NULL,totp_key_version=NULL,totp_last_counter=-1 WHERE user_id=? AND totp_secret IS NOT NULL",params![user.id])?;
    if changed != 1 {
        bail!("totp-not-enabled")
    }
    tx.execute("DELETE FROM recovery_codes WHERE user_id=?", params![user.id])?;
    changed_factor(&tx, &user.id, Some(&user.sid))?;
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'security.totp.disabled','','{}',?)",
        params![user.id, auth::now()],
    )?;
    tx.commit()?;
    Ok(json!({"enabled":false}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use hmac::{Hmac, Mac};
    use sha1::Sha1;
    use std::sync::Arc;

    fn fixture() -> (tempfile::TempDir, Config, auth::SessionUser) {
        let tmp = tempfile::tempdir().unwrap();
        let mut config = Config::test(tmp.path());
        config.totp_keyring = Arc::new(json!({"1":STANDARD.encode([7u8;32])}).to_string());
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('u1','user1','user',?,0,'active',1)",params![security::password_hash("ThisIsA-TestPassword!928")]).unwrap();
        for sid in ["session-one", "session-two"] {
            conn.execute("INSERT INTO sessions(id,user_id,csrf,expires,epoch,created,reauthenticated) VALUES(?,'u1','csrf',?,0,1,?)",params![sid,auth::now()+3600,auth::now()]).unwrap();
        }
        let mut headers = HeaderMap::new();
        headers.insert("cookie", "nas_session=session-one".parse().unwrap());
        let user = auth::authenticate(&config, &headers, false, false, "/api/v2/security/status").unwrap();
        (tmp, config, user)
    }
    fn grant(config: &Config, user: &auth::SessionUser, purpose: &str) -> String {
        let mut conn = db::open(&config.db).unwrap();
        let tx = conn.transaction().unwrap();
        let b = binding(&tx, user, purpose, "").unwrap();
        let value = issue(&tx, config, user, &b, "password").unwrap();
        tx.commit().unwrap();
        value["step_up_token"].as_str().unwrap().to_owned()
    }
    fn current_code(secret: &[u8]) -> String {
        let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(secret).unwrap();
        mac.update(&((auth::now() / 30) as u64).to_be_bytes());
        let digest = mac.finalize().into_bytes();
        let off = (digest[19] & 15) as usize;
        format!("{:06}", (u32::from_be_bytes(digest[off..off + 4].try_into().unwrap()) & 0x7fff_ffff) % 1_000_000)
    }
    #[test]
    fn recent_login_is_not_a_change_proof_and_grants_are_single_use_and_bound() {
        let (_tmp, c, u) = fixture();
        assert!(totp_enroll(&c, &u, "").unwrap_err().to_string().contains("step-up-required"));
        let token = grant(&c, &u, "totp-enroll");
        let mut other = u.clone();
        other.sid = "session-two".into();
        let conn = db::open(&c.db).unwrap();
        assert!(consume(&conn, &c, &other, "totp-enroll", "", &token).is_err());
        assert!(consume(&conn, &c, &u, "dav-password", "", &token).is_err());
        assert!(consume(&conn, &c, &u, "totp-enroll", "", &token).is_ok());
        assert!(consume(&conn, &c, &u, "totp-enroll", "", &token).is_err());
    }
    #[test]
    fn proof_cannot_survive_expiry_future_issue_or_epoch_change() {
        let (_tmp, c, u) = fixture();
        let token = grant(&c, &u, "totp-enroll");
        let conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE security_stepups SET created=?,expires=?", params![auth::now() + 60, auth::now() + 120])
            .unwrap();
        assert!(consume(&conn, &c, &u, "totp-enroll", "", &token).is_err());
        conn.execute("UPDATE security_stepups SET created=?,expires=?", params![auth::now() - 600, auth::now() - 1])
            .unwrap();
        assert!(consume(&conn, &c, &u, "totp-enroll", "", &token).is_err());
        let token = grant(&c, &u, "totp-enroll");
        conn.execute("UPDATE users SET factor_version=1", []).unwrap();
        assert!(consume(&conn, &c, &u, "totp-enroll", "", &token).is_err());
        conn.execute("UPDATE users SET factor_version=0,session_epoch=1", []).unwrap();
        assert!(consume(&conn, &c, &u, "totp-enroll", "", &token).is_err());
    }
    #[test]
    fn enrollment_secret_and_completion_belong_to_one_session_and_generation() {
        let (_tmp, c, u) = fixture();
        let one = totp_enroll(&c, &u, &grant(&c, &u, "totp-enroll")).unwrap();
        let mut other = u.clone();
        other.sid = "session-two".into();
        assert!(totp_pending(&c, &other).is_err());
        assert!(totp_cancel(&c, &other, &json!({"enrollment_id":one["enrollment_id"]})).is_err());
        let two = totp_enroll(&c, &u, &grant(&c, &u, "totp-enroll")).unwrap();
        let secret = BASE32_NOPAD.decode(one["secret"].as_str().unwrap().as_bytes()).unwrap();
        assert!(
            totp_confirm(&c, &u, &json!({"enrollment_id":one["enrollment_id"],"code":current_code(&secret)})).is_err()
        );
        let secret = BASE32_NOPAD.decode(two["secret"].as_str().unwrap().as_bytes()).unwrap();
        assert!(
            totp_confirm(&c, &other, &json!({"enrollment_id":two["enrollment_id"],"code":current_code(&secret)}))
                .is_err()
        );
        let value =
            totp_confirm(&c, &u, &json!({"enrollment_id":two["enrollment_id"],"code":current_code(&secret)})).unwrap();
        assert_eq!(value["enabled"], true);
        assert_eq!(value["recovery_codes"].as_array().unwrap().len(), 10);
        let conn = db::open(&c.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT revoked FROM sessions WHERE id='session-two'", [], |r| r.get::<_, i64>(0)).unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("SELECT epoch FROM sessions WHERE id='session-one'", [], |r| r.get::<_, i64>(0)).unwrap(),
            1
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM security_credentials WHERE pending_totp_secret IS NOT NULL",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }
    #[test]
    fn new_recovery_codes_need_their_own_identity_check() {
        let (_tmp, c, u) = fixture();
        assert!(
            recovery_regenerate(&c, &u, &grant(&c, &u, "recovery-regenerate"))
                .unwrap_err()
                .to_string()
                .contains("totp-not-enabled")
        );
        let one = totp_enroll(&c, &u, &grant(&c, &u, "totp-enroll")).unwrap();
        let secret = BASE32_NOPAD.decode(one["secret"].as_str().unwrap().as_bytes()).unwrap();
        let first =
            totp_confirm(&c, &u, &json!({"enrollment_id":one["enrollment_id"],"code":current_code(&secret)})).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("cookie", "nas_session=session-one".parse().unwrap());
        let u = auth::authenticate(&c, &headers, false, false, "/api/v2/security/status").unwrap();
        let conn = db::open(&c.db).unwrap();
        let stored = || {
            conn.prepare("SELECT code_hash FROM recovery_codes ORDER BY code_hash")
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(Result::unwrap)
                .collect::<Vec<_>>()
        };
        let before = stored();
        assert!(recovery_regenerate(&c, &u, "").unwrap_err().to_string().contains("step-up-required"));
        assert!(recovery_regenerate(&c, &u, &"x".repeat(43)).is_err());
        assert_eq!(stored(), before, "a refused request must keep the old codes");
        let b = binding(&conn, &u, "recovery-regenerate", "").unwrap();
        let token = issue(&conn, &c, &u, &b, "totp").unwrap()["step_up_token"].as_str().unwrap().to_owned();
        let next = recovery_regenerate(&c, &u, &token).unwrap();
        assert_eq!(next["recovery_codes"].as_array().unwrap().len(), 10);
        assert_ne!(next["recovery_codes"], first["recovery_codes"]);
        assert_eq!(stored().len(), 10);
        assert!(recovery_regenerate(&c, &u, &token).is_err(), "a proof works once");
    }
    #[test]
    fn password_only_cannot_replace_existing_totp_even_after_recent_login() {
        let (_tmp, c, u) = fixture();
        let conn = db::open(&c.db).unwrap();
        let secret = [8u8; 20];
        let (blob, version) = auth::protect_totp(&c, &secret, None).unwrap();
        conn.execute(
            "INSERT INTO security_credentials(user_id,totp_secret,totp_key_version,created) VALUES('u1',?,?,1)",
            params![blob, version],
        )
        .unwrap();
        let request = json!({"v":1,"purpose":"totp-enroll","current_password":"ThisIsA-TestPassword!928"});
        assert!(password_proof(&c, &u, &request).is_err());
        let b = binding(&conn, &u, "totp-enroll", "").unwrap();
        assert!(issue(&conn, &c, &u, &b, "password").is_err());
        let request = json!({"v":1,"purpose":"totp-enroll","method":"totp","code":current_code(&secret)});
        let proof = password_proof(&c, &u, &request).unwrap();
        assert!(proof["step_up_token"].as_str().is_some());
        assert!(password_proof(&c, &u, &request).is_err());
        let pending = totp_enroll(&c, &u, proof["step_up_token"].as_str().unwrap()).unwrap();
        assert!(pending["secret"].as_str().is_some());
        let stored: Vec<u8> = conn
            .query_row("SELECT totp_secret FROM security_credentials WHERE user_id='u1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, blob);
    }
    #[test]
    fn disabled_user_and_demoted_administrator_cannot_use_previously_issued_proofs() {
        let (_tmp, c, mut u) = fixture();
        let conn = db::open(&c.db).unwrap();
        let token = grant(&c, &u, "totp-enroll");
        conn.execute("UPDATE users SET state='disabled' WHERE id='u1'", []).unwrap();
        assert!(consume(&conn, &c, &u, "totp-enroll", "", &token).is_err());
        conn.execute("UPDATE users SET state='active',role='admin' WHERE id='u1'", []).unwrap();
        u.role = "admin".into();
        let b = binding(&conn, &u, "admin-totp-reset", "u1").unwrap();
        let proof = issue(&conn, &c, &u, &b, "password").unwrap();
        // The request's authenticated user snapshot still says administrator.
        // Consumption must re-check the current role inside its transaction.
        conn.execute("UPDATE users SET role='user' WHERE id='u1'", []).unwrap();
        assert!(consume(&conn, &c, &u, "admin-totp-reset", "u1", proof["step_up_token"].as_str().unwrap()).is_err());
    }
    #[test]
    fn failed_protected_transaction_does_not_consume_the_proof() {
        let (_tmp, c, u) = fixture();
        let token = grant(&c, &u, "totp-enroll");
        let mut conn = db::open(&c.db).unwrap();
        {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
            consume(&tx, &c, &u, "totp-enroll", "", &token).unwrap();
            // A protected write can fail after proof consumption. Dropping the
            // same transaction must roll back both resource and proof writes.
            assert!(tx.execute("UPDATE users SET username=NULL WHERE id='u1'", []).is_err());
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
        consume(&tx, &c, &u, "totp-enroll", "", &token).unwrap();
        tx.commit().unwrap();
        assert!(consume(&conn, &c, &u, "totp-enroll", "", &token).is_err());
    }
    #[test]
    fn queued_approval_is_sealed_expiring_and_requires_a_current_administrator() {
        let (_tmp, c, mut u) = fixture();
        let mut conn = db::open(&c.db).unwrap();
        conn.execute("UPDATE users SET role='admin' WHERE id='u1'", []).unwrap();
        u.role = "admin".into();
        let target = "a0".repeat(32);
        let b = binding(&conn, &u, "native-storage", &target).unwrap();
        let grant = issue(&conn, &c, &u, &b, "password").unwrap();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
        let proof =
            consume_queued(&tx, &c, &u, "native-storage", &target, grant["step_up_token"].as_str().unwrap()).unwrap();
        tx.commit().unwrap();
        assert!(
            consume_queued(&conn, &c, &u, "native-storage", &target, grant["step_up_token"].as_str().unwrap()).is_err()
        );
        let proof: QueuedBinding = serde_json::from_value(serde_json::to_value(proof).unwrap()).unwrap();
        conn.execute("DELETE FROM security_stepups WHERE consumed=1", []).unwrap();
        check_queued(&conn, &c, &proof, "native-storage", &target).unwrap();
        let mut edited = proof.clone();
        edited.expires += 300;
        assert!(check_queued(&conn, &c, &edited, "native-storage", &target).is_err());
        let other = "b1".repeat(32);
        let mut edited = proof.clone();
        edited.binding.target = other.clone();
        assert!(check_queued(&conn, &c, &edited, "native-storage", &other).is_err());
        let mut expired = proof.clone();
        expired.created = auth::now() - GRANT_TTL - 1;
        expired.expires = auth::now() - 1;
        expired.seal = queue_seal(&c, &expired).unwrap();
        assert!(check_queued(&conn, &c, &expired, "native-storage", &target).is_err());
        conn.execute("UPDATE users SET role='user' WHERE id='u1'", []).unwrap();
        assert!(check_queued(&conn, &c, &proof, "native-storage", &target).is_err());
        conn.execute("UPDATE users SET role='admin',factor_version=1 WHERE id='u1'", []).unwrap();
        assert!(check_queued(&conn, &c, &proof, "native-storage", &target).is_err());
    }
}
