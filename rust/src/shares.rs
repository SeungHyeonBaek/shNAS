use crate::{auth, config::Config, db, files, mutations, paths, perf, security, uploads};
use anyhow::{Context, Result, bail};
use async_stream::stream;
use axum::{
    Json,
    body::{Body, Bytes},
    http::{HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use once_cell::sync::Lazy;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self},
    io,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

static SHARE_FAILED: Lazy<Mutex<HashMap<String, Vec<i64>>>> = Lazy::new(|| Mutex::new(HashMap::new()));

#[derive(Clone, Debug)]
pub struct ShareGrant {
    pub id: String,
    pub path: String,
    pub expires: i64,
    pub owner_id: String,
    pub scope: String,
    pub upload_only: bool,
    pub password_verifier: Option<String>,
    pub max_downloads: i64,
    pub transfer_id: Option<i64>,
    pub transfer_token: Option<String>,
    pub transfer_fence: Option<i64>,
}
fn grant_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ShareGrant> {
    Ok(ShareGrant {
        id: row.get("id")?,
        path: row.get("path")?,
        expires: row.get("expires")?,
        owner_id: row.get("owner_id")?,
        scope: row.get("scope")?,
        upload_only: row.get::<_, i64>("upload_only")? != 0,
        password_verifier: row.get("password_verifier")?,
        max_downloads: row.get("max_downloads")?,
        transfer_id: None,
        transfer_token: None,
        transfer_fence: None,
    })
}

fn rate_key(remote: &str, capability: &str) -> String {
    format!("{remote}\0{capability}")
}
fn prune_failed(map: &mut HashMap<String, Vec<i64>>, now: i64) {
    map.retain(|_, attempts| {
        attempts.retain(|stamp| *stamp > now - 300);
        !attempts.is_empty()
    });
}
fn rate_limited(config: &Config, key: &str, now: i64) -> bool {
    let mut map = SHARE_FAILED.lock().unwrap();
    prune_failed(&mut map, now);
    map.get(key).is_some_and(|v| v.len() >= config.share_rate_limit)
        || (!map.contains_key(key) && map.len() >= config.share_failed_max_keys)
}
fn record_failed(config: &Config, key: &str, now: i64) {
    let mut map = SHARE_FAILED.lock().unwrap();
    prune_failed(&mut map, now);
    if !map.contains_key(key) && map.len() >= config.share_failed_max_keys {
        return;
    }
    map.entry(key.to_owned()).or_default().push(now);
}
fn clear_failed(key: &str) {
    SHARE_FAILED.lock().unwrap().remove(key);
}

fn audit_tx(conn: &Connection, actor: &str, action: &str, path: &str, detail: Value) -> Result<()> {
    conn.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)",
        params![actor, action, path, serde_json::to_string(&detail).unwrap_or_else(|_| "{}".into()), auth::now()],
    )?;
    Ok(())
}
fn notify_tx(conn: &Connection, owner: &str, kind: &str, payload: Value, delivery_key: &str) -> Result<()> {
    let enabled = conn
        .query_row("SELECT enabled FROM notification_config WHERE user_id=?", params![owner], |r| r.get::<_, i64>(0))
        .optional()?
        .unwrap_or(0);
    if enabled != 0 {
        let now = auth::now();
        let wrapped = json!({"version":1,"payload":payload});
        conn.execute("INSERT OR IGNORE INTO notification_events(id,owner_id,kind,payload,delivery_key,state,created,updated) VALUES(?,?,?,?,?,'queued',?,?)",params![security::random_token(18),owner,kind,serde_json::to_string(&wrapped)?,delivery_key,now,now])?;
    }
    Ok(())
}

