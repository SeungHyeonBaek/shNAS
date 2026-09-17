use crate::{auth::{self,SessionUser},config::Config,db,security,sync_tokens};
use anyhow::{anyhow,bail,Context,Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD,Engine as _};
use data_encoding::BASE32_NOPAD;
use rusqlite::{params,OptionalExtension,Transaction,TransactionBehavior};
use serde::Deserialize;
use serde_json::{json,Value};
use std::{collections::HashMap,net::IpAddr,sync::{LazyLock,Mutex}};
use subtle::ConstantTimeEq;

const ENROLLMENT_TTL:i64=600;
const POLL_INTERVAL:i64=5;
const CAPACITY:i64=2048;
const RATE_WINDOW:i64=60;
const START_RATE_LIMIT:usize=10;
const APPROVAL_RATE_LIMIT:usize=20;
const POLL_RATE_LIMIT:usize=180;
const RATE_KEYS:usize=10_000;

static START_ATTEMPTS:LazyLock<Mutex<HashMap<IpAddr,Vec<i64>>>>=LazyLock::new(||Mutex::new(HashMap::new()));
static APPROVAL_ATTEMPTS:LazyLock<Mutex<HashMap<String,Vec<i64>>>>=LazyLock::new(||Mutex::new(HashMap::new()));
static POLL_ATTEMPTS:LazyLock<Mutex<HashMap<IpAddr,Vec<i64>>>>=LazyLock::new(||Mutex::new(HashMap::new()));

#[derive(Debug,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartRequest{pub v:i64,pub name:String,pub ttl_days:i64,pub secret_challenge:String}

#[derive(Debug,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PollRequest{pub v:i64,pub id:String,pub client_secret:String}

#[derive(Debug,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeRequest{pub v:i64,pub user_code:String}

fn check_rate<K:Eq+std::hash::Hash+Clone>(map:&Mutex<HashMap<K,Vec<i64>>>,key:K,limit:usize,now:i64)->Result<()>{
    let mut values=map.lock().map_err(|_|anyhow!("sync-enrollment-rate-unavailable"))?;
    values.retain(|_,attempts|{attempts.retain(|time|now-*time<RATE_WINDOW);!attempts.is_empty()});
    if !values.contains_key(&key)&&values.len()>=RATE_KEYS{bail!("sync-enrollment-busy")}
    let attempts=values.entry(key).or_default();if attempts.len()>=limit{bail!("sync-enrollment-rate-limited")}attempts.push(now);Ok(())
}

fn secret_challenge(secret:&str)->[u8;32]{security::sha256(secret.as_bytes())}
fn code_hash(config:&Config,normalized:&str)->[u8;32]{let mut data=b"shnas/sync-enrollment/code/v1\0".to_vec();data.extend_from_slice(normalized.as_bytes());security::hmac_sha256(config.secret.as_ref(),&data)}
fn id_hint(id:&str)->String{hex::encode(&security::sha256(id.as_bytes())[..6])}
fn delivery_key(secret:&str)->[u8;32]{let mut data=b"shnas/sync-enrollment/delivery/v1\0".to_vec();data.extend_from_slice(secret.as_bytes());security::sha256(&data)}
fn delivery_aad(id:&str)->Vec<u8>{let mut data=b"shnas/sync-enrollment/token/v1\0".to_vec();data.extend_from_slice(id.as_bytes());data}

fn normalize_code(raw:&str)->Result<String>{let value=raw.chars().filter(|value|!matches!(*value,'-'|' ')).collect::<String>().to_ascii_uppercase();if value.len()!=8||!value.bytes().all(|value|value.is_ascii_uppercase()||value.is_ascii_digit()){bail!("sync-enrollment-not-found")}Ok(value)}
fn display_code(normalized:&str)->String{format!("{}-{}",&normalized[..4],&normalized[4..])}
fn new_code()->String{let seed=security::random_token(32);BASE32_NOPAD.encode(&security::sha256(seed.as_bytes())[..5])}
fn valid_id(value:&str)->bool{(20..=64).contains(&value.len())&&value.bytes().all(|value|value.is_ascii_alphanumeric()||matches!(value,b'_'|b'-'))}
fn valid_secret(value:&str)->bool{(43..=128).contains(&value.len())&&!value.chars().any(char::is_whitespace)&&value.is_ascii()}

