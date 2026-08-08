use crate::{config::Config, db, security};
use aes_gcm::{aead::{Aead, KeyInit, Payload}, Aes256Gcm, Nonce};
use anyhow::{bail, Context, Result};
use axum::{extract::ConnectInfo, http::{HeaderMap, HeaderValue, StatusCode}, response::{IntoResponse, Response}, Json};
use base64::{engine::general_purpose::{STANDARD as B64,URL_SAFE_NO_PAD}, Engine as _};
use cookie::Cookie;
use hmac::{Hmac, Mac};
use once_cell::sync::Lazy;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fs, net::{IpAddr, SocketAddr}, sync::{Arc, Mutex}, time::{SystemTime, UNIX_EPOCH}};
use subtle::ConstantTimeEq;

static FAILED: Lazy<Mutex<HashMap<String, Vec<i64>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
const RATE_WINDOW: i64 = 300;
const RATE_LIMIT: usize = 5;

#[derive(Clone, Debug)]
pub struct SessionUser {
    pub id: String,
    pub username: String,
    pub role: String,
    pub state: String,
    pub quota_bytes: i64,
    pub must_change_password: bool,
    pub session_epoch: i64,
    pub guest: bool,
    pub created: i64,
    pub password_changed: i64,
    pub privacy_mode: bool,
    pub csrf: String,
    pub sid: String,
    pub restricted: bool,
    pub device_id: String,
    pub display_name: String,
    pub email: String,
    pub timezone: String,
    pub locale: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UploadTokenClaims {
    v:u8,
    uid:String,
    stag:String,
    dev:String,
    exp:i64,
    nonce:String,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    #[serde(default)] pub username: String,
    #[serde(default)] pub password: String,
    #[serde(default, alias="totpCode", alias="code")] pub totp_code: String,
    #[serde(default, alias="recoveryCode")] pub recovery_code: String,
    #[serde(default)] pub bootstrap_token: String,
}

#[derive(Debug)]
struct LoginUser {
    id:String, username:String, role:String, state:String, password_verifier:String,
    quota_bytes:i64, must_change_password:bool, session_epoch:i64, guest:bool,
    created:i64, password_changed:i64,
}

pub fn now() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64 }

fn request_id() -> String { hex::encode(rand::random::<[u8;8]>()) }

pub fn v2_json(status: StatusCode, mut value: Value) -> Response {
    if let Value::Object(map)=&mut value { map.insert("request_id".into(), Value::String(request_id())); }
    let mut response=(status,Json(value)).into_response(); apply_common_headers(response.headers_mut()); response
}

pub fn v2_ok(value: Value) -> Response { v2_json(StatusCode::OK,value) }
pub fn v2_error(code: &str, status: StatusCode) -> Response { v2_json(status,json!({"error":{"code":code,"message":code}})) }
pub fn v2_error_details(code: &str, status: StatusCode, details: Value) -> Response { v2_json(status,json!({"error":{"code":code,"message":code,"details":details}})) }

pub fn apply_common_headers(headers: &mut HeaderMap) {
    headers.insert("x-content-type-options",HeaderValue::from_static("nosniff"));
    headers.insert("x-frame-options",HeaderValue::from_static("DENY"));
    headers.insert("referrer-policy",HeaderValue::from_static("no-referrer"));
    headers.insert("permissions-policy",HeaderValue::from_static("camera=(), microphone=(), geolocation=(), payment=(), usb=()"));
    headers.insert("cache-control",HeaderValue::from_static("private, no-store"));
    headers.insert("vary",HeaderValue::from_static("Cookie, Authorization"));
    headers.insert("content-security-policy",HeaderValue::from_static("default-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self' blob: https://upload.shnas.cloud; style-src 'self'; script-src 'self'; object-src 'self'; base-uri 'none'; frame-ancestors 'none'"));
}

pub fn parse_cookies(headers: &HeaderMap) -> HashMap<String,String> {
    let mut out=HashMap::new();
    for raw in headers.get_all("cookie").iter().filter_map(|v|v.to_str().ok()) {
        for part in raw.split(';') {
            if let Ok(c)=Cookie::parse(part.trim().to_owned()) { out.insert(c.name().to_owned(),c.value().to_owned()); }
        }
    }
    out
}

pub fn device_cookie_name(user_id:&str)->String {
    let digest=Sha256::digest(user_id.as_bytes()); format!("nas_device_{}",hex::encode(digest)[..32].to_owned())
}

fn supplied_device(cookies:&HashMap<String,String>, user_id:&str)->String {
    cookies.get(&device_cookie_name(user_id)).or_else(||cookies.get("nas_device_id")).cloned().unwrap_or_default()
}