pub fn create(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    let scope = body.get("scope").and_then(Value::as_str).unwrap_or("home");
    let root = auth::scope_root(config, user, scope)?;
    let relative = body.get("path").and_then(Value::as_str).unwrap_or("");
    let source = paths::user_path(&root, relative)?;
    let meta = fs::symlink_metadata(&source)?;
    if meta.file_type().is_symlink() {
        bail!("share-target-required")
    };
    mutations::require_shared_owner(config, user, scope, &files::rel(&source, &root)?, meta.is_dir())?;
    let upload_only = body.get("upload_only").and_then(Value::as_bool).unwrap_or(false);
    if (upload_only && !meta.is_dir()) || (!upload_only && !meta.is_file()) {
        bail!("share-target-required")
    };
    let expires = body.get("expires").and_then(Value::as_i64).unwrap_or(0);
    let rules = crate::link_rules::read(&*db::open_readonly(&config.db)?)?;
    rules.permit(config, user, scope)?;
    let maximum = body.get("max_downloads").and_then(Value::as_i64).unwrap_or(0);
    let password = body.get("password").and_then(Value::as_str).unwrap_or("");
    if expires != 0 && expires <= auth::now() {
        bail!("invalid-expiry")
    };
    if maximum < 0 || password.len() > 1024 {
        bail!("invalid-share-policy")
    };
    rules.accept(password, expires)?;
    let id = security::random_token(32);
    let verifier = if password.is_empty() { None } else { Some(security::password_hash(password)) };
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let path = files::rel(&source, &root)?;
    tx.execute("INSERT INTO shares(id,path,expires,created,owner_id,scope,revoked,password_verifier,max_downloads,download_count,upload_only) VALUES(?,?,?,?,?,?,0,?,?,0,?)",params![id,path,expires,auth::now(),user.id,scope,verifier,maximum,upload_only as i64])?;
    audit_tx(
        &tx,
        &user.id,
        "share.created",
        &path,
        json!({"scope":scope,"expires":expires,"max_downloads":maximum,"upload_only":upload_only}),
    )?;
    notify_tx(
        &tx,
        &user.id,
        "share.created",
        json!({"share_id":id,"path":path,"scope":scope}),
        &format!("share.created:{id}"),
    )?;
    tx.commit()?;
    let scan = if upload_only {
        json!({"verdict":"required-before-publication"})
    } else {
        let namespace = crate::content_identity::namespace(&user.id, scope);
        let _ = crate::public_files::open(config, &namespace, &path);
        crate::antivirus::verdict_for(config, &namespace, &path).unwrap_or_else(|_| json!({"verdict":"unavailable"}))
    };
    Ok(
        json!({"scan":scan,"public_access_requires":"clean-immutable-artifact","id":id,"url":format!("{}{}",if upload_only{"/r/"}else{"/s/"},id),"expires":expires,"upload_only":upload_only,"max_downloads":maximum}),
    )
}

/// The links of a person in a space, or only those to one path, and what the rules allow here.
pub fn list(config: &Config, user: &auth::SessionUser, scope: &str, path: &str) -> Result<Value> {
    let root = auth::scope_root(config, user, scope)?;
    let path = if path.is_empty() { String::new() } else { files::rel(&paths::user_path(&root, path)?, &root)? };
    let conn = db::open_readonly(&config.db)?;
    let rows = {
        let mut stmt=conn.prepare("SELECT id,path,expires,created,revoked,max_downloads,download_count,upload_only,password_verifier FROM shares WHERE owner_id=?1 AND scope=?2 AND (?3='' OR path=?3) ORDER BY created DESC")?;
        stmt.query_map(params![user.id,scope,path],|r|Ok(json!({"id":r.get::<_,String>(0)?,"path":r.get::<_,String>(1)?,"expires":r.get::<_,i64>(2)?,"created":r.get::<_,i64>(3)?,"revoked":r.get::<_,i64>(4)?,"max_downloads":r.get::<_,i64>(5)?,"download_count":r.get::<_,i64>(6)?,"upload_only":r.get::<_,i64>(7)?,"password_protected":r.get::<_,Option<String>>(8)?.is_some()})))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let rules = crate::link_rules::read(&conn)?;
    let mut policy = rules.json();
    policy["allowed"] = json!(rules.permit(config, user, scope).is_ok());
    // Without it a link leads to nothing: unscanned files are never handed out.
    policy["scanner"] = json!(crate::antivirus::enabled(config));
    Ok(json!({"shares":rows,"policy":policy}))
}

/// Ends a link of this person, in whichever space the file is, and also when they may no longer see it.
pub fn revoke(config: &Config, user: &auth::SessionUser, id: &str) -> Result<Value> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let exists: i64 =
        tx.query_row("SELECT EXISTS(SELECT 1 FROM shares WHERE id=? AND owner_id=?)", params![id, user.id], |r| {
            r.get(0)
        })?;
    if exists == 0 {
        bail!("not-found")
    };
    tx.execute("UPDATE shares SET revoked=1 WHERE id=?", params![id])?;
    audit_tx(&tx, &user.id, "share.revoked", id, json!({}))?;
    tx.commit()?;
    Ok(json!({"revoked":true}))
}

