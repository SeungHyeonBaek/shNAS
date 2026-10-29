use crate::sync_client;
use anyhow::{anyhow,bail,Context,Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD,Engine as _};
use keyring::Entry;
use reqwest::{Client,StatusCode};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{env,path::PathBuf,time::{Duration,Instant}};
use url::Url;
use uuid::Uuid;

const SERVICE:&str="shnas-sync";

#[derive(Clone,Debug,PartialEq,Eq)]
enum Action{Pair,Unpair}

#[derive(Clone,Debug)]
struct Args{action:Action,server:String,local:PathBuf,name:String,ttl_days:i64,scope:String,remote_path:String,insecure:bool,no_browser:bool}

fn option_value(args:&[String],index:&mut usize,raw:&str,name:&str)->Result<Option<String>>{if raw==name{*index+=1;return args.get(*index).cloned().map(Some).ok_or_else(||anyhow!("argument {name}: expected one argument"))}Ok(raw.strip_prefix(&format!("{name}=")).map(ToOwned::to_owned))}

fn default_name()->String{for key in ["COMPUTERNAME","HOSTNAME"]{if let Ok(value)=env::var(key){let value=value.trim();if !value.is_empty()&&!value.chars().any(char::is_control){return value.chars().take(64).collect()}}}"shNAS desktop".into()}

fn parse(args:Vec<String>)->Result<Args>{
    let Some(command)=args.first()else{bail!("pairing command missing")};let action=match command.as_str(){"pair"=>Action::Pair,"unpair"=>Action::Unpair,_=>bail!("invalid pairing command")};let mut parsed=Args{action,server:env::var("SHNAS_SERVER").unwrap_or_default(),local:PathBuf::new(),name:default_name(),ttl_days:90,scope:"home".into(),remote_path:String::new(),insecure:false,no_browser:false};let mut index=1;
    while index<args.len(){let raw=&args[index];if let Some(value)=option_value(&args,&mut index,raw,"--server")?{parsed.server=value}else if let Some(value)=option_value(&args,&mut index,raw,"--local")?{parsed.local=value.into()}else if let Some(value)=option_value(&args,&mut index,raw,"--name")?{parsed.name=value}else if let Some(value)=option_value(&args,&mut index,raw,"--ttl-days")?{parsed.ttl_days=value.parse().map_err(|_|anyhow!("invalid --ttl-days"))?}else if let Some(value)=option_value(&args,&mut index,raw,"--scope")?{parsed.scope=value}else if let Some(value)=option_value(&args,&mut index,raw,"--remote-path")?{parsed.remote_path=value}else{match raw.as_str(){"--insecure"=>parsed.insecure=true,"--no-browser"=>parsed.no_browser=true,"-h"|"--help"=>{print_help();return Err(anyhow!("help-requested"))},_=>bail!("unrecognized argument: {raw}")}}index+=1}
    if parsed.server.is_empty(){bail!("--server or SHNAS_SERVER is required")};if parsed.local.as_os_str().is_empty(){bail!("--local is required")};if !valid_scope(&parsed.scope){bail!("--scope must be home, shared, or team:<id>")};if parsed.name.trim().is_empty()||parsed.name.chars().count()>64||parsed.name.chars().any(char::is_control){bail!("invalid --name")};if !(1..=365).contains(&parsed.ttl_days){bail!("--ttl-days must be between 1 and 365")};Ok(parsed)
}

pub fn print_help(){println!("Securely pair the official shNAS desktop sync client");println!("usage: shnas-sync pair --server URL --local FOLDER [--name DEVICE] [--ttl-days DAYS] [--scope home|shared|team:ID]");println!("       shnas-sync unpair --server URL --local FOLDER");println!("pairing opens the shNAS browser approval page and stores the scoped token in the OS credential vault");}

fn secure_server(raw:&str,insecure:bool)->Result<Url>{let mut raw=raw.trim_end_matches('/').to_owned();raw.push('/');let url=Url::parse(&raw).context("invalid shNAS server URL")?;if url.username()!=""||url.password().is_some()||url.query().is_some()||url.fragment().is_some(){bail!("invalid shNAS server URL")};let host=url.host_str().context("invalid shNAS server URL")?;if url.scheme()=="https"{return Ok(url)};let loopback=host.eq_ignore_ascii_case("localhost")||host.parse::<std::net::IpAddr>().is_ok_and(|ip|ip.is_loopback());if insecure&&url.scheme()=="http"&&loopback{return Ok(url)}bail!("pairing requires HTTPS; --insecure permits HTTP only on loopback")}

fn client(args:&Args)->Result<Client>{let _=secure_server(&args.server,args.insecure)?;Ok(Client::builder().danger_accept_invalid_certs(args.insecure).redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(20)).user_agent(concat!("shNAS-Sync/",env!("CARGO_PKG_VERSION"))).build()?)}

