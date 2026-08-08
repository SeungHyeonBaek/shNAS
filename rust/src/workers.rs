use crate::{auth,backup,config::Config,db,maintenance,media,paths,snapshots};
use anyhow::{bail,Context,Result};
use rusqlite::{params,Connection,OptionalExtension};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,HashMap,HashSet},fs::{self,File,OpenOptions},io::{Read,Seek,Write},os::fd::AsRawFd,os::unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt},path::{Path,PathBuf},time::Duration};
use tokio::time::sleep;
use walkdir::WalkDir;

fn worker_owner(prefix:&str)->String{std::env::var("NAS_WORKER_ID").ok().filter(|v|!v.is_empty()).unwrap_or_else(||format!("{prefix}-{}",std::process::id()))}
fn poll()->u64{std::env::var("NAS_WORKER_POLL").ok().and_then(|v|v.parse().ok()).unwrap_or(30).clamp(1,300)}
fn recover(conn:&Connection,now:i64)->Result<usize>{let terminal=serde_json::to_string(&json!({"version":1,"state":"failed","error":"archive-operation-failed"}))?;Ok(conn.execute("UPDATE worker_jobs SET state=CASE WHEN attempts>=max_attempts THEN 'failed' ELSE 'queued' END,owner=NULL,lease_expires=0,retry_at=CASE WHEN attempts>=max_attempts THEN 0 ELSE retry_at END,result=CASE WHEN worker='archive_dedup' AND attempts>=max_attempts THEN ? ELSE result END,updated=? WHERE state='running' AND lease_expires<=?",params![terminal,now,now])?)}
fn claim(conn:&mut Connection,worker:&str,id:&str,owner:&str,ttl:i64)->Result<Option<i64>>{let now=auth::now();let tx=conn.transaction()?;let row=tx.query_row("SELECT state,lease_expires,attempts,max_attempts,lease_fence,retry_at FROM worker_jobs WHERE id=? AND worker=?",params![id,worker],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,r.get::<_,i64>(5)?))).optional()?;let Some(row)=row else{tx.commit()?;return Ok(None)};if !matches!(row.0.as_str(),"queued"|"running")||row.5>now||row.2>=row.3||(row.0=="running"&&row.1>now){tx.commit()?;return Ok(None)}let fence=row.4+1;let changed=tx.execute("UPDATE worker_jobs SET state='running',owner=?,lease_expires=?,lease_fence=?,attempts=attempts+1,updated=? WHERE id=? AND worker=? AND lease_fence=?",params![owner,now+ttl,fence,now,id,worker,row.4])?;tx.commit()?;Ok((changed==1).then_some(fence))}
fn heartbeat(conn:&Connection,id:&str,owner:&str,fence:i64,ttl:i64)->Result<bool>{let now=auth::now();Ok(conn.execute("UPDATE worker_jobs SET lease_expires=?,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![now+ttl,now,id,owner,fence,now])?==1)}
fn terminal(conn:&Connection,id:&str,worker:&str,owner:&str,fence:i64,state:&str,result:Option<&Value>)->Result<bool>{let now=auth::now();let text=result.map(serde_json::to_string).transpose()?;Ok(conn.execute("UPDATE worker_jobs SET state=?,result=?,owner=NULL,lease_expires=0,retry_at=0,last_error=NULL,updated=? WHERE id=? AND worker=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![state,text,now,id,worker,owner,fence,now])?==1)}
fn fail(conn:&Connection,id:&str,worker:&str,owner:&str,fence:i64,error:&str,archive:bool)->Result<String>{let now=auth::now();let row=conn.query_row("SELECT attempts,max_attempts FROM worker_jobs WHERE id=? AND worker=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![id,worker,owner,fence,now],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional()?;let Some((attempts,max_attempts))=row else{return Ok("lost".into())};let exhausted=attempts>=max_attempts;let state=if exhausted{"failed"}else{"queued"};let delay=std::cmp::min(3600,30*(1i64<<((attempts-1).max(0) as u32)));let result=if archive&&exhausted{Some(serde_json::to_string(&json!({"version":1,"state":"failed","error":"archive-operation-failed"}))?)}else{None};let safe=if worker=="media"{"media-derivative-failed"}else if worker=="archive_dedup"{"archive-operation-failed"}else{"worker-operation-failed"};let changed=conn.execute("UPDATE worker_jobs SET state=?,result=?,owner=NULL,lease_expires=0,retry_at=?,last_error=?,updated=? WHERE id=? AND worker=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![state,result,if exhausted{0}else{now+delay},safe,now,id,worker,owner,fence,now])?;if changed==0{Ok("lost".into())}else{let _=error;Ok(state.into())}}

async fn notification_once(config:&Config,owner:&str)->Result<Option<String>>{let now=auth::now();let mut conn=db::open(&config.db)?;conn.execute("UPDATE notification_events SET state=CASE WHEN attempts>=max_attempts THEN 'failed' ELSE 'queued' END,owner=NULL,lease_expires=0,retry_at=0,last_error=CASE WHEN attempts>=max_attempts THEN 'notification-delivery-failed' ELSE last_error END,updated=? WHERE state='running' AND lease_expires<=?",params![now,now])?;let tx=conn.transaction()?;let row=tx.query_row("SELECT e.id,e.kind,e.payload,e.lease_fence,e.attempts,e.max_attempts,c.destination_env FROM notification_events e JOIN notification_config c ON c.user_id=e.owner_id WHERE e.state='queued' AND e.retry_at<=? AND e.attempts<e.max_attempts AND c.enabled=1 ORDER BY e.created,e.delivery_key LIMIT 1",params![now],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,r.get::<_,i64>(5)?,r.get::<_,String>(6)?))).optional()?;let Some(row)=row else{tx.commit()?;return Ok(None)};let fence=row.3+1;if tx.execute("UPDATE notification_events SET state='running',owner=?,lease_expires=?,lease_fence=?,attempts=attempts+1,updated=? WHERE id=? AND state='queued' AND lease_fence=?",params![owner,now+60,fence,now,row.0,row.3])?!=1{tx.rollback()?;return Ok(None)}tx.commit()?;let parsed:Value=serde_json::from_str(&row.2)?;let body=parsed.get("payload").and_then(Value::as_object).context("invalid-notification-event")?;let text=body.get("text").and_then(Value::as_str).map(ToOwned::to_owned).unwrap_or_else(||format!("{}: {}",row.1,serde_json::to_string(body).unwrap_or_default()));let destination=std::env::var(&row.6).ok().filter(|v|v.starts_with("https://"));let delivered=if let Some(url)=destination{reqwest::Client::builder().timeout(Duration::from_secs(10)).build()?.post(url).json(&json!({"text":text})).send().await.map(|r|r.status().is_success()).unwrap_or(false)}else{false};let conn=db::open(&config.db)?;let current=auth::now();if delivered{let changed=conn.execute("UPDATE notification_events SET state='sent',owner=NULL,lease_expires=0,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![current,row.0,owner,fence,current])?;return Ok(Some(if changed==1{"sent"}else{"lost"}.into()))}let current_row=conn.query_row("SELECT attempts,max_attempts FROM notification_events WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![row.0,owner,fence,current],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional()?;let Some((attempts,max_attempts))=current_row else{return Ok(Some("lost".into()))};let exhausted=attempts>=max_attempts;let state=if exhausted{"failed"}else{"queued"};let delay=if exhausted{0}else{std::cmp::min(3600,30*(1i64<<((attempts-1).max(0) as u32)))};conn.execute("UPDATE notification_events SET state=?,owner=NULL,lease_expires=0,retry_at=?,last_error='notification-delivery-failed',updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![state,if exhausted{0}else{current+delay},current,row.0,owner,fence,current])?;Ok(Some(state.into()))}

fn media_once(config:&Config,owner:&str)->Result<Option<String>>{let mut conn=db::open(&config.db)?;recover(&conn,auth::now())?;let row=conn.query_row("SELECT id,payload FROM worker_jobs WHERE worker='media' AND state='queued' AND retry_at<=? AND attempts<max_attempts ORDER BY created,id LIMIT 1",params![auth::now()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;let Some((id,payload_text))=row else{return Ok(None)};let Some(fence)=claim(&mut conn,"media",&id,owner,3600)? else{return Ok(None)};let payload:Value=serde_json::from_str(&payload_text)?;let result=media::run_derivative_payload(config,&payload);let conn=db::open(&config.db)?;match result{Ok(derivative)=>{if !heartbeat(&conn,&id,owner,fence,3600)?{return Ok(Some("lost".into()))};let value=json!({"state":"succeeded","derivative_id":derivative});Ok(Some(if terminal(&conn,&id,"media",owner,fence,"succeeded",Some(&value))?{"succeeded"}else{"lost"}.into()))},Err(e)=>{let state=fail(&conn,&id,"media",owner,fence,&e.to_string(),false)?;if state=="failed"{let value=json!({"state":"failed","error":"media-derivative-failed"});let _=conn.execute("UPDATE worker_jobs SET result=? WHERE id=? AND worker='media' AND state='failed'",params![serde_json::to_string(&value)?,id]);}Ok(Some(state))}}}

fn safe_relative(raw:&str)->Result<PathBuf>{let p=Path::new(raw);if raw.is_empty()||p.is_absolute()||p.components().any(|c|matches!(c,std::path::Component::ParentDir|std::path::Component::RootDir|std::path::Component::Prefix(_))){bail!("unsafe-archive-path")};Ok(p.to_path_buf())}
fn archive_root(config:&Config,payload:&Value)->Result<PathBuf>{if payload.get("version").and_then(Value::as_i64)!=Some(1){bail!("invalid-archive-dedup-job")};let submitter=payload.get("submitter_id").and_then(Value::as_str).context("invalid-archive-dedup-job")?;let scope=payload.get("scope").and_then(Value::as_str).context("invalid-archive-dedup-job")?;let expected=if scope=="shared"{"shared".to_owned()}else if scope=="home"{format!("homes/{submitter}")}else{bail!("archive-root-principal-mismatch")};if payload.get("root").and_then(Value::as_str)!=Some(&expected){bail!("archive-root-principal-mismatch")};let root=config.root.join(expected);let meta=fs::symlink_metadata(&root)?;if meta.file_type().is_symlink()||!meta.is_dir(){bail!("unsafe-archive-path")};Ok(root)}
fn sha_path(path:&Path)->Result<(u64,String)>{if path.is_file(){let mut f=File::open(path)?;let mut h=Sha256::new();let mut total=0u64;let mut buf=vec![0u8;1024*1024];loop{let n=f.read(&mut buf)?;if n==0{break}total+=n as u64;h.update(&buf[..n])}return Ok((total,hex::encode(h.finalize())))}let mut h=Sha256::new();let mut total=0u64;let mut rows=WalkDir::new(path).follow_links(false).into_iter().filter_map(Result::ok).filter(|e|e.file_type().is_file()).collect::<Vec<_>>();rows.sort_by_key(|e|e.path().to_path_buf());for e in rows{if e.path().symlink_metadata()?.file_type().is_symlink(){bail!("unsafe-file")};let rel=e.path().strip_prefix(path)?.to_string_lossy();h.update(rel.as_bytes());h.update([0]);let(data_size,digest)=sha_path(e.path())?;total+=data_size;h.update(hex::decode(&digest)?)}Ok((total,hex::encode(h.finalize())))}
fn artifact(path:&Path,root:&Path)->Result<Value>{let(bytes,sha)=sha_path(path)?;Ok(json!({"path":path.strip_prefix(root)?.to_string_lossy().replace('\\',"/"),"bytes":bytes,"sha256":sha}))}
fn archive_create(root:&Path,payload:&Value)->Result<Value>{let source=root.join(safe_relative(payload.get("source").and_then(Value::as_str).context("invalid-archive-dedup-job")?)?);let dest_rel=safe_relative(payload.get("destination").and_then(Value::as_str).context("invalid-archive-dedup-job")?)?;let dest=root.join(&dest_rel);if dest.exists(){bail!("destination-exists")};if source.symlink_metadata()?.file_type().is_symlink()||!source.is_dir(){bail!("unsafe-file")};if let Some(parent)=dest.parent(){fs::create_dir_all(parent)?}let format=payload.get("format").and_then(Value::as_str).unwrap_or("");let tmp=dest.with_file_name(format!(".{}.{}.tmp",dest.file_name().unwrap_or_default().to_string_lossy(),crate::security::random_token(8)));match format{"zip"=>{if dest.extension().and_then(|v|v.to_str())!=Some("zip"){bail!("archive-format-mismatch")};let file=OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;let mut zip=zip::ZipWriter::new(file);let opts=zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).unix_permissions(0o640);let mut entries=WalkDir::new(&source).min_depth(1).follow_links(false).into_iter().collect::<Result<Vec<_>,_>>()?;entries.sort_by_key(|e|e.path().to_path_buf());for e in entries{if e.file_type().is_symlink(){let _=fs::remove_file(&tmp);bail!("unsafe-file")};let rel=e.path().strip_prefix(&source)?.to_string_lossy().replace('\\',"/");if e.file_type().is_dir(){zip.add_directory(format!("{rel}/"),opts)?}else if e.file_type().is_file(){zip.start_file(rel,opts)?;let mut f=File::open(e.path())?;std::io::copy(&mut f,&mut zip)?;}}let mut f=zip.finish()?;f.sync_all()?},"tar"=>{if dest.extension().and_then(|v|v.to_str())!=Some("tar"){bail!("archive-format-mismatch")};let file=OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;let mut tar=tar::Builder::new(file);for e in WalkDir::new(&source).min_depth(1).follow_links(false).into_iter(){let e=e?;if e.file_type().is_symlink(){let _=fs::remove_file(&tmp);bail!("unsafe-file")};let rel=e.path().strip_prefix(&source)?;if e.file_type().is_file(){tar.append_path_with_name(e.path(),rel)?}else if e.file_type().is_dir(){tar.append_dir(rel,e.path())?}}tar.finish()?;tar.into_inner()?.sync_all()?},_=>bail!("invalid-archive-format")};fs::rename(&tmp,&dest)?;Ok(artifact(&dest,root)?)}
fn sanitize_archive_path(path:&Path)->Result<PathBuf>{if path.as_os_str().is_empty()||path.is_absolute()||path.components().any(|c|matches!(c,std::path::Component::ParentDir|std::path::Component::RootDir|std::path::Component::Prefix(_))){bail!("unsafe-archive-path")};Ok(path.to_path_buf())}
fn archive_extract(root:&Path,payload:&Value)->Result<Value>{let source=root.join(safe_relative(payload.get("source").and_then(Value::as_str).context("invalid-archive-dedup-job")?)?);if source.symlink_metadata()?.file_type().is_symlink()||!source.is_file(){bail!("unsafe-archive-path")};let dest=root.join(safe_relative(payload.get("destination").and_then(Value::as_str).context("invalid-archive-dedup-job")?)?);if dest.exists(){bail!("destination-exists")};let max_entries=payload.get("max_entries").and_then(Value::as_u64).unwrap_or(10_000).min(10_000);let max_bytes=payload.get("max_bytes").and_then(Value::as_u64).unwrap_or(1024*1024*1024).min(1024*1024*1024);let stage=dest.with_file_name(format!(".extract-{}",crate::security::random_token(8)));fs::create_dir(&stage)?;let mut count=0u64;let mut bytes=0u64;let lower=source.to_string_lossy().to_ascii_lowercase();let result=(||->Result<()>{if lower.ends_with(".zip"){let mut zip=zip::ZipArchive::new(File::open(&source)?)?;for i in 0..zip.len(){count+=1;if count>max_entries{bail!("archive-member-limit")};let mut entry=zip.by_index(i)?;let name=sanitize_archive_path(&entry.enclosed_name().context("unsafe-archive-path")?)?;if entry.is_dir(){fs::create_dir_all(stage.join(name))?;continue}bytes=bytes.checked_add(entry.size()).context("archive-size-limit")?;if bytes>max_bytes{bail!("archive-size-limit")};let target=stage.join(name);if let Some(parent)=target.parent(){fs::create_dir_all(parent)?}let mut out=OpenOptions::new().write(true).create_new(true).mode(0o640).open(target)?;std::io::copy(&mut entry,&mut out)?;out.sync_all()?}}else{let mut tar=tar::Archive::new(File::open(&source)?);for e in tar.entries()?{count+=1;if count>max_entries{bail!("archive-member-limit")};let mut e=e?;let name=sanitize_archive_path(&e.path()?.into_owned())?;let ty=e.header().entry_type();if ty.is_symlink()||ty.is_hard_link(){bail!("unsafe-archive-path")};let size=e.size();bytes=bytes.checked_add(size).context("archive-size-limit")?;if bytes>max_bytes{bail!("archive-size-limit")};let target=stage.join(name);if ty.is_dir(){fs::create_dir_all(&target)?}else if ty.is_file(){if let Some(parent)=target.parent(){fs::create_dir_all(parent)?}let mut out=OpenOptions::new().write(true).create_new(true).mode(0o640).open(target)?;std::io::copy(&mut e,&mut out)?;out.sync_all()?}}}Ok(())})();if let Err(e)=result{let _=fs::remove_dir_all(&stage);return Err(e)}fs::rename(&stage,&dest)?;Ok(artifact(&dest,root)?)}
fn archive_find(root:&Path)->Result<Value>{artifact(root,root)}
#[repr(C)]struct DedupeRange{src_offset:u64,src_length:u64,dest_count:u16,reserved1:u16,reserved2:u32,info:DedupeInfo}
#[repr(C)]#[derive(Copy,Clone)]struct DedupeInfo{dest_fd:i64,dest_offset:u64,bytes_deduped:u64,status:i32,reserved:u32}
fn archive_dedup(root:&Path,payload:&Value)->Result<Value>{let source=root.join(safe_relative(payload["source"].as_str().context("invalid-archive-dedup-job")?)?);let target=root.join(safe_relative(payload["destination"].as_str().context("invalid-archive-dedup-job")?)?);if !payload.get("approved").and_then(Value::as_bool).unwrap_or(false){bail!("approval-required")};let offset=payload["offset"].as_u64().context("invalid-dedup-range")?;let length=payload["length"].as_u64().context("invalid-dedup-range")?;let src=OpenOptions::new().read(true).open(&source)?;let dst=OpenOptions::new().read(true).write(true).open(&target)?;let mut request=DedupeRange{src_offset:offset,src_length:length,dest_count:1,reserved1:0,reserved2:0,info:DedupeInfo{dest_fd:dst.as_raw_fd() as i64,dest_offset:offset,bytes_deduped:0,status:0,reserved:0}};let rc=unsafe{libc::ioctl(src.as_raw_fd(),0xC0189436u32 as libc::c_int,&mut request)};if rc<0{bail!("dedup-ioctl-error")};Ok(artifact(&target,root)?)}
fn archive_once(config:&Config,owner:&str)->Result<Option<String>>{if std::env::var("NAS_ARCHIVE_DEDUP_ENABLED").ok().as_deref()!=Some("1"){return Ok(None)}let mut conn=db::open(&config.db)?;recover(&conn,auth::now())?;let row=conn.query_row("SELECT id,payload FROM worker_jobs WHERE worker='archive_dedup' AND state='queued' AND retry_at<=? AND attempts<max_attempts ORDER BY created,id LIMIT 1",params![auth::now()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;let Some((id,text))=row else{return Ok(None)};let Some(fence)=claim(&mut conn,"archive_dedup",&id,owner,3600)? else{return Ok(None)};let payload:Value=serde_json::from_str(&text)?;let root=archive_root(config,&payload);let result=root.and_then(|root|match payload["operation"].as_str().unwrap_or(""){"create"=>archive_create(&root,&payload),"extract"=>archive_extract(&root,&payload),"find"=>archive_find(&root),"deduplicate"=>archive_dedup(&root,&payload),_=>bail!("invalid-archive-dedup-job")});let conn=db::open(&config.db)?;match result{Ok(artifact)=>{if !heartbeat(&conn,&id,owner,fence,3600)?{return Ok(Some("lost".into()))};let value=json!({"version":1,"state":"succeeded","artifact":artifact});Ok(Some(if terminal(&conn,&id,"archive_dedup",owner,fence,"succeeded",Some(&value))?{"succeeded"}else{"lost"}.into()))},Err(e)=>Ok(Some(fail(&conn,&id,"archive_dedup",owner,fence,&e.to_string(),true)?))}}

pub async fn run_notification()->Result<()>{let config=Config::load()?;db::ensure_current_schema(&config)?;let owner=worker_owner("notification");loop{let result=notification_once(&config,&owner).await?;if result.is_none(){sleep(Duration::from_secs(poll())).await}}}
pub async fn run_media()->Result<()>{let config=Config::load()?;db::ensure_current_schema(&config)?;let owner=worker_owner("media");loop{let mut worked=false;for _ in 0..64{if media_once(&config,&owner)?.is_none(){break}worked=true}if !worked{sleep(Duration::from_secs(poll())).await}}}
pub async fn run_archive_dedup()->Result<()>{let config=Config::load()?;db::ensure_current_schema(&config)?;let owner=worker_owner("archive");loop{if archive_once(&config,&owner)?.is_none(){sleep(Duration::from_secs(poll())).await}}}

pub fn media_worker_once_for_test(config:&Config,owner:&str)->Result<Option<String>>{media_once(config,owner)}
pub fn archive_worker_once_for_test(config:&Config,owner:&str)->Result<Option<String>>{archive_once(config,owner)}
pub async fn run_media_once()->Result<()> {let config=Config::load()?;let state=media_once(&config,&worker_owner("media-once"))?;println!("{}",serde_json::to_string(&json!({"state":state}))?);Ok(())}
pub async fn run_archive_once()->Result<()> {let config=Config::load()?;let state=archive_once(&config,&worker_owner("archive-once"))?;println!("{}",serde_json::to_string(&json!({"state":state}))?);Ok(())}
pub async fn run_notification_once()->Result<()> {let config=Config::load()?;let state=notification_once(&config,&worker_owner("notification-once")).await?;println!("{}",serde_json::to_string(&json!({"state":state}))?);Ok(())}

fn restore_work_pending(config:&Config)->Result<bool>{
    let conn=db::open(&config.db)?;
    let restore:i64=conn.query_row("SELECT count(*) FROM restore_requests WHERE state IN ('queued','running')",[],|r|r.get(0)).unwrap_or(0);
    Ok(restore>0)
}

fn maintenance_pending(config:&Config,now:i64)->Result<bool>{
    if !snapshots::due_backups(config,now)?.is_empty(){return Ok(true)}
    if restore_work_pending(config)?{return Ok(true)}
    let conn=db::open(&config.db)?;
    let queued:i64=conn.query_row("SELECT count(*) FROM worker_jobs WHERE worker='backup' AND ((state='queued' AND retry_at<=? AND attempts<max_attempts) OR (state='running' AND lease_expires<=?))",params![now,now],|r|r.get(0)).unwrap_or(0);
    Ok(queued>0)
}

fn recover_restore_requests(config:&Config,now:i64)->Result<usize>{
    let conn=db::open(&config.db)?;
    Ok(conn.execute("UPDATE restore_requests SET state='queued',owner=NULL,started=NULL,updated=? WHERE state='running'",params![now])?)
}

async fn due_backups_once(config:&Config,guard:&mut maintenance::Guard,now:i64)->Result<Vec<Value>>{
    let mut out=Vec::new();
    for due in snapshots::due_backups(config,now)?{
        let result=async {
            let(keys,active,kek)=backup::keyring_from_env()?;
            backup::create_backup(&config.root,&due.target,&keys,active,&kek,None,backup::CHUNK_BYTES,||guard.renew()).await
        }.await;
        let(state,detail)=match result{Ok(_)=>("succeeded",String::new()),Err(e)=>("failed",e.to_string())};
        snapshots::record_backup(config,&due,state,&detail,now)?;
        out.push(json!({"id":due.id,"state":state,"detail":detail}));
    }
    Ok(out)
}

async fn restore_once(config:&Config,owner:&str,guard:&mut maintenance::Guard)->Result<Option<String>>{
    let now=auth::now();let conn=db::open(&config.db)?;
    let row=conn.query_row("SELECT id,target,snapshot_id,mode,keyring_env,kek_env FROM restore_requests WHERE state='queued' ORDER BY created,id LIMIT 1",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?))).optional()?;
    let Some((id,target,snapshot,mode,keyring_ref,kek_ref))=row else{return Ok(None)};
    if conn.execute("UPDATE restore_requests SET state='running',owner=?,started=?,updated=? WHERE id=? AND state='queued'",params![owner,now,now,id])?!=1{return Ok(None)}
    drop(conn);
    let expected_keyring=std::env::var("NAS_BACKUP_KEYRING_ENV").unwrap_or_else(|_|"NAS_BACKUP_KEYRING".into());
    let expected_kek=std::env::var("NAS_BACKUP_KEK_ENV").unwrap_or_else(|_|"NAS_BACKUP_KEK".into());
    let result=async{
        if keyring_ref!=expected_keyring||kek_ref!=expected_kek{bail!("invalid-backup-secret-ref")}
        if !matches!(mode.as_str(),"restore"|"verify"){bail!("invalid-restore-request")}
        let(keys,_active,kek)=backup::keyring_from_env()?;
        backup::restore_backup(&target,&snapshot,&config.root,&keys,&kek,mode=="verify",||guard.renew()).await
    }.await;
    let finished=auth::now();let(state,detail)=match result{Ok(v)=>("succeeded",v),Err(e)=>("failed",e.to_string())};
    let conn=db::open(&config.db)?;
    conn.execute("UPDATE restore_requests SET state=?,detail=?,finished=?,updated=? WHERE id=? AND owner=?",params![state,detail.chars().take(512).collect::<String>(),finished,finished,id,owner])?;
    Ok(Some(state.into()))
}

fn backup_payload(payload:&Value)->Result<(String,String,i64,String,String,Option<String>)>{
    let obj=payload.as_object().context("invalid-backup-job")?;
    if obj.keys().any(|k|!matches!(k.as_str(),"source"|"target"|"active_key_version"|"keyring_env"|"kek_env"|"snapshot_id")){bail!("invalid-backup-job")}
    let source=obj.get("source").and_then(Value::as_str).context("invalid-backup-job")?.to_owned();
    let target=obj.get("target").and_then(Value::as_str).context("invalid-backup-job")?.to_owned();
    let version=obj.get("active_key_version").and_then(Value::as_i64).filter(|v|*v>=1).context("invalid-backup-job")?;
    let kr=obj.get("keyring_env").and_then(Value::as_str).context("invalid-backup-secret-ref")?.to_owned();
    let kek=obj.get("kek_env").and_then(Value::as_str).context("invalid-backup-secret-ref")?.to_owned();
    let snapshot=obj.get("snapshot_id").and_then(Value::as_str).map(ToOwned::to_owned);
    Ok((source,target,version,kr,kek,snapshot))
}

async fn backup_queue_once(config:&Config,owner:&str,guard:&mut maintenance::Guard)->Result<Option<String>>{
    let now=auth::now();let mut conn=db::open(&config.db)?;recover(&conn,now)?;
    let row=conn.query_row("SELECT id,payload FROM worker_jobs WHERE worker='backup' AND state='queued' AND retry_at<=? AND attempts<max_attempts ORDER BY created,id LIMIT 1",params![now],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;
    let Some((id,text))=row else{return Ok(None)};let Some(fence)=claim(&mut conn,"backup",&id,owner,3600)? else{return Ok(None)};drop(conn);
    let result=async{
        let payload:Value=serde_json::from_str(&text).map_err(|_|anyhow::anyhow!("invalid-backup-job"))?;
        let(source,target,version,keyring_ref,kek_ref,snapshot)=backup_payload(&payload)?;
        let expected_keyring=std::env::var("NAS_BACKUP_KEYRING_ENV").unwrap_or_else(|_|"NAS_BACKUP_KEYRING".into());
        let expected_kek=std::env::var("NAS_BACKUP_KEK_ENV").unwrap_or_else(|_|"NAS_BACKUP_KEK".into());
        if keyring_ref!=expected_keyring||kek_ref!=expected_kek{bail!("invalid-backup-secret-ref")}
        let(keys,_active,kek)=backup::keyring_from_env()?;let hb=db::open(&config.db)?;
        backup::create_backup(Path::new(&source),&target,&keys,version,&kek,snapshot.as_deref(),backup::CHUNK_BYTES,||{
            guard.renew()?;if !heartbeat(&hb,&id,owner,fence,3600)?{bail!("fenced-job-required")}Ok(())
        }).await
    }.await;
    let conn=db::open(&config.db)?;
    match result{Ok(_)=>Ok(Some(if terminal(&conn,&id,"backup",owner,fence,"succeeded",None)?{"succeeded"}else{"lost"}.into())),Err(e)=>Ok(Some(fail(&conn,&id,"backup",owner,fence,&e.to_string(),false)?))}
}

async fn maintenance_once(config:&Config,owner:&str)->Result<bool>{
    let now=auth::now();let _=snapshots::run_due(config,now);if !maintenance_pending(config,now)?{return Ok(false)}
    let mut guard=maintenance::Guard::acquire(&config.root,owner)?;
    let result=async{
        if restore_work_pending(config)?{let _=backup::recover_restore(&config.root,||guard.renew())?;recover_restore_requests(config,now)?;}
        let _=due_backups_once(config,&mut guard,now).await?;let _=restore_once(config,owner,&mut guard).await?;let _=backup_queue_once(config,owner,&mut guard).await?;guard.renew()?;
        Ok::<(),anyhow::Error>(())
    }.await;
    let release=guard.release();result?;release?;Ok(true)
}

pub async fn run_maintenance(_args:Vec<String>)->Result<()>{
    let config=Config::load()?;db::ensure_current_schema(&config)?;let owner=worker_owner("maintenance");
    loop{if !maintenance_once(&config,&owner).await?{sleep(Duration::from_secs(poll())).await}}
}

pub async fn run_maintenance_once_test()->Result<()>{
    if std::env::var("NAS_BACKUP_TEST_MODE").as_deref()!=Ok("1"){bail!("backup-test-mode-required")}
    let config=Config::load()?;let owner="maintenance-test";let now=auth::now();let _=snapshots::run_due(&config,now);
    if !maintenance_pending(&config,now)?{println!("idle");return Ok(())}
    let mut guard=maintenance::Guard::test(&config.root,owner)?;
    let result=async{
        if restore_work_pending(&config)?{let _=backup::recover_restore(&config.root,||guard.renew())?;recover_restore_requests(&config,now)?;}
        let scheduled=due_backups_once(&config,&mut guard,now).await?;
        let restored=restore_once(&config,owner,&mut guard).await?;
        let queued=backup_queue_once(&config,owner,&mut guard).await?;
        guard.renew()?;
        println!("{}",serde_json::to_string(&json!({"scheduled":scheduled,"restore":restored,"queue":queued}))?);
        Ok::<(),anyhow::Error>(())
    }.await;
    let release=guard.release();result?;release?;Ok(())
}