fn share_needs_password(config: &Config, id: &str) -> Result<bool> {
    let conn = db::open_readonly(&config.db)?;
    Ok(conn
        .query_row("SELECT password_verifier FROM shares WHERE id=?", params![id], |r| r.get::<_, Option<String>>(0))
        .optional()?
        .flatten()
        .is_some())
}
fn cookie_suffix(id: &str) -> String {
    let hash = Sha256::digest(id.as_bytes());
    hex::encode(hash)[..16].to_owned()
}
fn unlock_token(config: &Config, id: &str, expires: i64) -> String {
    let payload = format!("{id}.{expires}");
    let mut data = b"shnas/share-unlock/v1\0".to_vec();
    data.extend_from_slice(payload.as_bytes());
    let mac = security::hmac_sha256(config.secret.as_ref().as_slice(), &data);
    format!("{expires}.{}", &hex::encode(mac)[..32])
}
fn unlock_valid(config: &Config, id: &str, token: &str) -> bool {
    let Some((stamp, _)) = token.split_once('.') else { return false };
    let Ok(expires) = stamp.parse::<i64>() else { return false };
    let now = auth::now();
    if expires <= now || expires > now + config.share_unlock_ttl * 2 {
        return false;
    };
    unlock_token(config, id, expires).as_bytes().ct_eq(token.as_bytes()).into()
}

pub fn authorize(
    config: &Config,
    id: &str,
    password: &str,
    consume: bool,
    remote: &str,
    unlocked: bool,
) -> Result<ShareGrant> {
    let now = auth::now();
    let key = rate_key(remote, id);
    if rate_limited(config, &key, now) {
        bail!("share-throttled")
    };
    // Checking a password is slow on purpose, so it happens before anything is locked: guessing
    // passwords of a link must not hold up everybody who saves a file.
    let (mut row, revoked) = {
        let conn = db::open_readonly(&config.db)?;
        conn.query_row("SELECT * FROM shares WHERE id=?", params![id], |r| {
            Ok((grant_from_row(r)?, r.get::<_, i64>("revoked")?))
        })
        .optional()?
        .context("share-missing")?
    };
    if revoked != 0 || (row.expires != 0 && row.expires <= now) {
        bail!("share-missing")
    };
    if row.password_verifier.is_some() && !unlocked {
        if !security::verify_password(password, row.password_verifier.as_deref().unwrap_or("")) {
            record_failed(config, &key, now);
            bail!("share-missing")
        };
        clear_failed(&key)
    }
    if consume && row.max_downloads > 0 {
        let mut conn = db::open(&config.db)?;
        let tx = conn.transaction()?;
        let changed=tx.execute("UPDATE shares SET download_count=download_count+1 WHERE id=? AND revoked=0 AND password_verifier IS ? AND (expires=0 OR expires>?) AND (max_downloads=0 OR download_count<max_downloads)",params![id,row.password_verifier,now])?;
        if changed == 0 {
            bail!("share-missing")
        };
        let token = security::random_token(24);
        tx.execute("INSERT INTO share_transfers(share_id,owner_id,started,completed,bytes,state,lease_token,lease_expires,lease_fence) VALUES(?,?,?,NULL,0,'started',?,?,1)",params![id,row.owner_id,now,token,now+60])?;
        row.transfer_id = Some(tx.last_insert_rowid());
        row.transfer_token = Some(token);
        row.transfer_fence = Some(1);
        tx.commit()?;
    }
    Ok(row)
}