fn device_label(user_agent:&str)->String {
    let ua=user_agent.to_ascii_lowercase();
    let platform=if ua.contains("iphone")||ua.contains("ipad"){"iOS"}else if ua.contains("android"){"Android"}else if ua.contains("windows"){"Windows"}else if ua.contains("mac os x")||ua.contains("macintosh"){"macOS"}else if ua.contains("linux"){"Linux"}else{"Unknown OS"};
    let browser=if ua.contains("edg/"){"Edge"}else if ua.contains("firefox/"){"Firefox"}else if ua.contains("chrome/")||ua.contains("chromium/"){"Chrome"}else if ua.contains("safari/")&&!ua.contains("chrome/"){"Safari"}else{"Browser"};
    format!("{browser} · {platform}")
}

fn registered_device(config:&Config,user_id:&str, supplied:&str)->Result<Option<String>> {
    if supplied.len()<20 || supplied.len()>128 {return Ok(None)}
    let conn=db::open(&config.db)?;
    conn.query_row("SELECT id FROM devices WHERE id=? AND user_id=? AND revoked=0",params![supplied,user_id],|r|r.get(0)).optional().map_err(Into::into)
}

fn ensure_device(config:&Config,user_id:&str,supplied:&str,user_agent:&str)->Result<String> {
    let conn=db::open(&config.db)?; let timestamp=now();
    if supplied.len()>=20 && supplied.len()<=128 {
        if let Some(id)=conn.query_row("SELECT id FROM devices WHERE id=? AND user_id=? AND revoked=0",params![supplied,user_id],|r|r.get::<_,String>(0)).optional()? {
            conn.execute("UPDATE devices SET last_seen=?,label=? WHERE id=? AND user_id=?",params![timestamp,device_label(user_agent),id,user_id])?; return Ok(id)
        }
    }
    let id=security::random_token(24);
    conn.execute("INSERT INTO devices(id,user_id,label,created,last_seen,revoked) VALUES(?,?,?,?,?,0)",params![id,user_id,device_label(user_agent),timestamp,timestamp])?;
    Ok(id)
}