fn prune(tx:&Transaction<'_>,now:i64)->Result<usize>{
    tx.execute("UPDATE sync_tokens SET revoked=1 WHERE revoked=0 AND id IN (SELECT issued_token_id FROM sync_device_enrollments WHERE expires<=? AND state!='acknowledged' AND issued_token_id IS NOT NULL)",params![now])?;
    Ok(tx.execute("DELETE FROM sync_device_enrollments WHERE expires<=?",params![now])?)
}

pub fn start(config:&Config,ip:IpAddr,request:StartRequest)->Result<Value>{
    let now=auth::now();check_rate(&START_ATTEMPTS,ip,START_RATE_LIMIT,now)?;
    if request.v!=1{bail!("invalid-sync-enrollment-dto")}
    let name=request.name.trim();if !sync_tokens::valid_name(name){bail!("invalid-sync-token-name")}
    if !(1..=365).contains(&request.ttl_days){bail!("invalid-sync-token-ttl")}
    let challenge=URL_SAFE_NO_PAD.decode(request.secret_challenge.as_bytes()).map_err(|_|anyhow!("invalid-sync-enrollment-secret"))?;if challenge.len()!=32{bail!("invalid-sync-enrollment-secret")}
    let expires=now+ENROLLMENT_TTL;let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)?;prune(&tx,now)?;
    let count:i64=tx.query_row("SELECT count(*) FROM sync_device_enrollments",[],|row|row.get(0))?;if count>=CAPACITY{bail!("sync-enrollment-busy")}
    let mut created=None;for _ in 0..8{let id=security::random_token(18);let code=new_code();let hash=code_hash(config,&code);let inserted=tx.execute("INSERT INTO sync_device_enrollments(id,secret_challenge,user_code_hash,device_name,ttl_days,state,created,expires) VALUES(?,?,?,?,?,'pending',?,?) ON CONFLICT DO NOTHING",params![id,challenge,hash.as_slice(),name,request.ttl_days,now,expires])?;if inserted==1{created=Some((id,code));break}}
    let(id,code)=created.context("sync-enrollment-random-collision")?;tx.commit()?;Ok(json!({"v":1,"id":id,"user_code":display_code(&code),"verification_uri":"/","verification_uri_complete":format!("/?sync_enroll={}",display_code(&code)),"expires_in":ENROLLMENT_TTL,"interval":POLL_INTERVAL}))
}

pub fn browser_status(config:&Config,user:&SessionUser,rate_key:String,raw_code:&str)->Result<Value>{
    if user.guest||user.restricted||user.must_change_password||user.state!="active"{bail!("sync-enrollment-forbidden")}
    let now=auth::now();check_rate(&APPROVAL_ATTEMPTS,rate_key,APPROVAL_RATE_LIMIT,now)?;let code=normalize_code(raw_code)?;let hash=code_hash(config,&code);let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)?;prune(&tx,now)?;
    let row=tx.query_row("SELECT device_name,ttl_days,state,created,expires FROM sync_device_enrollments WHERE user_code_hash=?",params![hash.as_slice()],|row|Ok((row.get::<_,String>(0)?,row.get::<_,i64>(1)?,row.get::<_,String>(2)?,row.get::<_,i64>(3)?,row.get::<_,i64>(4)?))).optional()?.context("sync-enrollment-not-found")?;tx.commit()?;
    Ok(json!({"v":1,"user_code":display_code(&code),"name":row.0,"ttl_days":row.1,"state":row.2,"created":row.3,"expires":row.4}))
}