fn finish_transfer(
    config: &Config,
    id: i64,
    succeeded: bool,
    byte_count: u64,
    token: &str,
    fence: i64,
) -> Result<bool> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let now = auth::now();
    let share=tx.query_row("SELECT share_id,state FROM share_transfers WHERE id=? AND lease_token=? AND lease_fence=? AND lease_expires>?",params![id,token,fence,now],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;
    let Some((share_id, state)) = share else { return Ok(false) };
    if state != "started" {
        return Ok(false);
    };
    let changed = if succeeded {
        tx.execute("UPDATE share_transfers SET state='completed',completed=?,bytes=?,lease_token=NULL,lease_expires=0 WHERE id=? AND state='started' AND lease_token=? AND lease_fence=? AND lease_expires>?",params![now,byte_count as i64,id,token,fence,now])?
    } else {
        let changed=tx.execute("UPDATE share_transfers SET state='failed',completed=?,lease_token=NULL,lease_expires=0 WHERE id=? AND state='started' AND lease_token=? AND lease_fence=? AND lease_expires>?",params![now,id,token,fence,now])?;
        if changed != 0 {
            tx.execute("UPDATE shares SET download_count=MAX(0,download_count-1) WHERE id=?", params![share_id])?;
        }
        changed
    };
    tx.commit()?;
    Ok(changed != 0)
}
fn heartbeat_transfer(config: &Config, id: i64, token: &str, fence: i64) -> Result<bool> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let now = auth::now();
    let changed=tx.execute("UPDATE share_transfers SET lease_expires=? WHERE id=? AND state='started' AND lease_token=? AND lease_fence=? AND lease_expires>?",params![now+60,id,token,fence,now])?;
    tx.commit()?;
    Ok(changed != 0)
}

struct TransferGuard {
    config: Config,
    id: i64,
    token: String,
    fence: i64,
    active: bool,
}
impl TransferGuard {
    fn new(config: &Config, grant: &ShareGrant) -> Option<Self> {
        Some(Self {
            config: config.clone(),
            id: grant.transfer_id?,
            token: grant.transfer_token.clone()?,
            fence: grant.transfer_fence?,
            active: true,
        })
    }
    fn success(&mut self, bytes: u64) {
        let _ = finish_transfer(&self.config, self.id, true, bytes, &self.token, self.fence);
        self.active = false;
    }
}
impl Drop for TransferGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = finish_transfer(&self.config, self.id, false, 0, &self.token, self.fence);
            self.active = false;
        }
    }
}

pub fn share_root(config: &Config, grant: &ShareGrant) -> Result<PathBuf> {
    let owner = crate::public_files::principal(config, &grant.owner_id, None)?;
    crate::link_rules::read(&*db::open_readonly(&config.db)?)?.permit(config, &owner, &grant.scope)?;
    let root = auth::scope_root(config, &owner, &grant.scope)?;
    if paths::reserved_scope_path(Path::new(&grant.path)) {
        bail!("reserved-path")
    }
    if grant.upload_only {
        mutations::require_scope_write(config, &owner, &grant.scope)?;
    }
    Ok(root)
}
fn grant_live(config: &Config, grant: &ShareGrant) -> bool {
    let valid = db::open_readonly(&config.db)
        .and_then(|conn| {
            Ok(conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM shares WHERE id=? AND revoked=0 AND (expires=0 OR expires>?))",
                params![grant.id, auth::now()],
                |r| r.get::<_, bool>(0),
            )?)
        })
        .unwrap_or(false);
    valid && share_root(config, grant).is_ok()
}
pub(crate) fn validate_upload_grant(config: &Config, grant: &ShareGrant, root: &Path, target: &Path) -> Result<()> {
    let conn = db::open_readonly(&config.db)?;
    let live:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM shares WHERE id=? AND owner_id=? AND scope=? AND path=? AND upload_only=1 AND revoked=0 AND (expires=0 OR expires>?) AND password_verifier IS ?)",params![grant.id,grant.owner_id,grant.scope,grant.path,auth::now(),grant.password_verifier],|r|r.get(0))?;
    if !live || share_root(config, grant)? != root {
        bail!("not-found")
    }
    let directory = paths::user_path(root, &grant.path)?;
    if target.parent() != Some(directory.as_path()) {
        bail!("forbidden")
    }
    Ok(())
}
fn public_json_not_found(status: StatusCode) -> Response {
    let mut response = (status, Json(json!({"error":"공유 링크가 만료되었거나 없습니다"}))).into_response();
    auth::apply_common_headers(response.headers_mut());
    response
}