fn make_session(config:&Config,user:&LoginUser,restricted:bool,device_id:&str)->Result<(String,String)> {
    let mut conn=db::open(&config.db)?; let tx=conn.transaction()?; let timestamp=now(); let expires=timestamp+config.session_ttl;
    tx.execute("DELETE FROM sessions WHERE user_id=? AND (expires<=? OR revoked=1 OR epoch<?)",params![user.id,timestamp,user.session_epoch])?;
    if let Some((sid,csrf))=tx.query_row("SELECT id,csrf FROM sessions WHERE user_id=? AND device_id=? AND revoked=0 AND expires>? AND epoch=? ORDER BY created DESC LIMIT 1",params![user.id,device_id,timestamp,user.session_epoch],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()? {
        tx.execute("UPDATE sessions SET revoked=1 WHERE user_id=? AND device_id=? AND revoked=0 AND id<>?",params![user.id,device_id,sid])?;
        tx.execute("UPDATE sessions SET expires=?,restricted=? WHERE id=? AND user_id=? AND revoked=0",params![expires,restricted as i64,sid,user.id])?;
        tx.commit()?; return Ok((sid,csrf))
    }
    let sid=security::random_token(32); let csrf=security::random_token(24);
    tx.execute("INSERT INTO sessions(id,user_id,csrf,expires,epoch,revoked,restricted,created,device_id) VALUES(?,?,?,?,?,0,?,?,?)",params![sid,user.id,csrf,expires,user.session_epoch,restricted as i64,timestamp,device_id])?;
    tx.commit()?; Ok((sid,csrf))
}

pub fn remote_ip(peer: SocketAddr,headers:&HeaderMap,config:&Config)->IpAddr {
    if config.trusted_proxies.iter().any(|p|p==&peer.ip().to_string()) {
        if let Some(ip)=headers.get("cf-connecting-ip").and_then(|v|v.to_str().ok()).and_then(|v|v.parse().ok()){return ip}
        if let Some(ip)=headers.get("x-forwarded-for").and_then(|v|v.to_str().ok()).and_then(|v|v.split(',').next()).and_then(|v|v.trim().parse().ok()){return ip}
    }
    peer.ip()
}

fn throttled(key:&str,timestamp:i64)->bool {
    let mut map=FAILED.lock().unwrap(); map.retain(|_,v|{v.retain(|t|timestamp-*t<RATE_WINDOW);!v.is_empty()});
    map.get(key).map_or(false,|v|v.len()>=RATE_LIMIT)
}
fn failed(key:&str,timestamp:i64)->bool {
    let mut map=FAILED.lock().unwrap(); let list=map.entry(key.to_owned()).or_default(); list.retain(|t|timestamp-*t<RATE_WINDOW); list.push(timestamp); list.len()<RATE_LIMIT
}
fn clear_failed(key:&str){FAILED.lock().unwrap().remove(key);}

fn totp_keyring(config:&Config)->Result<HashMap<i64,[u8;32]>> {
    let raw:HashMap<String,String>=serde_json::from_str(&config.totp_keyring).context("totp-keyring-invalid")?;
    let mut out=HashMap::new(); for (version,value) in raw { let version:i64=version.parse()?; let bytes=B64.decode(value)?; if bytes.len()!=32||version<1{bail!("totp-keyring-invalid")}; let mut key=[0u8;32];key.copy_from_slice(&bytes);out.insert(version,key); }
    if !out.contains_key(&config.totp_active_version){bail!("totp-active-key-unavailable")}; Ok(out)
}

pub fn unprotect_totp(config:&Config, blob:&[u8], expected_version:Option<i64>)->Result<Vec<u8>> {
    if blob.len()<33||blob[0]!=2{bail!("totp-secret-invalid")}; let version=i64::from(u32::from_be_bytes(blob[1..5].try_into()?));
    if expected_version.is_some_and(|v|v!=version){bail!("totp-key-version-mismatch")}; let keys=totp_keyring(config)?; let key=keys.get(&version).context("totp-key-unavailable")?;
    let mut aad=b"shNAS-totp-v2\0".to_vec();aad.extend_from_slice(&blob[1..5]); let cipher=Aes256Gcm::new_from_slice(key)?;
    cipher.decrypt(Nonce::from_slice(&blob[5..17]),Payload{msg:&blob[17..],aad:&aad}).map_err(|_|anyhow::anyhow!("totp-secret-invalid"))
}

fn totp(secret:&[u8],counter:i64)->String {
    let mut mac=<Hmac<Sha1> as Mac>::new_from_slice(secret).unwrap();mac.update(&(counter as u64).to_be_bytes());let digest=mac.finalize().into_bytes();let offset=(digest[19]&15) as usize;
    let number=(u32::from_be_bytes(digest[offset..offset+4].try_into().unwrap())&0x7fff_ffff)%1_000_000;format!("{number:06}")
}
pub fn verify_totp_code(secret:&[u8],code:&str,last:i64)->Option<i64>{let current=now()/30;for c in [current-1,current,current+1]{if c>last && totp(secret,c).as_bytes().ct_eq(code.as_bytes()).into(){return Some(c)}}None}

fn audit(conn:&rusqlite::Connection,actor:Option<&str>,action:&str,detail:&str)->Result<()> { conn.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?, '', ?,?)",params![actor,action,detail,now()])?;Ok(()) }

fn password_expired(config:&Config,user:&LoginUser)->bool { config.password_max_age>0 && user.password_changed>0 && now()-user.password_changed>=config.password_max_age }

pub async fn login(config:Arc<Config>,ConnectInfo(peer):ConnectInfo<SocketAddr>,headers:HeaderMap,Json(req):Json<LoginRequest>)->Response {
    match login_inner(&config,peer,&headers,req) { Ok(r)=>r,Err(e)=>{eprintln!("rust login error: {e:#}");v2_error("internal-error",StatusCode::INTERNAL_SERVER_ERROR)} }
}

fn login_inner(config:&Config,peer:SocketAddr,headers:&HeaderMap,req:LoginRequest)->Result<Response> {
    let username=req.username.trim();let timestamp=now();let key=format!("{}\0{}",remote_ip(peer,headers,config),username.to_ascii_lowercase());
    if throttled(&key,timestamp){return Ok(v2_error("login-throttled",StatusCode::TOO_MANY_REQUESTS))}
    let conn=db::open(&config.db)?;
    let user=conn.query_row("SELECT id,username,role,state,password_verifier,quota_bytes,must_change_password,session_epoch,guest,created,COALESCE(password_changed,0) FROM users WHERE username=? COLLATE NOCASE",params![username],|r|Ok(LoginUser{id:r.get(0)?,username:r.get(1)?,role:r.get(2)?,state:r.get(3)?,password_verifier:r.get(4)?,quota_bytes:r.get(5)?,must_change_password:r.get::<_,i64>(6)?!=0,session_epoch:r.get(7)?,guest:r.get::<_,i64>(8)?!=0,created:r.get(9)?,password_changed:r.get(10)?})).optional()?;
    let Some(user)=user else { failed(&key,timestamp); return Ok(v2_error("invalid-credentials",StatusCode::UNAUTHORIZED)); };
    let setup=user.username.eq_ignore_ascii_case("admin")&&(user.state=="password_change_required"||user.must_change_password);
    let capability=headers.get("x-nas-bootstrap-token").and_then(|v|v.to_str().ok()).filter(|v|!v.is_empty()).unwrap_or(&req.bootstrap_token);
    if setup && capability.is_empty(){return Ok(v2_error("bootstrap-token-required",StatusCode::UNAUTHORIZED))}
    let bootstrap_ok=!setup || (!config.bootstrap_token.is_empty() && capability.as_bytes().ct_eq(config.bootstrap_token.as_bytes()).into());
    if !bootstrap_ok || !security::verify_password(&req.password,&user.password_verifier) || matches!(user.state.as_str(),"disabled"|"retired") { failed(&key,timestamp);return Ok(v2_error("invalid-credentials",StatusCode::UNAUTHORIZED)); }
    let cookies=parse_cookies(headers);let supplied=supplied_device(&cookies,&user.id);let trusted=registered_device(config,&user.id,&supplied)?.is_some();
    let credential=conn.query_row("SELECT totp_secret,totp_key_version,totp_last_counter FROM security_credentials WHERE user_id=?",params![user.id],|r|Ok((r.get::<_,Option<Vec<u8>>>(0)?,r.get::<_,Option<i64>>(1)?,r.get::<_,i64>(2)?))).optional()?;
    if let Some((Some(blob),version,last))=credential { if !trusted {
        let secret=match unprotect_totp(config,&blob,version){Ok(v)=>v,Err(_)=>return Ok(v2_error("two-factor-unavailable",StatusCode::SERVICE_UNAVAILABLE))};
        if let Some(counter)=verify_totp_code(&secret,&req.totp_code,last){conn.execute("UPDATE security_credentials SET totp_last_counter=? WHERE user_id=?",params![counter,user.id])?;}
        else {
            let recovery=req.recovery_code.trim().to_ascii_lowercase();let mut matched=None;let mut stmt=conn.prepare("SELECT code_hash FROM recovery_codes WHERE user_id=? AND used=0")?;let rows=stmt.query_map(params![user.id],|r|r.get::<_,String>(0))?;
            for row in rows {let hash=row?;if !recovery.is_empty()&&security::verify_password(&recovery,&hash){matched=Some(hash);break}}
            if let Some(hash)=matched{conn.execute("UPDATE recovery_codes SET used=1 WHERE user_id=? AND code_hash=?",params![user.id,hash])?;audit(&conn,Some(&user.id),"security.recovery.used","")?;}
            else {let supplied_factor=!req.totp_code.trim().is_empty()||!recovery.is_empty();if supplied_factor{audit(&conn,Some(&user.id),"security.totp.failed",&remote_ip(peer,headers,config).to_string())?;failed(&key,timestamp);}return Ok(v2_error_details("two-factor-required",StatusCode::UNAUTHORIZED,json!({"challenge":"totp-or-recovery"})));}
        }
    }}
    clear_failed(&key);let expired=password_expired(config,&user);if expired{conn.execute("UPDATE users SET must_change_password=1,state='password_change_required' WHERE id=? AND state='active'",params![user.id])?;audit(&conn,Some(&user.id),"security.password.expired","")?;}
    conn.execute("UPDATE users SET last_seen=? WHERE id=?",params![timestamp,user.id])?;
    let restricted=expired||user.state=="password_change_required"||user.must_change_password;let user_agent=headers.get("user-agent").and_then(|v|v.to_str().ok()).unwrap_or("");let device=ensure_device(config,&user.id,&supplied,user_agent)?;let (sid,csrf)=make_session(config,&user,restricted,&device)?;audit(&conn,Some(&user.id),"login",&remote_ip(peer,headers,config).to_string())?;
    let secure=headers.get("x-forwarded-proto").and_then(|v|v.to_str().ok()).is_some_and(|v|v.eq_ignore_ascii_case("https"));let secure_attr=if secure{"; Secure"}else{""};
    let body=json!({"csrf":csrf,"user":user.username,"restricted":restricted});let mut response=(StatusCode::OK,Json(body)).into_response();apply_common_headers(response.headers_mut());
    response.headers_mut().append("set-cookie",HeaderValue::from_str(&format!("nas_session={sid}; Max-Age={}; HttpOnly; SameSite=Strict; Path=/{secure_attr}",config.session_ttl))?);
    response.headers_mut().append("set-cookie",HeaderValue::from_str(&format!("nas_csrf={csrf}; Max-Age={}; SameSite=Strict; Path=/{secure_attr}",config.session_ttl))?);
    response.headers_mut().append("set-cookie",HeaderValue::from_str(&format!("{}={device}; Max-Age={}; HttpOnly; SameSite=Strict; Path=/{secure_attr}",device_cookie_name(&user.id),config.device_ttl))?);
    Ok(response)
}


pub fn guest_login(config:&Config,peer:SocketAddr,headers:&HeaderMap)->Result<Response>{
    let timestamp=now();let ip=remote_ip(peer,headers,config);let key=format!("{}\\0guest",ip);if throttled(&key,timestamp){return Ok(v2_error("login-throttled",StatusCode::TOO_MANY_REQUESTS))}
    let mut conn=db::open(&config.db)?;let enabled=conn.query_row("SELECT value FROM settings WHERE name='guest_access'",[],|r|r.get::<_,String>(0)).optional()?.is_some_and(|v|v=="1");if !enabled{return Ok(v2_error("guest-access-disabled",StatusCode::FORBIDDEN))}
    let mut user=conn.query_row("SELECT id,username,role,state,password_verifier,quota_bytes,must_change_password,session_epoch,guest,created,COALESCE(password_changed,0) FROM users WHERE username='guest'",[],|r|Ok(LoginUser{id:r.get(0)?,username:r.get(1)?,role:r.get(2)?,state:r.get(3)?,password_verifier:r.get(4)?,quota_bytes:r.get(5)?,must_change_password:r.get::<_,i64>(6)?!=0,session_epoch:r.get(7)?,guest:r.get::<_,i64>(8)?!=0,created:r.get(9)?,password_changed:r.get(10)?})).optional()?;
    if user.is_none(){let id=uuid::Uuid::new_v4().to_string();let pw=security::random_token(32);conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created,guest) VALUES(?,'guest','user',?,0,'active',0,0,?,1)",params![id,security::password_hash(&pw),timestamp])?;fs::create_dir_all(config.root.join("homes").join(&id))?;user=Some(conn.query_row("SELECT id,username,role,state,password_verifier,quota_bytes,must_change_password,session_epoch,guest,created,COALESCE(password_changed,0) FROM users WHERE id=?",params![id],|r|Ok(LoginUser{id:r.get(0)?,username:r.get(1)?,role:r.get(2)?,state:r.get(3)?,password_verifier:r.get(4)?,quota_bytes:r.get(5)?,must_change_password:r.get::<_,i64>(6)?!=0,session_epoch:r.get(7)?,guest:r.get::<_,i64>(8)?!=0,created:r.get(9)?,password_changed:r.get(10)?}))?)}
    let user=user.unwrap();let cookies=parse_cookies(headers);let supplied=supplied_device(&cookies,&user.id);let ua=headers.get("user-agent").and_then(|v|v.to_str().ok()).unwrap_or("");let device=ensure_device(config,&user.id,&supplied,ua)?;let(sid,csrf)=make_session(config,&user,false,&device)?;audit(&conn,Some(&user.id),"login.guest",&ip.to_string())?;clear_failed(&key);
    let secure=headers.get("x-forwarded-proto").and_then(|v|v.to_str().ok()).is_some_and(|v|v.eq_ignore_ascii_case("https"));let secure_attr=if secure{"; Secure"}else{""};let mut response=(StatusCode::OK,Json(json!({"request_id":hex::encode(rand::random::<[u8;8]>()),"v":1,"csrf":csrf,"user":user.username,"guest":true}))).into_response();apply_common_headers(response.headers_mut());response.headers_mut().append("set-cookie",HeaderValue::from_str(&format!("nas_session={sid}; Max-Age={}; HttpOnly; SameSite=Strict; Path=/{secure_attr}",config.session_ttl))?);response.headers_mut().append("set-cookie",HeaderValue::from_str(&format!("nas_csrf={csrf}; Max-Age={}; SameSite=Strict; Path=/{secure_attr}",config.session_ttl))?);response.headers_mut().append("set-cookie",HeaderValue::from_str(&format!("{}={device}; Max-Age={}; HttpOnly; SameSite=Strict; Path=/{secure_attr}",device_cookie_name(&user.id),config.device_ttl))?);Ok(response)
}

pub fn authenticate(config:&Config,headers:&HeaderMap,csrf_required:bool,files:bool,path:&str)->Result<SessionUser,Response>{
    let cookies=parse_cookies(headers);let sid=cookies.get("nas_session").cloned().unwrap_or_default();let conn=db::open(&config.db).map_err(|_|v2_error("internal-error",StatusCode::INTERNAL_SERVER_ERROR))?;
    let row=conn.query_row("SELECT u.id,u.username,u.role,u.state,u.quota_bytes,u.must_change_password,u.session_epoch,u.guest,u.created,COALESCE(u.password_changed,0),COALESCE(u.privacy_mode,0),COALESCE(u.display_name,''),COALESCE(u.email,''),COALESCE(u.timezone,''),COALESCE(u.locale,''),s.csrf,s.expires,s.epoch,s.revoked,s.restricted,COALESCE(s.device_id,'') FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.id=?",params![sid],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,i64>(4)?,r.get::<_,i64>(5)?,r.get::<_,i64>(6)?,r.get::<_,i64>(7)?,r.get::<_,i64>(8)?,r.get::<_,i64>(9)?,r.get::<_,i64>(10)?,r.get::<_,String>(11)?,r.get::<_,String>(12)?,r.get::<_,String>(13)?,r.get::<_,String>(14)?,r.get::<_,String>(15)?,r.get::<_,i64>(16)?,r.get::<_,i64>(17)?,r.get::<_,i64>(18)?,r.get::<_,i64>(19)?,r.get::<_,String>(20)?))).optional().map_err(|_|v2_error("internal-error",StatusCode::INTERNAL_SERVER_ERROR))?;
    let Some((id,username,role,state,quota,must_change,session_epoch,guest,created,password_changed,privacy,display_name,email,timezone,locale,csrf,expires,epoch,revoked,restricted,device_id))=row else{return Err(v2_error("authentication-required",StatusCode::UNAUTHORIZED))};
    if revoked!=0||expires<now()||epoch!=session_epoch||matches!(state.as_str(),"disabled"|"retired"){return Err(v2_error("authentication-required",StatusCode::UNAUTHORIZED))}
    if csrf_required && headers.get("x-csrf-token").and_then(|v|v.to_str().ok()).map_or(true,|v|!bool::from(v.as_bytes().ct_eq(csrf.as_bytes()))){return Err(v2_error("csrf-invalid",StatusCode::FORBIDDEN))}
    if files&&(restricted!=0||must_change!=0||state=="password_change_required"){return Err(v2_error("password-change-required",StatusCode::FORBIDDEN))}
    if guest!=0&&!guest_may_call(path){return Err(v2_error("guest-scope-forbidden",StatusCode::FORBIDDEN))}
    Ok(SessionUser{id,username,role,state,quota_bytes:quota,must_change_password:must_change!=0,session_epoch,guest:guest!=0,created,password_changed,privacy_mode:privacy!=0,csrf,sid,restricted:restricted!=0,device_id,display_name,email,timezone,locale})
}