fn endpoint(base:&Url,path:&str)->Result<Url>{let value=base.join(path)?;if value.scheme()!=base.scheme()||value.host_str()!=base.host_str()||value.port_or_known_default()!=base.port_or_known_default(){bail!("cross-origin pairing endpoint rejected")}Ok(value)}

async fn response_json(response:reqwest::Response)->Result<(StatusCode,Value)>{let status=response.status();let bytes=response.bytes().await?;if bytes.len()>64*1024{bail!("pairing response too large")};let value:Value=serde_json::from_slice(&bytes).context("invalid pairing response")?;Ok((status,value))}

fn api_message(value:&Value)->String{value.pointer("/error/code").and_then(Value::as_str).or_else(||value.get("error").and_then(Value::as_str)).or_else(||value.get("code").and_then(Value::as_str)).unwrap_or("pairing failed").to_owned()}
fn entry(account:&str)->Result<Entry>{Entry::new(SERVICE,account).map_err(|error|anyhow!("OS credential vault unavailable: {error}"))}
fn credential_exists(account:&str)->Result<bool>{match entry(account)?.get_password(){Ok(_)=>Ok(true),Err(keyring::Error::NoEntry)=>Ok(false),Err(error)=>Err(anyhow!("cannot read OS credential vault: {error}"))}}
fn valid_scope(scope:&str)->bool{matches!(scope,"home"|"shared")||scope.strip_prefix("team:").is_some_and(|id|(1..=64).contains(&id.len())&&id.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-')))}
fn validate_token(token:&str)->Result<i64>{
    let mut parts=token.split('.');let version=match parts.next(){Some("st1")=>1,Some("st2")=>2,_=>bail!("invalid paired credential")};
    let valid=|value:&str,min,max| (min..=max).contains(&value.len())&&value.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'));
    if parts.next().is_none_or(|value|!valid(value,20,64))||parts.next().is_none_or(|value|!valid(value,40,64))||parts.next().is_some(){bail!("invalid paired credential")};Ok(version)
}
fn validate_enrollment_response(value:&Value,version:i64,scope:&str)->Result<()>{
    if value["v"].as_i64()!=Some(version)||(version==2&&value["scope"].as_str()!=Some(scope))||(version==1&&value.get("scope").is_some_and(|v|v.as_str()!=Some("home"))){bail!("pairing response scope does not match the requested namespace")};Ok(())
}

pub fn load_for_sync(args:&[String])->Result<Option<String>>{let Some(target)=sync_client::credential_target_from_args(args.to_vec())?else{return Ok(None)};let Ok(entry)=Entry::new(SERVICE,&target.account)else{return Ok(None)};match entry.get_password(){Ok(token)=>{validate_token(&token)?;Ok(Some(token))},Err(keyring::Error::NoEntry)=>Ok(None),Err(error)=>Err(anyhow!("cannot read OS credential vault: {error}"))}}

async fn pair(args:Args)->Result<()>{
    let base=secure_server(&args.server,args.insecure)?;let target=sync_client::credential_target(&args.local,base.as_str(),&args.scope,&args.remote_path)?;let account=target.account.clone();if tokio::task::spawn_blocking(move||credential_exists(&account)).await??{bail!("this sync folder is already paired; run unpair first")};let client=client(&args)?;let secret=format!("{}{}",Uuid::new_v4(),Uuid::new_v4());let challenge=URL_SAFE_NO_PAD.encode(Sha256::digest(secret.as_bytes()));let version=if args.scope=="home"{1}else{2};let mut start_body=json!({"v":version,"name":args.name.trim(),"ttl_days":args.ttl_days,"secret_challenge":challenge});if version==2{start_body["scope"]=json!(args.scope)};let start=client.post(endpoint(&base,"api/v2/sync/enroll/start")?).json(&start_body).send().await?;let(status,value)=response_json(start).await?;if status!=StatusCode::CREATED{bail!("{}",api_message(&value))};validate_enrollment_response(&value,version,&args.scope)?;let id=value["id"].as_str().filter(|value|(20..=64).contains(&value.len())).context("invalid pairing response")?.to_owned();let code=value["user_code"].as_str().filter(|value|value.len()==9).context("invalid pairing response")?;let complete=value["verification_uri_complete"].as_str().context("invalid pairing response")?;let approval=endpoint(&base,complete.trim_start_matches('/'))?;println!("Approve this device in shNAS: {code}");println!("Namespace: {}",args.scope);println!("{}",approval.as_str());if !args.no_browser{let _=webbrowser::open(approval.as_str());}
    let deadline=Instant::now()+Duration::from_secs(value["expires_in"].as_u64().unwrap_or(600).min(600));let mut interval=Duration::from_secs(value["interval"].as_u64().unwrap_or(5).clamp(5,30));let body=json!({"v":version,"id":id,"client_secret":secret});let token=loop{if Instant::now()>=deadline{bail!("pairing expired")};tokio::time::sleep(interval).await;let response=client.post(endpoint(&base,"api/v2/sync/enroll/poll")?).json(&body).send().await?;let(status,value)=response_json(response).await?;if status==StatusCode::ACCEPTED{validate_enrollment_response(&value,version,&args.scope)?;continue}if status==StatusCode::TOO_MANY_REQUESTS{interval=(interval+Duration::from_secs(2)).min(Duration::from_secs(30));continue}if status!=StatusCode::OK{bail!("{}",api_message(&value))}validate_enrollment_response(&value,version,&args.scope)?;if value["status"]!="authorized"{bail!("invalid pairing response")};let token=value["token"].as_str().context("invalid pairing response")?.to_owned();if validate_token(&token)?!=version{bail!("pairing credential version mismatch")};break token};
    let account=target.account.clone();let stored=token.clone();tokio::task::spawn_blocking(move||entry(&account)?.set_password(&stored).map_err(|error|anyhow!("cannot store credential in OS vault: {error}"))).await??;
    let mut acknowledged=false;for attempt in 0..3{let response=client.post(endpoint(&base,"api/v2/sync/enroll/ack")?).json(&body).send().await;if let Ok(response)=response{if let Ok((status,value))=response_json(response).await{if status.is_success()&&value["acknowledged"]==true&&validate_enrollment_response(&value,version,&args.scope).is_ok(){acknowledged=true;break}}}tokio::time::sleep(Duration::from_secs(1u64<<attempt)).await}if !acknowledged{bail!("pairing acknowledgement could not be confirmed; credential was retained so unpair can safely resolve the ambiguous result")}
    println!("Paired {} with {} in namespace {}. The sync token is stored in the OS credential vault.",target.local_root.display(),target.server,args.scope);Ok(())
}

async fn unpair(args:Args)->Result<()>{let base=secure_server(&args.server,args.insecure)?;let target=sync_client::credential_target(&args.local,base.as_str(),&args.scope,&args.remote_path)?;let account=target.account.clone();let token=tokio::task::spawn_blocking(move||entry(&account)?.get_password().map_err(|error|anyhow!("cannot read OS credential vault: {error}"))).await??;validate_token(&token)?;let response=client(&args)?.delete(endpoint(&base,"api/v2/sync/token/self")?).bearer_auth(&token).send().await?;let(status,value)=response_json(response).await?;if !status.is_success()&&status!=StatusCode::UNAUTHORIZED{bail!("{}",api_message(&value))};let server_revoked=status.is_success();let account=target.account.clone();tokio::task::spawn_blocking(move||entry(&account)?.delete_credential().map_err(|error|anyhow!("cannot delete OS credential: {error}"))).await??;if server_revoked{println!("Unpaired {} and revoked its server token.",target.local_root.display())}else{println!("Removed the local credential for {}; the server token was already unavailable.",target.local_root.display())}Ok(())}

pub async fn run(args:Vec<String>)->Result<()>{let parsed=parse(args)?;match parsed.action{Action::Pair=>pair(parsed).await,Action::Unpair=>unpair(parsed).await}}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pairing_parser_accepts_one_explicit_scope_and_rejects_plain_http() {
        let temp=tempfile::tempdir().unwrap();
        let base=||vec!["pair".into(),"--server=https://nas.example".into(),format!("--local={}",temp.path().display())];
        let default=parse(base()).unwrap();assert_eq!(default.action,Action::Pair);assert_eq!(default.scope,"home");
        assert!(secure_server("http://nas.example",true).is_err());assert!(secure_server("http://127.0.0.1:8000",true).is_ok());
        for scope in ["shared","team:1234-abcd"] {let mut args=base();args.push(format!("--scope={scope}"));assert_eq!(parse(args).unwrap().scope,scope);}
        for scope in ["team:","team:../bad","home:other","shared/x","team:a,b"] {let mut args=base();args.push(format!("--scope={scope}"));assert!(parse(args).is_err());}
    }
    #[test]
    fn credential_and_enrollment_version_cannot_expand_namespace() {
        let token=format!("st1.{}.{}","a".repeat(24),"b".repeat(43));assert_eq!(validate_token(&token).unwrap(),1);
        assert_eq!(validate_token(&token.replacen("st1.","st2.",1)).unwrap(),2);
        assert!(validate_token(&format!("st2.{}.{}","a".repeat(24),"!".repeat(43))).is_err());
        assert!(validate_enrollment_response(&json!({"v":1}),2,"shared").is_err());
        assert!(validate_enrollment_response(&json!({"v":2,"scope":"home"}),2,"shared").is_err());
        validate_enrollment_response(&json!({"v":2,"scope":"team:abc"}),2,"team:abc").unwrap();
        validate_enrollment_response(&json!({"v":1}),1,"home").unwrap();
    }
}