pub fn gate(id: &str, failed: bool) -> Response {
    let warn = if failed {
        "<p class=\"bad\">비밀번호가 올바르지 않습니다. / That password is not correct.</p>"
    } else {
        ""
    };
    let body = format!(
        "<!doctype html><html lang=\"ko\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>보호된 공유 링크 / Protected link</title><link rel=\"stylesheet\" href=\"/assets/app.css\"></head><body class=\"share-gate\"><main class=\"gate-card\"><h1>보호된 공유 링크 / Protected link</h1><p>이 링크는 비밀번호로 보호되어 있습니다. / This link is password protected.</p>{warn}<form method=\"post\" action=\"/s/{id}/unlock\"><label for=\"sharePassword\">비밀번호 / Password</label><input id=\"sharePassword\" name=\"password\" type=\"password\" autocomplete=\"current-password\" required autofocus><button class=\"lime\" type=\"submit\">열기 / Unlock</button></form></main></body></html>"
    );
    let mut response = (StatusCode::UNAUTHORIZED, body).into_response();
    response.headers_mut().insert("content-type", HeaderValue::from_static("text/html; charset=utf-8"));
    auth::apply_common_headers(response.headers_mut());
    response
}

pub fn unlock(config: &Config, id: &str, remote: &str, headers: &HeaderMap, body: &Bytes) -> Response {
    if body.len() > 4096 || rate_limited(config, &rate_key(remote, id), auth::now()) {
        return gate(id, true);
    };
    let fields = url::form_urlencoded::parse(body).into_owned().collect::<HashMap<_, _>>();
    let password = fields.get("password").map(String::as_str).unwrap_or("");
    if authorize(config, id, password, false, remote, false).is_err() {
        return gate(id, true);
    };
    let expires = auth::now() + config.share_unlock_ttl;
    let secure = if headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("https"))
    {
        "; Secure"
    } else {
        ""
    };
    let mut response = StatusCode::SEE_OTHER.into_response();
    response.headers_mut().insert("location", HeaderValue::from_str(&format!("/s/{id}")).unwrap());
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_str(&format!(
            "nas_share_{}={}; Max-Age={}; HttpOnly; SameSite=Lax; Path=/s/{}{}",
            cookie_suffix(id),
            unlock_token(config, id, expires),
            config.share_unlock_ttl,
            id,
            secure
        ))
        .unwrap(),
    );
    auth::apply_common_headers(response.headers_mut());
    response
}