pub fn issue_upload_token(config:&Config,user:&SessionUser,requested_ttl:i64)->Result<Value>{
    if config.upload_public_base.is_empty(){return Ok(json!({"v":1,"enabled":false}))}
    if user.guest{bail!("forbidden")}
    let now=now();let conn=db::open(&config.db)?;let session_expires:i64=conn.query_row("SELECT expires FROM sessions WHERE id=? AND user_id=? AND revoked=0",params![user.sid,user.id],|r|r.get(0))?;
    let ttl=requested_ttl.clamp(300,3600);let exp=(now+ttl).min(session_expires);if exp<=now{bail!("authentication-required")}
    let mut tag_data=b"shnas/upload-session-tag/v1\0".to_vec();tag_data.extend_from_slice(user.sid.as_bytes());let stag=URL_SAFE_NO_PAD.encode(security::hmac_sha256(config.secret.as_ref().as_slice(),&tag_data));
    let claims=UploadTokenClaims{v:1,uid:user.id.clone(),stag,dev:user.device_id.clone(),exp,nonce:security::random_token(18)};
    let encoded=URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims)?);let mut signed=b"shnas/upload-token/v1\0".to_vec();signed.extend_from_slice(encoded.as_bytes());
    let signature=URL_SAFE_NO_PAD.encode(security::hmac_sha256(config.secret.as_ref().as_slice(),&signed));let token=format!("u1.{encoded}.{signature}");
    Ok(json!({"v":1,"enabled":true,"token":token,"expires":exp,"upload_base":config.upload_public_base.as_str(),"protocol":1}))
}

