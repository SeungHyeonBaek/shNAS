use crate::{
    auth::{self, LoginUser, SessionUser},
    config::{Config, LdapConfig},
    db, security,
};
use anyhow::{Context, Result, anyhow, bail};
use axum::{
    http::{HeaderMap, StatusCode},
    response::Response,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ldap3::{Ldap, LdapConnAsync, LdapConnSettings, Scope, SearchEntry, SearchOptions, ldap_escape};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, fs, net::SocketAddr, os::unix::fs::DirBuilderExt, sync::Arc, time::Duration};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const OPERATION_TIMEOUT: Duration = Duration::from_secs(12);
const SEARCH_TIME_LIMIT: i32 = 10;
const SEARCH_SIZE_LIMIT: i32 = 2;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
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
}

#[derive(Clone, Debug)]
struct DirectoryEntry {
    subject: String,
    dn: String,
    username: String,
    email: String,
    display_name: String,
}

fn configured(config: &Config) -> Result<Arc<LdapConfig>> {
    config.ldap.clone().context("ldap-disabled")
}

async fn connect(config: &LdapConfig) -> Result<Ldap> {
    let settings = LdapConnSettings::new().set_conn_timeout(CONNECT_TIMEOUT).set_starttls(config.starttls);
    let (conn, ldap) =
        LdapConnAsync::with_settings(settings, &config.url).await.map_err(|_| anyhow!("ldap-unavailable"))?;
    tokio::spawn(async move {
        let _ = conn.drive().await;
    });
    Ok(ldap)
}

fn text_values(entry: &SearchEntry, attribute: &str) -> Vec<String> {
    entry
        .attrs
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(attribute))
        .map(|(_, values)| values.clone())
        .unwrap_or_default()
}

fn binary_values(entry: &SearchEntry, attribute: &str) -> Vec<Vec<u8>> {
    if let Some((_, values)) = entry.bin_attrs.iter().find(|(name, _)| name.eq_ignore_ascii_case(attribute)) {
        return values.clone();
    }
    text_values(entry, attribute).into_iter().map(String::into_bytes).collect()
}

fn safe_text(mut values: Vec<String>, max: usize) -> String {
    if values.len() != 1 {
        return String::new();
    }
    let value = values.remove(0);
    if value.is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        String::new()
    } else {
        value
    }
}

fn safe_email(values: Vec<String>) -> String {
    let value = safe_text(values, 254);
    if value
        .split_once('@')
        .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty() && domain.contains('.'))
    {
        value
    } else {
        String::new()
    }
}

fn entry_from_search(config: &LdapConfig, entry: SearchEntry) -> Result<DirectoryEntry> {
    if entry.dn.is_empty() || entry.dn.len() > 2048 || entry.dn.chars().any(char::is_control) {
        bail!("ldap-invalid-entry")
    }
    let ids = binary_values(&entry, &config.id_attribute);
    if ids.len() != 1 || ids[0].is_empty() || ids[0].len() > 1024 {
        bail!("ldap-invalid-stable-id")
    };
    let subject = URL_SAFE_NO_PAD.encode(&ids[0]);
    let username = safe_text(text_values(&entry, &config.username_attribute), 128);
    if username.is_empty() {
        bail!("ldap-invalid-entry")
    }
    if let Some(required) = &config.required_group {
        let groups = text_values(&entry, &config.group_attribute);
        if !groups.iter().any(|group| group.trim().eq_ignore_ascii_case(required.trim())) {
            bail!("ldap-required-group-missing")
        }
    }
    let email = safe_email(text_values(&entry, &config.email_attribute));
    let display_name = safe_text(text_values(&entry, &config.display_name_attribute), 256);
    Ok(DirectoryEntry { subject, dn: entry.dn, username, email, display_name })
}