pub async fn public_get(config: &Config, id: &str, remote: &str, headers: &HeaderMap, head: bool) -> Response {
    if id.is_empty() {
        return public_json_not_found(StatusCode::NOT_FOUND);
    }
    let supplied = headers.get("x-share-password").and_then(|v| v.to_str().ok()).unwrap_or("");
    let mut unlocked = false;
    if supplied.is_empty() && share_needs_password(config, id).unwrap_or(false) {
        let cookies = auth::parse_cookies(headers);
        let key = format!("nas_share_{}", cookie_suffix(id));
        if !cookies.get(&key).is_some_and(|token| unlock_valid(config, id, token)) {
            return gate(id, false);
        }
        unlocked = true;
    }
    let grant = match authorize(config, id, supplied, !head, remote, unlocked) {
        Ok(value) => value,
        Err(error) => {
            return public_json_not_found(if error.to_string() == "share-throttled" {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::NOT_FOUND
            });
        }
    };
    // Own the reservation once, immediately. Every early exit (including a
    // pending scan, HEAD, 304 or invalid range) refunds it through this guard.
    let mut guard = TransferGuard::new(config, &grant);
    if grant.upload_only || share_root(config, &grant).is_err() {
        return public_json_not_found(StatusCode::NOT_FOUND);
    }
    let namespace = crate::content_identity::namespace(&grant.owner_id, &grant.scope);
    let artifact = match crate::public_files::open_async(config, &namespace, &grant.path).await {
        Ok(value) => value,
        Err(response) => return response,
    };
    let label = Path::new(&grant.path).file_name().and_then(|v| v.to_str()).unwrap_or("file").to_owned();
    let etag = format!("\"sha256-{}\"", artifact.digest);
    let method = if head { Method::HEAD } else { Method::GET };
    let selection = crate::http_file::select(headers, &method, artifact.size, &etag, artifact.modified);
    let mime = mime_guess::from_path(&label).first_raw().unwrap_or("application/octet-stream");
    let count = selection.length;
    let modified = artifact.modified;
    let body = if head || !selection.has_representation() {
        Body::empty()
    } else {
        perf::share_stream();
        let mut file = tokio::fs::File::from_std(artifact.file);
        if file.seek(std::io::SeekFrom::Start(selection.start)).await.is_err() {
            return public_json_not_found(StatusCode::NOT_FOUND);
        }
        let mut reader = ReaderStream::with_capacity(file.take(count), crate::files::STREAM_CHUNK_BYTES);
        let stream_config = config.clone();
        let stream = stream! {
            let mut sent=0u64;let mut last=Instant::now();
            if count==0{if let Some(current)=guard.as_mut(){current.success(0);}}
            while let Some(item)=reader.next().await{
                let chunk=match item{Ok(value)=>value,Err(error)=>{yield Err::<Bytes,io::Error>(error);return}};
                if last.elapsed()>=Duration::from_secs(5){
                    if !grant_live(&stream_config,&grant){yield Err::<Bytes,io::Error>(io::Error::other("share-access-revoked"));return}
                    if let Some(current)=guard.as_ref(){if !heartbeat_transfer(&current.config,current.id,&current.token,current.fence).unwrap_or(false){yield Err::<Bytes,io::Error>(io::Error::other("share-transfer-expired"));return}}
                    last=Instant::now();
                }
                sent+=chunk.len() as u64;
                if sent>=count{if let Some(current)=guard.as_mut(){current.success(sent);}}
                yield Ok::<Bytes,io::Error>(chunk);
            }
        };
        Body::from_stream(stream)
    };
    let mut response = Response::new(body);
    *response.status_mut() = selection.status;
    auth::apply_common_headers(response.headers_mut());
    crate::http_file::apply_headers(response.headers_mut(), &selection, &etag, modified);
    response.headers_mut().insert("content-type", HeaderValue::from_str(mime).unwrap());
    response.headers_mut().insert(
        "content-disposition",
        HeaderValue::from_str(&crate::names::disposition("attachment", &label)).unwrap(),
    );
    response
}

pub fn request_page(config: &Config, id: &str) -> Response {
    let conn = match db::open_readonly(&config.db) {
        Ok(v) => v,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let row = conn
        .query_row(
            "SELECT path,expires,revoked,password_verifier FROM shares WHERE id=? AND upload_only=1",
            params![id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, Option<String>>(3)?)),
        )
        .optional()
        .ok()
        .flatten();
    let now = auth::now();
    let Some((path, expires, revoked, password)) = row else { return StatusCode::NOT_FOUND.into_response() };
    if revoked != 0 || (expires != 0 && expires <= now) {
        return StatusCode::NOT_FOUND.into_response();
    };
    let target = Path::new(&path).file_name().and_then(|v| v.to_str()).unwrap_or("Shared");
    let body = format!(
        "<!doctype html><html lang='ko'><head><meta charset='utf-8'><meta name='viewport' content='width=device-width,initial-scale=1'><title>파일 요청 · shNAS</title><link rel='stylesheet' href='/assets/app.css'></head><body class='request-page'><main class='request-card' data-request-endpoint='/r/{id}' data-password-required='{}'><p class='kicker'>shNAS</p><h1>파일 요청 / File request</h1><p class='muted'>Shared에 파일을 올려 주세요. / Upload files to this shared folder.</p><p class='request-target'>업로드 대상 / Destination: <b>{target}</b></p><form id='requestForm' class='form'><label>파일 / Files<input id='requestFiles' type='file' multiple required></label><label id='requestPasswordLabel'>비밀번호 / Password<input id='requestPassword' type='password' autocomplete='current-password'></label><button class='lime' type='submit'>파일 올리기 / Upload files</button></form><p id='requestStatus' class='muted' role='status'></p><ul id='requestResults'></ul></main><script src='/assets/request.js' defer></script></body></html>",
        if password.is_some() { 1 } else { 0 }
    );
    let mut response = (StatusCode::OK, body).into_response();
    response.headers_mut().insert("content-type", HeaderValue::from_static("text/html; charset=utf-8"));
    auth::apply_common_headers(response.headers_mut());
    response
}