fn bearer(headers:&HeaderMap)->Option<&str>{let raw=headers.get("authorization")?.to_str().ok()?;let(mut parts)=raw.splitn(2,' ');let scheme=parts.next()?;let token=parts.next()?.trim();if scheme.eq_ignore_ascii_case("bearer")&&!token.is_empty(){Some(token)}else{None}}

fn authenticate_upload_token(config:&Config,headers:&HeaderMap,path:&str)->Result<SessionUser,Response>{
    let token=bearer(headers).ok_or_else(||v2_error("authentication-required",StatusCode::UNAUTHORIZED))?;let parts=token.split('.').collect::<Vec<_>>();if parts.len()!=3||parts[0]!="u1"{return Err(v2_error("upload-token-invalid",StatusCode::UNAUTHORIZED))}
    let mut signed=b"shnas/upload-token/v1\0".to_vec();signed.extend_from_slice(parts[1].as_bytes());let expected=URL_SAFE_NO_PAD.encode(security::hmac_sha256(config.secret.as_ref().as_slice(),&signed));
    if !bool::from(expected.as_bytes().ct_eq(parts[2].as_bytes())){return Err(v2_error("upload-token-invalid",StatusCode::UNAUTHORIZED))}
    let raw=URL_SAFE_NO_PAD.decode(parts[1]).map_err(|_|v2_error("upload-token-invalid",StatusCode::UNAUTHORIZED))?;let claims:UploadTokenClaims=serde_json::from_slice(&raw).map_err(|_|v2_error("upload-token-invalid",StatusCode::UNAUTHORIZED))?;
    let now=now();if claims.v!=1||claims.exp<=now||claims.exp>now+3700||claims.nonce.len()<16{return Err(v2_error("upload-token-expired",StatusCode::UNAUTHORIZED))}
    let conn=db::open(&config.db).map_err(|_|v2_error("internal-error",StatusCode::INTERNAL_SERVER_ERROR))?;let candidates={let mut stmt=conn.prepare("SELECT s.id FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.user_id=? AND COALESCE(s.device_id,'')=? AND s.revoked=0 AND s.expires>? AND s.epoch=u.session_epoch AND u.state NOT IN ('disabled','retired')").map_err(|_|v2_error("internal-error",StatusCode::INTERNAL_SERVER_ERROR))?;stmt.query_map(params![claims.uid,claims.dev,now],|r|r.get::<_,String>(0)).map_err(|_|v2_error("internal-error",StatusCode::INTERNAL_SERVER_ERROR))?.filter_map(Result::ok).collect::<Vec<_>>()};drop(conn);
    let mut matched=None;for sid in candidates{let mut tag_data=b"shnas/upload-session-tag/v1\0".to_vec();tag_data.extend_from_slice(sid.as_bytes());let tag=URL_SAFE_NO_PAD.encode(security::hmac_sha256(config.secret.as_ref().as_slice(),&tag_data));if bool::from(tag.as_bytes().ct_eq(claims.stag.as_bytes())){matched=Some(sid);break}}
    let Some(sid)=matched else{return Err(v2_error("upload-token-invalid",StatusCode::UNAUTHORIZED))};let mut synthetic=HeaderMap::new();let cookie=HeaderValue::from_str(&format!("nas_session={sid}")).map_err(|_|v2_error("upload-token-invalid",StatusCode::UNAUTHORIZED))?;synthetic.insert("cookie",cookie);
    let user=authenticate(config,&synthetic,false,true,path)?;if user.id!=claims.uid||user.device_id!=claims.dev{return Err(v2_error("upload-token-invalid",StatusCode::UNAUTHORIZED))}Ok(user)
}