async fn search_entry(config: &LdapConfig, username: &str) -> Result<DirectoryEntry> {
    let username = username.trim();
    if username.is_empty() || username.len() > 256 || username.chars().any(char::is_control) {
        bail!("ldap-invalid-credentials")
    }
    let mut ldap = connect(config).await?;
    if !config.bind_dn.is_empty() {
        let result = ldap
            .with_timeout(OPERATION_TIMEOUT)
            .simple_bind(&config.bind_dn, config.bind_password.as_str())
            .await
            .map_err(|_| anyhow!("ldap-unavailable"))?;
        if result.rc != 0 {
            let _ = ldap.unbind().await;
            bail!("ldap-unavailable")
        }
    }
    let filter = config.user_filter.replace("{username}", ldap_escape(username).as_ref());
    let attrs = [
        &config.id_attribute,
        &config.username_attribute,
        &config.display_name_attribute,
        &config.email_attribute,
        &config.group_attribute,
    ]
    .into_iter()
    .cloned()
    .collect::<HashSet<_>>()
    .into_iter()
    .collect::<Vec<_>>();
    let search = ldap
        .with_search_options(SearchOptions::new().sizelimit(SEARCH_SIZE_LIMIT).timelimit(SEARCH_TIME_LIMIT))
        .with_timeout(OPERATION_TIMEOUT)
        .search(&config.base_dn, Scope::Subtree, &filter, attrs)
        .await
        .map_err(|_| anyhow!("ldap-unavailable"))?;
    let entries = search.0;
    let result = search.1;
    if result.rc != 0 {
        let _ = ldap.unbind().await;
        bail!("ldap-invalid-credentials")
    };
    let _ = ldap.unbind().await;
    if entries.len() != 1 {
        bail!("ldap-invalid-credentials")
    };
    entry_from_search(config, SearchEntry::construct(entries.into_iter().next().unwrap()))
}

async fn authenticate_entry(config: &LdapConfig, username: &str, password: &str) -> Result<DirectoryEntry> {
    if password.is_empty() || password.len() > 4096 {
        bail!("ldap-invalid-credentials")
    };
    let entry = search_entry(config, username).await?;
    let mut ldap = connect(config).await?;
    let result = ldap
        .with_timeout(OPERATION_TIMEOUT)
        .simple_bind(&entry.dn, password)
        .await
        .map_err(|_| anyhow!("ldap-unavailable"))?;
    let _ = ldap.unbind().await;
    if result.rc == 49 {
        bail!("ldap-invalid-credentials")
    }
    if result.rc != 0 {
        bail!("ldap-unavailable")
    }
    Ok(entry)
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

fn auto_username(config: &LdapConfig, entry: &DirectoryEntry) -> String {
    let mut base = entry
        .username
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || matches!(*character, '.' | '_' | '-'))
        .take(44)
        .collect::<String>();
    while base.starts_with(|character: char| !character.is_ascii_alphanumeric()) {
        base.remove(0);
    }
    if base.is_empty() {
        base = "ldap".into()
    }
    let suffix = hex::encode(&security::sha256(format!("{}\0{}", config.directory_id, entry.subject).as_bytes())[..6]);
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

fn resolve_user(
    config: &Config,
    ldap: &LdapConfig,
    entry: &DirectoryEntry,
    link_user_id: Option<&str>,
    credential_verified: bool,
) -> Result<LoginUser> {
    let now = auth::now();
    let verified_at = if credential_verified { now } else { 0 };
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut pending_home = PendingHome(None);
    let existing=tx.query_row("SELECT u.id,u.username,u.role,u.state,u.password_verifier,u.quota_bytes,u.must_change_password,u.session_epoch,u.guest,u.created,u.password_changed FROM ldap_identities i JOIN users u ON u.id=i.user_id WHERE i.directory_id=? AND i.subject=?",params![ldap.directory_id,entry.subject],login_user_row).optional()?;
    let user = if let Some(link) = link_user_id {
        let local=tx.query_row("SELECT id,username,role,state,password_verifier,quota_bytes,must_change_password,session_epoch,guest,created,password_changed FROM users WHERE id=?",params![link],login_user_row).optional()?.context("ldap-link-user-missing")?;
        if local.guest || local.state != "active" || local.must_change_password {
            bail!("ldap-account-unavailable")
        }
        if existing.as_ref().is_some_and(|bound| bound.id != local.id) {
            bail!("ldap-identity-already-linked")
        }
        match tx.execute("INSERT INTO ldap_identities(directory_id,subject,user_id,dn_snapshot,username_snapshot,email_snapshot,display_name_snapshot,created,last_verified) VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(directory_id,subject) DO UPDATE SET dn_snapshot=excluded.dn_snapshot,username_snapshot=excluded.username_snapshot,email_snapshot=excluded.email_snapshot,display_name_snapshot=excluded.display_name_snapshot,last_verified=CASE WHEN excluded.last_verified>0 THEN excluded.last_verified ELSE ldap_identities.last_verified END",params![ldap.directory_id,entry.subject,local.id,entry.dn,entry.username,entry.email,entry.display_name,now,verified_at]){Ok(_)=>{},Err(rusqlite::Error::SqliteFailure(failure,_))if failure.code==rusqlite::ErrorCode::ConstraintViolation=>bail!("ldap-identity-link-conflict"),Err(error)=>return Err(error.into())};
        local
    } else if let Some(existing) = existing {
        if existing.guest || existing.state != "active" || existing.must_change_password {
            bail!("ldap-account-unavailable")
        }
        tx.execute("UPDATE ldap_identities SET dn_snapshot=?,username_snapshot=?,email_snapshot=?,display_name_snapshot=?,last_verified=CASE WHEN ?>0 THEN ? ELSE last_verified END WHERE directory_id=? AND subject=?",params![entry.dn,entry.username,entry.email,entry.display_name,verified_at,verified_at,ldap.directory_id,entry.subject])?;
        existing
    } else {
        if !ldap.auto_provision {
            bail!("ldap-account-not-linked")
        };
        let id = uuid::Uuid::new_v4().to_string();
        let base = auto_username(ldap, entry);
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
            .context("ldap-username-unavailable")?;
        let verifier = security::password_hash(&security::random_token(48));
        let quota = i64::try_from(config.default_quota_user).unwrap_or(i64::MAX);
        tx.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created,password_changed,last_seen,display_name,email) VALUES(?,?,'user',?,?,'active',0,0,?,?,?,?,?)",params![id,username,verifier,quota,now,now,now,entry.display_name,entry.email])?;
        tx.execute("INSERT INTO ldap_identities(directory_id,subject,user_id,dn_snapshot,username_snapshot,email_snapshot,display_name_snapshot,created,last_verified) VALUES(?,?,?,?,?,?,?,?,?)",params![ldap.directory_id,entry.subject,id,entry.dn,entry.username,entry.email,entry.display_name,now,verified_at])?;
        let home = config.root.join("homes").join(&id);
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(&home)?;
        pending_home.0 = Some(home);
        tx.query_row("SELECT id,username,role,state,password_verifier,quota_bytes,must_change_password,session_epoch,guest,created,password_changed FROM users WHERE id=?",params![id],login_user_row)?
    };
    tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'identity.ldap.resolved','',?,?)",params![user.id,json!({"directory_id":ldap.directory_id,"subject_sha256":hex::encode(security::sha256(entry.subject.as_bytes()))}).to_string(),now])?;
    tx.commit()?;
    pending_home.0.take();
    Ok(user)
}