fn decide(config:&Config,user:&SessionUser,rate_key:String,request:CodeRequest,approve:bool)->Result<Value>{
    if user.guest||user.restricted||user.must_change_password||user.state!="active"{bail!("sync-enrollment-forbidden")}
    if request.v!=1{bail!("invalid-sync-enrollment-dto")};let now=auth::now();check_rate(&APPROVAL_ATTEMPTS,rate_key,APPROVAL_RATE_LIMIT,now)?;let code=normalize_code(&request.user_code)?;let hash=code_hash(config,&code);let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)?;prune(&tx,now)?;
    let row=tx.query_row("SELECT id,device_name,state FROM sync_device_enrollments WHERE user_code_hash=?",params![hash.as_slice()],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?))).optional()?.context("sync-enrollment-not-found")?;if row.2!="pending"{bail!("sync-enrollment-not-pending")}
    let state=if approve{"approved"}else{"denied"};let changed=tx.execute("UPDATE sync_device_enrollments SET state=?,owner_id=?,session_epoch=?,approved=? WHERE id=? AND state='pending'",params![state,user.id,user.session_epoch,now,row.0])?;if changed!=1{bail!("sync-enrollment-not-pending")}
    tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)",params![user.id,if approve{"sync.enrollment.approve"}else{"sync.enrollment.deny"},"",json!({"enrollment_hint":id_hint(&row.0),"device_name":row.1}).to_string(),now])?;tx.commit()?;Ok(json!({"v":1,"user_code":display_code(&code),"state":state,"approved":approve}))
}

pub fn approve(config:&Config,user:&SessionUser,rate_key:String,request:CodeRequest)->Result<Value>{decide(config,user,rate_key,request,true)}
pub fn deny(config:&Config,user:&SessionUser,rate_key:String,request:CodeRequest)->Result<Value>{decide(config,user,rate_key,request,false)}

fn verify_secret(stored:&[u8],secret:&str)->Result<()>{if !valid_secret(secret)||stored.len()!=32||!bool::from(stored.ct_eq(secret_challenge(secret).as_slice())){bail!("sync-enrollment-invalid")}Ok(())}

pub fn poll(config:&Config,ip:IpAddr,request:PollRequest)->Result<(u16,Value)>{
    if request.v!=1||!valid_id(&request.id){bail!("sync-enrollment-invalid")};let now=auth::now();check_rate(&POLL_ATTEMPTS,ip,POLL_RATE_LIMIT,now)?;let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)?;prune(&tx,now)?;
    let row=tx.query_row("SELECT secret_challenge,device_name,ttl_days,state,owner_id,session_epoch,last_poll,token_ciphertext,token_nonce,issued_token_id,expires FROM sync_device_enrollments WHERE id=?",params![request.id],|row|Ok((row.get::<_,Vec<u8>>(0)?,row.get::<_,String>(1)?,row.get::<_,i64>(2)?,row.get::<_,String>(3)?,row.get::<_,Option<String>>(4)?,row.get::<_,Option<i64>>(5)?,row.get::<_,i64>(6)?,row.get::<_,Option<Vec<u8>>>(7)?,row.get::<_,Option<Vec<u8>>>(8)?,row.get::<_,Option<String>>(9)?,row.get::<_,i64>(10)?))).optional()?.context("sync-enrollment-invalid")?;
    verify_secret(&row.0,&request.client_secret)?;if row.10<=now{bail!("sync-enrollment-expired")};if row.6>0&&now<row.6+POLL_INTERVAL{bail!("sync-enrollment-slow-down")};tx.execute("UPDATE sync_device_enrollments SET last_poll=? WHERE id=?",params![now,request.id])?;
    match row.3.as_str(){
        "pending"=>{tx.commit()?;Ok((202,json!({"v":1,"status":"pending","interval":POLL_INTERVAL,"expires_in":row.10-now})))}
        "denied"=>{tx.execute("DELETE FROM sync_device_enrollments WHERE id=?",params![request.id])?;tx.commit()?;Ok((403,json!({"v":1,"status":"denied"})))}
        "approved"=>{let owner=row.4.context("sync-enrollment-invalid")?;let epoch=row.5.context("sync-enrollment-invalid")?;let issued=sync_tokens::issue_in_transaction(config,&tx,&owner,epoch,&row.1,row.2,now,true)?;let key=delivery_key(&request.client_secret);let(ciphertext,nonce)=security::aes_gcm_encrypt(&key,&delivery_aad(&request.id),issued.token.as_bytes())?;tx.execute("UPDATE sync_device_enrollments SET state='delivered',token_ciphertext=?,token_nonce=?,issued_token_id=?,delivered=? WHERE id=? AND state='approved'",params![ciphertext,nonce.as_slice(),issued.id,now,request.id])?;tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'sync.enrollment.deliver','',?,?)",params![owner,json!({"enrollment_hint":id_hint(&request.id),"token_id":issued.id,"device_name":row.1,"expires":issued.expires}).to_string(),now])?;tx.commit()?;Ok((200,json!({"v":1,"status":"authorized","token":issued.token,"token_id":issued.id,"expires":issued.expires,"name":issued.name})))}
        "delivered"=>{let ciphertext=row.7.context("sync-enrollment-invalid")?;let nonce=row.8.context("sync-enrollment-invalid")?;let token=security::aes_gcm_decrypt(&delivery_key(&request.client_secret),&nonce,&delivery_aad(&request.id),&ciphertext)?;let token=String::from_utf8(token)?;tx.commit()?;Ok((200,json!({"v":1,"status":"authorized","token":token,"token_id":row.9,"name":row.1})))}
        _=>bail!("sync-enrollment-invalid")
    }
}