pub fn authenticate_upload(config:&Config,headers:&HeaderMap,csrf_required:bool,path:&str)->Result<SessionUser,Response>{
    if bearer(headers).is_some(){authenticate_upload_token(config,headers,path)}else{authenticate(config,headers,csrf_required,true,path)}
}

fn guest_may_call(path:&str)->bool{
    const EXACT:&[&str]=&["/api/v2/me","/api/v2/logout","/api/v2/capabilities","/api/v2/security/policy","/api/v2/shared/policy","/api/v2/files/list","/api/v2/files/download","/api/v2/files/preview","/api/v2/files/thumbnail","/api/v2/files/document","/api/v2/files/archive-list","/api/v2/files/archive-member","/api/v2/files/guest-edit","/api/v2/files/office-session","/api/v2/files/office-save-as","/api/v2/files/office-convert-save","/api/v2/files/hwp-session","/api/v2/files/text-session","/api/v2/files/hwp-content","/api/v2/files/text-content","/api/v2/files/hwp-save","/api/v2/files/text-save","/api/v2/files/hwp-save-as","/api/v2/files/text-save-as","/api/v2/files/delete","/api/v2/files/mkdir","/api/v2/files/rename","/api/v2/files/move","/api/v2/storage","/api/v2/info","/api/v2/version","/api/v2/trash","/api/v2/uploads/resumable","/api/v2/uploads/resumable/complete"];
    EXACT.contains(&path)||path.starts_with("/api/v2/uploads/resumable/")
}