pub fn public_config(config: &Config) -> Value {
    match &config.ldap {
        Some(ldap) => json!({"v":1,"enabled":true,"label":ldap.label,"login_url":"/api/v2/ldap/login"}),
        None => json!({"v":1,"enabled":false}),
    }
}

pub async fn login(config: Arc<Config>, peer: SocketAddr, headers: HeaderMap, request: LoginRequest) -> Response {
    let key = auth::login_rate_key(&config, peer, &headers, &request.username);
    let now = auth::now();
    if auth::throttled(&key, now)
        || !auth::password_login_allowed(&config, peer, &headers, &request.username).unwrap_or(false)
    {
        let mut response = auth::v2_error("login-throttled", StatusCode::TOO_MANY_REQUESTS);
        response.headers_mut().insert("retry-after", axum::http::HeaderValue::from_static("300"));
        return response;
    }
    let ldap = match configured(&config) {
        Ok(value) => value,
        Err(_) => return auth::v2_error("ldap-disabled", StatusCode::FORBIDDEN),
    };
    match authenticate_entry(&ldap, &request.username, &request.password)
        .await
        .and_then(|entry| resolve_user(&config, &ldap, &entry, None, true))
    {
        Ok(user) => match auth::external_password_session(
            &config,
            peer,
            &headers,
            &user,
            request.remember,
            &request.totp_code,
            &request.recovery_code,
            &key,
        ) {
            Ok(response) => response,
            Err(error) => {
                eprintln!("ldap session failed: {error:#}");
                auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR)
            }
        },
        Err(error) => {
            let code = error.to_string();
            if code == "ldap-unavailable" {
                eprintln!("ldap login unavailable");
                return auth::v2_error("ldap-unavailable", StatusCode::SERVICE_UNAVAILABLE);
            }
            auth::failed(&key, now);
            auth::v2_error("invalid-credentials", StatusCode::UNAUTHORIZED)
        }
    }
}