pub async fn request_upload(
    config: &Config,
    id: &str,
    remote: &str,
    headers: &HeaderMap,
    name: &str,
    body: Body,
) -> Response {
    let grant = match authorize(
        config,
        id,
        headers.get("x-share-password").and_then(|v| v.to_str().ok()).unwrap_or(""),
        false,
        remote,
        false,
    ) {
        Ok(v) => v,
        Err(error) => {
            return if error.to_string() == "share-throttled" {
                (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error":"not-found"}))).into_response()
            } else {
                (StatusCode::NOT_FOUND, Json(json!({"error":"not-found"}))).into_response()
            };
        }
    };
    if !grant.upload_only {
        return (StatusCode::NOT_FOUND, Json(json!({"error":"not-found"}))).into_response();
    };
    if paths::valid_name(name).is_err() {
        return (StatusCode::BAD_REQUEST, Json(json!({"error":"invalid-name"}))).into_response();
    };
    let root = match share_root(config, &grant) {
        Ok(v) => v,
        Err(_) => return public_json_not_found(StatusCode::NOT_FOUND),
    };
    let folder = match paths::user_path(&root, &grant.path) {
        Ok(v) => v,
        Err(_) => return (StatusCode::NOT_FOUND, Json(json!({"error":"not-found"}))).into_response(),
    };
    let meta = match fs::symlink_metadata(&folder) {
        Ok(v) => v,
        Err(_) => return (StatusCode::NOT_FOUND, Json(json!({"error":"not-found"}))).into_response(),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return (StatusCode::NOT_FOUND, Json(json!({"error":"not-found"}))).into_response();
    };
    let target = folder.join(name);
    match uploads::public_share_upload(config, &grant, &root, &target, headers, body).await {
        Ok(_) => (StatusCode::CREATED, Json(json!({"uploaded":true}))).into_response(),
        Err(error) if error.to_string() == "upload-too-large" => {
            (StatusCode::PAYLOAD_TOO_LARGE, Json(json!({"error":"upload-too-large"}))).into_response()
        }
        Err(error)
            if (error.to_string().starts_with("antivirus-") || error.to_string().starts_with("public-upload-")) =>
        {
            crate::public_files::error_response(error)
        }
        Err(_) => (StatusCode::BAD_REQUEST, Json(json!({"error":"upload-failed"}))).into_response(),
    }
}

pub fn reconcile_transfers(config: &Config) -> Result<()> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let now = auth::now();
    let rows = {
        let mut stmt=tx.prepare("SELECT share_id,count(*) FROM share_transfers WHERE state='started' AND (lease_token IS NULL OR lease_expires<=?) GROUP BY share_id")?;
        stmt.query_map(params![now], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (share, count) in rows {
        tx.execute("UPDATE shares SET download_count=MAX(0,download_count-?) WHERE id=?", params![count, share])?;
    }
    tx.execute("UPDATE share_transfers SET state='failed',completed=?,lease_token=NULL,lease_expires=0 WHERE state='started' AND (lease_token IS NULL OR lease_expires<=?)",params![now,now])?;
    tx.commit()?;
    Ok(())
}