pub fn scope_root(config:&Config,user:&SessionUser,scope:&str)->Result<std::path::PathBuf>{
    if user.guest&&scope!="shared"{bail!("guest-scope-forbidden")}
    let conn=db::open(&config.db)?;
    let root=if scope=="home"{config.root.join("homes").join(&user.id)}else if scope=="shared"{config.root.join("shared")}else if let Some(uid)=scope.strip_prefix("home:"){if user.role!="admin"{bail!("forbidden")};let exists:i64=conn.query_row("SELECT count(*) FROM users WHERE id=?",params![uid],|r|r.get(0))?;if exists==0{bail!("user-not-found")};config.root.join("homes").join(uid)}else if let Some(folder)=scope.strip_prefix("team:"){
        let access:Option<String>=conn.query_row("SELECT CASE WHEN f.created_by=? THEN 'manage' ELSE (SELECT access FROM folder_grants g WHERE g.folder_id=f.id AND ((g.subject_kind='user' AND g.subject_id=?) OR (g.subject_kind='group' AND g.subject_id IN (SELECT group_id FROM group_members WHERE user_id=?))) ORDER BY CASE access WHEN 'manage' THEN 3 WHEN 'write' THEN 2 ELSE 1 END DESC LIMIT 1) END FROM team_folders f WHERE f.id=?",params![user.id,user.id,user.id,folder],|r|r.get(0)).optional()?.flatten();
        if access.is_none(){bail!("forbidden")};let storage:String=conn.query_row("SELECT storage FROM team_folders WHERE id=?",params![folder],|r|r.get(0))?;config.root.join("teams").join(storage)
    }else{bail!("forbidden")};
    let homes=config.root.join("homes");if root.starts_with(&homes){let exists:i64=conn.query_row("SELECT count(*) FROM users WHERE id=?",params![root.file_name().and_then(|v|v.to_str()).unwrap_or("")],|r|r.get(0))?;if exists==0{bail!("user-not-found")}}
    Ok(root)
}