pub async fn link(config: Arc<Config>, user: &SessionUser, username: &str, password: &str) -> Result<Value> {
    if user.guest || user.state != "active" || user.must_change_password {
        bail!("forbidden")
    }
    let ldap = configured(&config)?;
    let entry = authenticate_entry(&ldap, username, password).await?;
    let linked = resolve_user(&config, &ldap, &entry, Some(&user.id), true)?;
    Ok(
        json!({"v":1,"linked":true,"user_id":linked.id,"subject_hint":hex::encode(&security::sha256(entry.subject.as_bytes())[..6])}),
    )
}

pub fn status(config: &Config, user: &SessionUser) -> Result<Value> {
    let Some(ldap) = config.ldap.as_ref() else { return Ok(json!({"v":1,"enabled":false,"linked":false})) };
    let conn = db::open_readonly(&config.db)?;
    let row=conn.query_row("SELECT subject,last_verified,email_snapshot,username_snapshot FROM ldap_identities WHERE directory_id=? AND user_id=?",params![ldap.directory_id,user.id],|row|Ok((row.get::<_,String>(0)?,row.get::<_,i64>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?))).optional()?;
    Ok(match row {
        Some((subject, last_verified, email, username)) => {
            json!({"v":1,"enabled":true,"linked":true,"label":ldap.label,"directory_id":ldap.directory_id,"subject_hint":hex::encode(&security::sha256(subject.as_bytes())[..6]),"last_verified":last_verified,"email":email,"directory_username":username})
        }
        None => json!({"v":1,"enabled":true,"linked":false,"label":ldap.label,"directory_id":ldap.directory_id}),
    })
}

pub fn admin_overview(config: &Config) -> Result<Value> {
    let Some(ldap) = config.ldap.as_ref() else { return Ok(json!({"v":1,"enabled":false,"links":[]})) };
    let conn = db::open_readonly(&config.db)?;
    let links = {
        let mut statement=conn.prepare("SELECT i.subject,i.user_id,u.username,i.username_snapshot,i.email_snapshot,i.created,i.last_verified FROM ldap_identities i JOIN users u ON u.id=i.user_id WHERE i.directory_id=? ORDER BY u.username COLLATE NOCASE")?;
        statement.query_map(params![ldap.directory_id],|row|{let subject:String=row.get(0)?;Ok(json!({"subject_hint":hex::encode(&security::sha256(subject.as_bytes())[..6]),"user_id":row.get::<_,String>(1)?,"username":row.get::<_,String>(2)?,"directory_username":row.get::<_,String>(3)?,"email":row.get::<_,String>(4)?,"created":row.get::<_,i64>(5)?,"last_verified":row.get::<_,i64>(6)?}))})?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    Ok(
        json!({"v":1,"enabled":true,"directory_id":ldap.directory_id,"url":ldap.url,"base_dn":ldap.base_dn,"label":ldap.label,"auto_provision":ldap.auto_provision,"required_group":ldap.required_group,"id_attribute":ldap.id_attribute,"links":links}),
    )
}

pub async fn admin_link(
    config: Arc<Config>,
    admin: &SessionUser,
    user_id: &str,
    directory_username: &str,
) -> Result<Value> {
    if admin.role != "admin" {
        bail!("forbidden")
    }
    let ldap = configured(&config)?;
    let entry = search_entry(&ldap, directory_username).await?;
    let user = resolve_user(&config, &ldap, &entry, Some(user_id), false)?;
    let conn = db::open(&config.db)?;
    conn.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'admin.ldap.linked','',?,?)",params![admin.id,json!({"user_id":user.id,"directory_id":ldap.directory_id,"subject_sha256":hex::encode(security::sha256(entry.subject.as_bytes()))}).to_string(),auth::now()])?;
    Ok(
        json!({"v":1,"linked":true,"user_id":user.id,"subject_hint":hex::encode(&security::sha256(entry.subject.as_bytes())[..6])}),
    )
}