pub fn acknowledge(config:&Config,ip:IpAddr,request:PollRequest)->Result<Value>{
    if request.v!=1||!valid_id(&request.id){bail!("sync-enrollment-invalid")};let now=auth::now();check_rate(&POLL_ATTEMPTS,ip,POLL_RATE_LIMIT,now)?;let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)?;prune(&tx,now)?;let row=tx.query_row("SELECT secret_challenge,owner_id,issued_token_id,state FROM sync_device_enrollments WHERE id=?",params![request.id],|row|Ok((row.get::<_,Vec<u8>>(0)?,row.get::<_,Option<String>>(1)?,row.get::<_,Option<String>>(2)?,row.get::<_,String>(3)?))).optional()?.context("sync-enrollment-invalid")?;verify_secret(&row.0,&request.client_secret)?;let owner=row.1.context("sync-enrollment-invalid")?;let token_id=row.2.context("sync-enrollment-invalid")?;if row.3=="acknowledged"{let active:i64=tx.query_row("SELECT count(*) FROM sync_tokens WHERE id=? AND owner_id=? AND revoked=0 AND expires>?",params![token_id,owner,now],|row|row.get(0))?;if active!=1{bail!("sync-enrollment-invalid")};tx.commit()?;return Ok(json!({"v":1,"acknowledged":true}))}if row.3!="delivered"{bail!("sync-enrollment-invalid")};let activated=tx.execute("UPDATE sync_tokens SET revoked=0 WHERE id=? AND owner_id=? AND revoked=1 AND expires>?",params![token_id,owner,now])?;if activated!=1{bail!("sync-enrollment-invalid")};let changed=tx.execute("UPDATE sync_device_enrollments SET state='acknowledged',token_ciphertext=NULL,token_nonce=NULL WHERE id=? AND state='delivered'",params![request.id])?;if changed!=1{bail!("sync-enrollment-invalid")};tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'sync.enrollment.acknowledge','',?,?)",params![owner,json!({"enrollment_hint":id_hint(&request.id),"token_id":token_id}).to_string(),now])?;tx.commit()?;Ok(json!({"v":1,"acknowledged":true}))
}

