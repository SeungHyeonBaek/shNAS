use crate::{auth::{self,SessionUser},config::Config,content_identity,db,files,paths,perf,security};
use anyhow::{bail,Context,Result};
use hmac::{Hmac,Mac};
use rusqlite::{params,OptionalExtension};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{fs::{self,File},io::Read,os::unix::fs::PermissionsExt,path::{Path,PathBuf},process::{Command,Stdio}};

const MEDIA_SUFFIXES:[&str;14]=["jpg","jpeg","png","webp","heic","heif","dng","mp4","mov","m4v","3gp","3gpp","webm","mkv"];
fn enabled(config:&Config)->Result<bool>{let conn=db::open(&config.db)?;Ok(conn.query_row("SELECT enabled FROM feature_flags WHERE name='media'",[],|r|r.get::<_,i64>(0)).optional()?.unwrap_or(0)!=0)}
pub fn require(config:&Config)->Result<()> {if enabled(config)?{Ok(())}else{bail!("feature-disabled")}}
fn suffix(path:&Path)->String{path.extension().and_then(|v|v.to_str()).unwrap_or("").to_ascii_lowercase()}
pub fn kind(path:&Path)->Result<&'static str>{
    let meta=fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink()||!meta.is_file()||meta.len()>std::env::var("NAS_MEDIA_MAX_BYTES").ok().and_then(|v|v.parse().ok()).unwrap_or(2*1024*1024*1024u64){bail!("invalid-media")}
    let ext=suffix(path);if !MEDIA_SUFFIXES.contains(&ext.as_str()){bail!("unsupported-media")}
    let mut f=File::open(path)?;let mut sample=vec![0u8;4096.min(meta.len() as usize)];f.read_exact(&mut sample)?;
    let valid=match ext.as_str(){
        "jpg"|"jpeg"=>sample.starts_with(&[0xff,0xd8,0xff]),
        "png"=>sample.starts_with(b"\x89PNG\r\n\x1a\n"),
        "webp"=>sample.starts_with(b"RIFF")&&sample.get(8..12)==Some(b"WEBP"),
        "heic"|"heif"|"mp4"|"mov"|"m4v"|"3gp"|"3gpp"=>sample.len()>=12&&sample.get(4..8)==Some(b"ftyp"),
        "webm"|"mkv"=>sample.starts_with(&[0x1a,0x45,0xdf,0xa3]),
        "dng"=>sample.starts_with(&[0x49,0x49,0x2a,0x00])||sample.starts_with(&[0x4d,0x4d,0x00,0x2a]),
        _=>false,
    };
    if !valid{bail!("invalid-media")}
    if matches!(ext.as_str(),"jpg"|"jpeg"|"png"|"webp")&&(sample.windows(4).any(|w|w==b"PK\x03\x04")||String::from_utf8_lossy(&sample).to_lowercase().contains("<html")){bail!("polyglot-media")}
    Ok(if matches!(ext.as_str(),"mp4"|"mov"|"m4v"|"3gp"|"3gpp"|"webm"|"mkv"){"video"}else{"photo"})
}
fn valid_sha256(value:&str)->bool{value.len()==64&&value.bytes().all(|b|b.is_ascii_hexdigit())}
pub fn index(config:&Config,user:&SessionUser,scope:&str,root:&Path,source:&Path)->Result<(String,String)>{index_with_metadata(config,user,scope,root,source,None,None,"")}
pub fn index_with_metadata(config:&Config,user:&SessionUser,scope:&str,root:&Path,source:&Path,expected_sha256:Option<&str>,captured_at:Option<i64>,mime:&str)->Result<(String,String)>{
    require(config)?;let media_kind=kind(source)?.to_owned();let relative=files::rel(source,root)?;let id=hex::encode(Sha256::digest(format!("{}\0{}\0{}",user.id,scope,relative).as_bytes()));let now=auth::now();let meta=source.metadata()?;let modified=meta.modified()?.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as i64;let identity=content_identity::get_or_hash(config,&content_identity::namespace(&user.id,scope),&relative,source)?;let(size,digest)=(identity.size,identity.sha256);
    if let Some(expected)=expected_sha256{if !valid_sha256(expected)||!digest.eq_ignore_ascii_case(expected){bail!("media-hash-mismatch")}}
    let captured=captured_at.filter(|v|*v>0&&*v<=now+86_400);if captured_at.is_some()&&captured.is_none(){bail!("invalid-media-captured-at")}
    let mime=mime.trim();if mime.len()>128||mime.chars().any(char::is_control){bail!("invalid-media-mime")}
    let conn=db::open(&config.db)?;conn.execute("INSERT INTO media_assets(id,owner_id,scope,path,kind,size,modified,created,content_sha256,captured_at,mime) VALUES(?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(owner_id,scope,path) DO UPDATE SET kind=excluded.kind,size=excluded.size,modified=excluded.modified,content_sha256=excluded.content_sha256,captured_at=COALESCE(excluded.captured_at,media_assets.captured_at),mime=CASE WHEN excluded.mime<>'' THEN excluded.mime ELSE media_assets.mime END",params![id,user.id,scope,relative,media_kind,size as i64,modified,now,digest,captured,mime])?;Ok((id,media_kind))
}
pub fn duplicate(config:&Config,user:&SessionUser,scope:&str,digest:&str,size:u64)->Result<Option<String>>{
    require(config)?;if !valid_sha256(digest){bail!("invalid-media-sha256")};let root=auth::scope_root(config,user,scope)?;let conn=db::open(&config.db)?;let candidates={let mut statement=conn.prepare("SELECT id,path FROM media_assets WHERE owner_id=? AND scope=? AND content_sha256=? AND size=? ORDER BY created,id")?;statement.query_map(params![user.id,scope,digest.to_ascii_lowercase(),i64::try_from(size).unwrap_or(i64::MAX)],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?};
    for(id,path)in candidates{let source=match paths::safe_path(&root,&path){Ok(v)=>v,Err(_)=>{conn.execute("DELETE FROM media_assets WHERE id=? AND owner_id=?",params![id,user.id])?;continue}};let good=(||->Result<bool>{let meta=fs::symlink_metadata(&source)?;if meta.file_type().is_symlink()||!meta.is_file()||meta.len()!=size{return Ok(false)};let identity=content_identity::get_or_hash(config,&content_identity::namespace(&user.id,scope),&path,&source)?;Ok(identity.size==size&&identity.sha256.eq_ignore_ascii_case(digest))})();match good{Ok(true)=>return Ok(Some(path)),_=>{conn.execute("DELETE FROM media_assets WHERE id=? AND owner_id=?",params![id,user.id])?;}}
    }Ok(None)
}
fn permanent_index_error(error:&anyhow::Error,attempts:i64)->bool{
    let message=error.to_string();
    attempts>=8||message.contains("No such file")||message.contains("not-found")||
        message.contains("invalid-path")||message.contains("path-outside-root")||
        message.contains("unsupported-media")||message.contains("invalid-media")||
        message.contains("user-not-found")||message.contains("forbidden")||
        message.contains("Permission denied")
}
pub fn process_index_outbox(config:&Config,limit:i64)->Result<usize>{
    let now=auth::now();let conn=db::open(&config.db)?;conn.execute("UPDATE media_index_outbox SET state='queued',retry_at=? WHERE state='running' AND updated<=?",params![now,now-60])?;
    let rows={let mut s=conn.prepare("SELECT upload_id,owner_id,scope,path,attempts,content_sha256,captured_at,mime FROM media_index_outbox WHERE state='queued' AND (retry_at<=? OR attempts>=8) ORDER BY created,upload_id LIMIT ?")?;s.query_map(params![now,limit],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,i64>(4)?,r.get::<_,Option<String>>(5)?,r.get::<_,Option<i64>>(6)?,r.get::<_,String>(7)?)))?.filter_map(Result::ok).collect::<Vec<_>>()};drop(conn);
    let mut processed=0;for(upload,owner,scope,path,attempts,digest,captured,mime)in rows{
        let conn=db::open(&config.db)?;if conn.execute("UPDATE media_index_outbox SET state='running',attempts=attempts+1,updated=? WHERE upload_id=? AND state='queued' AND (retry_at<=? OR attempts>=8)",params![now,upload,now])?==0{continue}drop(conn);
        let result=(||->Result<()>{let user=load_user(config,&owner)?;let root=auth::scope_root(config,&user,&scope)?;let source=paths::safe_path(&root,&path)?;index_with_metadata(config,&user,&scope,&root,&source,digest.as_deref(),captured,&mime)?;Ok(())})();
        let conn=db::open(&config.db)?;match result{Ok(_)=>{conn.execute("DELETE FROM media_index_outbox WHERE upload_id=? AND state='running'",params![upload])?;},Err(e)=>{if permanent_index_error(&e,attempts){
            conn.execute("DELETE FROM media_index_outbox WHERE upload_id=? AND state='running'",params![upload])?;conn.execute("DELETE FROM media_assets WHERE owner_id=? AND scope=? AND path=?",params![owner,scope,path])?;
        }else{let delay=std::cmp::min(3600,30*(1i64<<((attempts.min(7)+1) as u32)));conn.execute("UPDATE media_index_outbox SET state='queued',retry_at=?,last_error=?,updated=? WHERE upload_id=? AND state='running'",params![now+delay,e.to_string().chars().take(512).collect::<String>(),now,upload])?;}}}
        processed+=1
    }Ok(processed)
}
fn load_user(config:&Config,id:&str)->Result<SessionUser>{let conn=db::open(&config.db)?;conn.query_row("SELECT id,username,role,state,quota_bytes,must_change_password,session_epoch,guest,created,password_changed,privacy_mode,display_name,email,timezone,locale FROM users WHERE id=?",params![id],|r|Ok(SessionUser{id:r.get(0)?,username:r.get(1)?,role:r.get(2)?,state:r.get(3)?,quota_bytes:r.get(4)?,must_change_password:r.get::<_,i64>(5)?!=0,session_epoch:r.get(6)?,guest:r.get::<_,i64>(7)?!=0,created:r.get(8)?,password_changed:r.get(9)?,privacy_mode:r.get::<_,i64>(10)?!=0,display_name:r.get(11)?,email:r.get(12)?,timezone:r.get(13)?,locale:r.get(14)?,csrf:String::new(),sid:String::new(),restricted:false,device_id:String::new()})).map_err(Into::into)}
pub fn gallery(config:&Config,user:&SessionUser,scope:&str,limit:i64,cursor:&str)->Result<(Vec<Value>,Option<String>)>{
    require(config)?;auth::scope_root(config,user,scope)?;let conn=db::open(&config.db)?;
    let row_json=|r:&rusqlite::Row<'_>|->rusqlite::Result<Value>{Ok(json!({"id":r.get::<_,String>(0)?,"path":r.get::<_,String>(1)?,"kind":r.get::<_,String>(2)?,"size":r.get::<_,i64>(3)?,"modified":r.get::<_,i64>(4)?,"created":r.get::<_,i64>(5)?,"sha256":r.get::<_,Option<String>>(6)?,"captured_at":r.get::<_,Option<i64>>(7)?,"mime":r.get::<_,String>(8)?}))};
    let rows=if cursor.is_empty(){let mut s=conn.prepare("SELECT id,path,kind,size,modified,created,content_sha256,captured_at,mime FROM media_assets WHERE owner_id=? AND scope=? ORDER BY COALESCE(captured_at,created) DESC,id DESC LIMIT ?")?;s.query_map(params![user.id,scope,limit+1],row_json)?.collect::<rusqlite::Result<Vec<_>>>()?}else{let pivot=conn.query_row("SELECT COALESCE(captured_at,created),id FROM media_assets WHERE id=? AND owner_id=? AND scope=?",params![cursor,user.id,scope],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).optional()?.context("invalid-cursor")?;let mut s=conn.prepare("SELECT id,path,kind,size,modified,created,content_sha256,captured_at,mime FROM media_assets WHERE owner_id=? AND scope=? AND (COALESCE(captured_at,created)<? OR (COALESCE(captured_at,created)=? AND id<?)) ORDER BY COALESCE(captured_at,created) DESC,id DESC LIMIT ?")?;s.query_map(params![user.id,scope,pivot.0,pivot.0,pivot.1,limit+1],row_json)?.collect::<rusqlite::Result<Vec<_>>>()?};
    let more=rows.len() as i64>limit;let mut rows=rows.into_iter().take(limit as usize).collect::<Vec<_>>();for row in &mut rows{let id=row["id"].as_str().unwrap_or("");row["url"]=json!(format!("/api/v2/media/assets/{id}"));}let next=if more{rows.last().and_then(|r|r["id"].as_str()).map(ToOwned::to_owned)}else{None};Ok((rows,next))
}
pub fn asset(config:&Config,user:&SessionUser,id:&str)->Result<(PathBuf,String)>{require(config)?;let conn=db::open(&config.db)?;let(scope,path)=conn.query_row("SELECT scope,path FROM media_assets WHERE id=? AND owner_id=?",params![id,user.id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?.context("not-found")?;let root=auth::scope_root(config,user,&scope)?;Ok((paths::safe_path(&root,&path)?,Path::new(&path).file_name().and_then(|v|v.to_str()).unwrap_or("media").to_owned()))}
pub fn artifact_root(config:&Config)->Result<PathBuf>{let configured=std::env::var("NAS_MEDIA_ARTIFACT_ROOT").ok().map(PathBuf::from).unwrap_or_else(||config.root.join(".media-artifacts"));if configured!=config.root.join(".media-artifacts"){bail!("media-artifact-root-invalid")};fs::create_dir_all(&configured)?;Ok(configured)}
pub fn artifact_path(config:&Config,user:&SessionUser,scope:&str,id:&str)->Result<PathBuf>{if id.len()<20||id.len()>128||!id.chars().all(|c|c.is_ascii_alphanumeric()||c=='_'||c=='-'){bail!("invalid-media-artifact")};let root=artifact_root(config)?;let ns=if scope=="shared"{root.join("shared")}else if let Some(team)=scope.strip_prefix("team:"){root.join("teams").join(team)}else if scope=="home"{root.join("homes").join(&user.id)}else{bail!("invalid-media-artifact")};let d=ns.join("derivatives");fs::create_dir_all(&d)?;Ok(d.join(format!("{id}.jpg")))}
pub fn migrate_legacy_jobs(config:&Config)->Result<usize>{
    let now=auth::now();let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;let changed=tx.execute("INSERT OR IGNORE INTO core_jobs(id,kind,dedupe_key,submitter_id,payload,result,state,owner,lease_expires,lease_fence,attempts,max_attempts,retry_at,last_error,created,updated) SELECT id,'media.derivative',id,submitter_id,payload,result,CASE WHEN state='running' AND lease_expires<=? AND attempts<max_attempts THEN 'queued' ELSE state END,CASE WHEN state='running' AND lease_expires>? THEN owner ELSE NULL END,CASE WHEN state='running' AND lease_expires>? THEN lease_expires ELSE 0 END,lease_fence,attempts,max_attempts,retry_at,last_error,created,updated FROM worker_jobs WHERE worker='media'",params![now,now,now])?;tx.commit()?;Ok(changed)
}
fn media_job(config:&Config,user:&SessionUser,id:&str)->Result<(String,String,Option<String>)>{
    let conn=db::open_readonly(&config.db)?;if let Some(row)=conn.query_row("SELECT state,payload,result FROM core_jobs WHERE id=? AND kind='media.derivative' AND submitter_id=?",params![id,user.id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?))).optional()?{return Ok(row)}drop(conn);let conn=db::open_readonly(&config.db)?;conn.query_row("SELECT state,payload,result FROM worker_jobs WHERE id=? AND worker='media' AND submitter_id=?",params![id,user.id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?))).optional()?.context("not-found")
}
pub fn queue_derivative(config:&Config,user:&SessionUser,scope:&str,root:&Path,path:&str,preset:&str)->Result<String>{require(config)?;if !matches!(preset,"thumbnail"|"preview"){bail!("invalid-media-job")};let source=paths::safe_path(root,path)?;kind(&source)?;let identity=content_identity::get_or_hash(config,&content_identity::namespace(&user.id,scope),path,&source)?;let(size,digest)=(identity.size,identity.sha256);let data=format!("{}\0{}\0{}\0{}\0{}\0{}",user.id,scope,path,preset,size,digest);let mut mac=<Hmac<Sha256> as Mac>::new_from_slice(&config.secret).unwrap();mac.update(data.as_bytes());let id=hex::encode(mac.finalize().into_bytes());let artifact=artifact_path(config,user,scope,&id)?;let rel_source=source.strip_prefix(&config.root)?.to_string_lossy().replace('\\',"/");let rel_artifact=artifact.strip_prefix(artifact_root(config)?)?.to_string_lossy().replace('\\',"/");let payload=json!({"v":1,"submitter_id":user.id,"scope":scope,"source":rel_source,"derivative_id":id,"artifact":rel_artifact,"preset":preset,"source_bytes":size,"source_sha256":digest});let payload_text=serde_json::to_string(&payload)?;let now=auth::now();let conn=db::open(&config.db)?;let existing=conn.query_row("SELECT payload,state FROM core_jobs WHERE id=? AND kind='media.derivative' AND submitter_id=?",params![id,user.id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;if let Some((old,state))=existing{if old!=payload_text{bail!("media-delivery-conflict")};if state=="failed"{conn.execute("UPDATE core_jobs SET state='queued',owner=NULL,lease_expires=0,lease_fence=lease_fence+1,attempts=0,retry_at=0,result=NULL,last_error=NULL,updated=? WHERE id=? AND kind='media.derivative' AND state='failed'",params![now,id])?;}}else{conn.execute("INSERT INTO core_jobs(id,kind,dedupe_key,submitter_id,payload,result,state,owner,lease_expires,lease_fence,attempts,max_attempts,retry_at,last_error,created,updated) VALUES(?,'media.derivative',?,?,?,NULL,'queued',NULL,0,0,0,5,0,NULL,?,?)",params![id,id,user.id,payload_text,now,now])?;perf::job_enqueued();}Ok(id)}
pub fn derivative(config:&Config,user:&SessionUser,id:&str)->Result<Value>{require(config)?;let(state,payload,result)=media_job(config,user,id)?;let payload:Value=serde_json::from_str(&payload)?;if payload.get("v").and_then(Value::as_i64)!=Some(1)||payload.get("submitter_id").and_then(Value::as_str)!=Some(&user.id)||payload.get("derivative_id").and_then(Value::as_str)!=Some(id){bail!("media-result-unavailable")};if state=="succeeded"{let result:Value=serde_json::from_str(result.as_deref().unwrap_or("{}"))?;if result!=json!({"state":"succeeded","derivative_id":id}){bail!("media-result-unavailable")};Ok(json!({"v":1,"state":"succeeded","derivative_id":id,"artifact_url":format!("/api/v2/media/derivatives/{id}/artifact")}))}else if state=="failed"{let result:Value=serde_json::from_str(result.as_deref().unwrap_or("{}"))?;if result==json!({"state":"failed","error":"media-derivative-failed"}){Ok(json!({"v":1,"state":"failed","error":"media-derivative-failed"}))}else{bail!("media-result-unavailable")}}else{Ok(json!({"v":1,"state":state,"derivative_id":id}))}}
pub fn derivative_artifact(config:&Config,user:&SessionUser,id:&str)->Result<PathBuf>{let status=derivative(config,user,id)?;if status["state"]!="succeeded"{bail!("media-not-ready")};let(_,payload,_)=media_job(config,user,id)?;let p:Value=serde_json::from_str(&payload)?;let scope=p["scope"].as_str().context("media-result-unavailable")?;let expected=artifact_path(config,user,scope,id)?;let rel=expected.strip_prefix(artifact_root(config)?)?.to_string_lossy().replace('\\',"/");if p["artifact"].as_str()!=Some(&rel)||!expected.is_file()||expected.symlink_metadata()?.file_type().is_symlink(){bail!("media-result-unavailable")};Ok(expected)}
pub fn build_thumbnail(source:&Path,target:&Path,edge:u32)->Result<()> {
    let ext=suffix(source);
    let staged=target.with_file_name(format!(".thumb-{}.jpg",security::random_token(8)));
    let decoded_heif=if matches!(ext.as_str(),"heic"|"heif"){
        let decoded=target.with_file_name(format!(".heif-{}.jpg",security::random_token(8)));
        let heif_tool=std::env::var("NAS_MEDIA_HEIF_TOOL").ok().filter(|v|!v.is_empty()).unwrap_or_else(||"heif-convert".into());
        perf::process_spawn();let status=Command::new(&heif_tool)
            .args(["--quiet","-q","90"])
            .arg(source).arg(&decoded)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        if !status.is_ok_and(|s|s.success())||!decoded.metadata().ok().is_some_and(|m|m.is_file()&&m.len()>0){
            let _=fs::remove_file(&decoded);let _=fs::remove_file(&staged);bail!("thumbnail-failed")
        }
        Some(decoded)
    }else{None};
    let input=decoded_heif.as_deref().unwrap_or(source);
    let video=decoded_heif.is_none()&&matches!(ext.as_str(),"mp4"|"mov"|"m4v"|"3gp"|"3gpp"|"webm"|"mkv");
    let scale=format!("scale='min({edge},iw)':-2:flags=bilinear");
    let mut attempts=Vec::new();
    if video{attempts.push(vec!["-ss".to_owned(),"1".to_owned(),"-i".to_owned(),input.to_string_lossy().to_string()]);}
    attempts.push(vec!["-i".to_owned(),input.to_string_lossy().to_string()]);
    let tool=std::env::var("NAS_MEDIA_TOOL").ok().filter(|v|!v.is_empty()).unwrap_or_else(||"ffmpeg".into());
    let mut success=false;
    for inputs in attempts{
        perf::process_spawn();let mut cmd=Command::new(&tool);cmd.args(["-hide_banner","-loglevel","error","-nostdin","-y"]);cmd.args(inputs);cmd.args(["-vf",&scale,"-frames:v","1","-q:v","5","-an",staged.to_str().unwrap_or("")]);
        let status=cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        if status.is_ok_and(|s|s.success())&&staged.metadata().ok().is_some_and(|m|m.is_file()&&m.len()>0){success=true;break}
    }
    if let Some(decoded)=decoded_heif{let _=fs::remove_file(decoded);}
    if !success{let _=fs::remove_file(&staged);bail!("thumbnail-failed")}
    fs::set_permissions(&staged,fs::Permissions::from_mode(0o640))?;fs::rename(&staged,target)?;Ok(())
}
pub fn run_derivative_payload(config:&Config,payload:&Value)->Result<String>{let required=["v","submitter_id","scope","source","derivative_id","artifact","preset","source_bytes","source_sha256"];if payload.get("v").and_then(Value::as_i64)!=Some(1)||required.iter().any(|k|payload.get(k).is_none()){bail!("invalid-media-job")};let owner=payload["submitter_id"].as_str().context("invalid-media-job")?;let scope=payload["scope"].as_str().context("invalid-media-job")?;let id=payload["derivative_id"].as_str().context("invalid-media-job")?;let user=load_user(config,owner)?;let source=paths::safe_path(&config.root,payload["source"].as_str().unwrap_or(""))?;let root=auth::scope_root(config,&user,scope)?;if source!=root&&!source.starts_with(&root){bail!("media-source-outside-scope")};let relative=files::rel(&source,&root)?;let identity=content_identity::get_or_hash(config,&content_identity::namespace(&user.id,scope),&relative,&source)?;let(size,digest)=(identity.size,identity.sha256);if payload["source_bytes"].as_u64()!=Some(size)||payload["source_sha256"].as_str()!=Some(&digest){bail!("media-source-changed")};let target=artifact_path(config,&user,scope,id)?;let expected=target.strip_prefix(artifact_root(config)?)?.to_string_lossy().replace('\\',"/");if payload["artifact"].as_str()!=Some(&expected){bail!("media-artifact-not-canonical")};build_thumbnail(&source,&target,320)?;Ok(id.to_owned())}