pub fn admin_unlink(config: &Config, admin: &SessionUser, user_id: &str) -> Result<Value> {
    if admin.role != "admin" {
        bail!("forbidden")
    }
    let ldap = configured(config)?;
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "DELETE FROM ldap_identities WHERE directory_id=? AND user_id=?",
        params![ldap.directory_id, user_id],
    )?;
    if changed == 0 {
        bail!("ldap-link-not-found")
    }
    tx.execute("UPDATE sessions SET revoked=1 WHERE user_id=?", params![user_id])?;
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'admin.ldap.unlinked','',?,?)",
        params![admin.id, json!({"user_id":user_id,"directory_id":ldap.directory_id}).to_string(), now],
    )?;
    tx.commit()?;
    Ok(json!({"v":1,"unlinked":true,"user_id":user_id,"sessions_revoked":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn config() -> LdapConfig {
        LdapConfig {
            directory_id: "corp".into(),
            url: "ldaps://ldap.example:636".into(),
            starttls: false,
            base_dn: "dc=example,dc=org".into(),
            bind_dn: "cn=reader,dc=example,dc=org".into(),
            bind_password: Arc::new("secret".into()),
            user_filter: "(&(objectClass=person)(uid={username}))".into(),
            id_attribute: "entryUUID".into(),
            username_attribute: "uid".into(),
            display_name_attribute: "displayName".into(),
            email_attribute: "mail".into(),
            group_attribute: "memberOf".into(),
            required_group: Some("cn=shnas,ou=groups,dc=example,dc=org".into()),
            auto_provision: true,
            label: "Company".into(),
        }
    }
    fn entry(group: &str) -> SearchEntry {
        SearchEntry {
            dn: "uid=alice,ou=people,dc=example,dc=org".into(),
            attrs: std::collections::HashMap::from([
                ("entryUUID".into(), vec!["d0f61b64-f177-4ea7-bdd4-11ae3891f956".into()]),
                ("uid".into(), vec!["alice".into()]),
                ("displayName".into(), vec!["Alice Example".into()]),
                ("mail".into(), vec!["alice@example.org".into()]),
                ("memberOf".into(), vec![group.into()]),
            ]),
            bin_attrs: std::collections::HashMap::new(),
        }
    }

    #[test]
    fn ldap_filter_escaping_prevents_injection() {
        let cfg = config();
        let hostile = "alice*)(|(uid=*))";
        let filter = cfg.user_filter.replace("{username}", ldap_escape(hostile).as_ref());
        assert!(filter.contains("\\2a\\29\\28|\\28uid=\\2a\\29\\29"));
        assert!(!filter.contains("alice*)("));
    }

    #[test]
    fn stable_identity_accepts_text_or_binary_and_enforces_group() {
        let cfg = config();
        let expected = URL_SAFE_NO_PAD.encode("d0f61b64-f177-4ea7-bdd4-11ae3891f956");
        let parsed = entry_from_search(&cfg, entry("CN=SHNAS,OU=GROUPS,DC=EXAMPLE,DC=ORG")).unwrap();
        assert_eq!(parsed.subject, expected);
        assert_eq!(parsed.username, "alice");
        let mut binary = entry("cn=shnas,ou=groups,dc=example,dc=org");
        binary.attrs.remove("entryUUID");
        binary.bin_attrs.insert("entryUUID".into(), vec![vec![0, 1, 2, 255]]);
        assert_eq!(entry_from_search(&cfg, binary).unwrap().subject, URL_SAFE_NO_PAD.encode([0, 1, 2, 255]));
        assert!(
            entry_from_search(&cfg, entry("cn=other,dc=example,dc=org"))
                .unwrap_err()
                .to_string()
                .contains("required-group")
        );
    }

    #[test]
    fn auto_provision_never_elevates_and_identity_is_not_username_bound() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = Config::test(temp.path());
        fs::create_dir_all(app.root.join("homes")).unwrap();
        app.default_quota_user = 1234;
        app.ldap = Some(Arc::new(config()));
        db::initialize(&app).unwrap();
        let cfg = app.ldap.clone().unwrap();
        let directory = entry_from_search(&cfg, entry("cn=shnas,ou=groups,dc=example,dc=org")).unwrap();
        let user = resolve_user(&app, &cfg, &directory, None, true).unwrap();
        assert_eq!(user.role, "user");
        assert_ne!(user.username, "alice");
        assert!(user.username.starts_with("alice-"));
        let again = resolve_user(&app, &cfg, &directory, None, true).unwrap();
        assert_eq!(again.id, user.id);
        let conn = db::open(&app.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT role FROM users WHERE id=?", params![user.id], |row| row.get::<_, String>(0))
                .unwrap(),
            "user"
        );
        assert_eq!(
            conn.query_row("SELECT quota_bytes FROM users WHERE id=?", params![user.id], |row| row.get::<_, i64>(0))
                .unwrap(),
            1234
        );
    }
}