#[cfg(test)]
mod tests{
    use super::*;use std::{fs,net::{IpAddr,Ipv4Addr}};
    fn setup()->(tempfile::TempDir,Config,SessionUser){let temp=tempfile::tempdir().unwrap();let root=temp.path().join("data");fs::create_dir(&root).unwrap();let mut config=Config::test(&root);config.default_quota_user=1024*1024;db::initialize(&config).unwrap();let conn=db::open(&config.db).unwrap();conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,guest,created) VALUES('pair-user','pair','user','x',1000,'active',0,7,0,1)",[]).unwrap();let user=SessionUser{id:"pair-user".into(),username:"pair".into(),role:"user".into(),state:"active".into(),quota_bytes:1000,must_change_password:false,session_epoch:7,guest:false,created:1,password_changed:1,privacy_mode:false,csrf:"x".into(),sid:"s".into(),restricted:false,device_id:String::new(),display_name:String::new(),email:String::new(),timezone:String::new(),locale:String::new()};(temp,config,user)}
    fn request(secret:&str)->StartRequest{StartRequest{v:1,name:"Workstation".into(),ttl_days:30,secret_challenge:URL_SAFE_NO_PAD.encode(secret_challenge(secret))}}
    #[test]fn enrollment_is_code_hashed_approved_delivered_replayable_until_ack_and_secret_bound(){let(_temp,config,user)=setup();let ip=IpAddr::V4(Ipv4Addr::new(198,51,100,20));START_ATTEMPTS.lock().unwrap().remove(&ip);POLL_ATTEMPTS.lock().unwrap().remove(&ip);let secret="client-secret-with-more-than-forty-three-characters-0001";let started=start(&config,ip,request(secret)).unwrap();let id=started["id"].as_str().unwrap();let code=started["user_code"].as_str().unwrap();let conn=db::open(&config.db).unwrap();let(raw_code_count,challenge_len):(i64,i64)=conn.query_row("SELECT count(*) FILTER(WHERE instr(hex(user_code_hash),?)>0),length(secret_challenge) FROM sync_device_enrollments",params![normalize_code(code).unwrap()],|row|Ok((row.get(0)?,row.get(1)?))).unwrap();assert_eq!(raw_code_count,0);assert_eq!(challenge_len,32);drop(conn);assert_eq!(poll(&config,ip,PollRequest{v:1,id:id.into(),client_secret:secret.into()}).unwrap().0,202);approve(&config,&user,"pair-user".into(),CodeRequest{v:1,user_code:code.into()}).unwrap();db::open(&config.db).unwrap().execute("UPDATE sync_device_enrollments SET last_poll=0 WHERE id=?",params![id]).unwrap();let first=poll(&config,ip,PollRequest{v:1,id:id.into(),client_secret:secret.into()}).unwrap();assert_eq!(first.0,200);let token=first.1["token"].as_str().unwrap().to_owned();assert!(token.starts_with("st1."));let conn=db::open(&config.db).unwrap();let ciphertext:String=conn.query_row("SELECT hex(token_ciphertext) FROM sync_device_enrollments",[],|row|row.get(0)).unwrap();assert!(!ciphertext.to_ascii_lowercase().contains(&hex::encode(token.as_bytes())));assert_eq!(conn.query_row("SELECT revoked FROM sync_tokens WHERE owner_id='pair-user'",[],|row|row.get::<_,i64>(0)).unwrap(),1);conn.execute("UPDATE sync_device_enrollments SET last_poll=0 WHERE id=?",params![id]).unwrap();drop(conn);let repeat=poll(&config,ip,PollRequest{v:1,id:id.into(),client_secret:secret.into()}).unwrap();assert_eq!(repeat.1["token"],token);acknowledge(&config,ip,PollRequest{v:1,id:id.into(),client_secret:secret.into()}).unwrap();acknowledge(&config,ip,PollRequest{v:1,id:id.into(),client_secret:secret.into()}).unwrap();let conn=db::open(&config.db).unwrap();assert_eq!(conn.query_row("SELECT count(*) FROM sync_device_enrollments WHERE state='acknowledged' AND token_ciphertext IS NULL AND token_nonce IS NULL",[],|row|row.get::<_,i64>(0)).unwrap(),1);assert_eq!(conn.query_row("SELECT count(*) FROM sync_tokens WHERE owner_id='pair-user' AND revoked=0",[],|row|row.get::<_,i64>(0)).unwrap(),1)}
    #[test]fn wrong_secret_and_session_epoch_change_fail_closed(){let(_temp,config,user)=setup();let ip=IpAddr::V4(Ipv4Addr::new(198,51,100,21));START_ATTEMPTS.lock().unwrap().remove(&ip);let secret="client-secret-with-more-than-forty-three-characters-0002";let started=start(&config,ip,request(secret)).unwrap();let id=started["id"].as_str().unwrap();let code=started["user_code"].as_str().unwrap();assert!(poll(&config,ip,PollRequest{v:1,id:id.into(),client_secret:"wrong-client-secret-with-more-than-forty-three-000".into()}).is_err());approve(&config,&user,"pair-user-epoch".into(),CodeRequest{v:1,user_code:code.into()}).unwrap();let conn=db::open(&config.db).unwrap();conn.execute("UPDATE users SET session_epoch=8 WHERE id='pair-user'",[]).unwrap();drop(conn);assert!(poll(&config,ip,PollRequest{v:1,id:id.into(),client_secret:secret.into()}).unwrap_err().to_string().contains("forbidden"))}
}