pub fn totp_available(config:&Config)->bool { totp_keyring(config).is_ok() }

pub fn protect_totp(config:&Config, secret:&[u8], key_version:Option<i64>)->Result<(Vec<u8>,i64)> {
    let keys=totp_keyring(config)?;
    let version=key_version.unwrap_or(config.totp_active_version);
    let key=keys.get(&version).context("totp-key-unavailable")?;
    let nonce:[u8;12]=rand::random();
    let mut version_bytes=[0u8;4]; version_bytes.copy_from_slice(&(version as u32).to_be_bytes());
    let mut aad=b"shNAS-totp-v2\0".to_vec(); aad.extend_from_slice(&version_bytes);
    let cipher=Aes256Gcm::new_from_slice(key)?;
    let encrypted=cipher.encrypt(Nonce::from_slice(&nonce),Payload{msg:secret,aad:&aad}).map_err(|_|anyhow::anyhow!("totp-secret-invalid"))?;
    let mut out=Vec::with_capacity(1+4+12+encrypted.len()); out.push(2); out.extend_from_slice(&version_bytes); out.extend_from_slice(&nonce); out.extend_from_slice(&encrypted);
    Ok((out,version))
}

pub fn recovery_codes()->Vec<String>{
    (0..10).map(|_|format!("{}-{}",hex::encode(rand::random::<[u8;4]>()),hex::encode(rand::random::<[u8;4]>()))).collect()
}

pub fn capabilities(config:&Config)->Result<Value>{
    let conn=db::open(&config.db)?;let mut features=HashMap::new();let mut stmt=conn.prepare("SELECT name,enabled FROM feature_flags")?;for row in stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?!=0)))?{let(k,v)=row?;features.insert(k,v);};
    let totp=totp_keyring(config).is_ok();let preview=std::env::var("NAS_DOCRENDER_URL").is_ok();let editing=std::env::var("NAS_OFFICE_PUBLIC_URL").is_ok()&&std::env::var("NAS_OFFICE_JWT_SECRET").is_ok()&&std::env::var("NAS_OFFICE_CALLBACK_BASE").is_ok();
    Ok(json!({"v":1,"capabilities":{"media":*features.get("media").unwrap_or(&false),"resumable_upload":*features.get("resumable_upload").unwrap_or(&false),"notifications":true,"totp":totp,"document_preview":preview,"document_editing":editing}}))
}
