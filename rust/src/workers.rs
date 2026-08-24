use crate::{auth,backup,catalog,config::Config,db,http_clients,lifecycle,maintenance,media,paths,resource_limits,scheduler,snapshots};
use anyhow::{bail,Context,Result};
use rusqlite::{params,Connection,OptionalExtension};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,HashMap,HashSet},fs::{self,File,OpenOptions},io::{Read,Seek,Write},os::fd::AsRawFd,os::unix::fs::{DirBuilderExt,MetadataExt,OpenOptionsExt,PermissionsExt},path::{Path,PathBuf},time::Duration};
use tokio::time::{sleep,Instant};
use walkdir::WalkDir;

fn worker_owner(prefix:&str)->String{std::env::var("NAS_WORKER_ID").ok().filter(|v|!v.is_empty()).unwrap_or_else(||format!("{prefix}-{}",std::process::id()))}
fn poll()->u64{std::env::var("NAS_WORKER_POLL").ok().and_then(|v|v.parse().ok()).unwrap_or(30).clamp(1,300)}
fn recover(conn:&Connection,now:i64)->Result<usize>{let terminal=serde_json::to_string(&json!({"version":1,"state":"failed","error":"archive-operation-failed"}))?;Ok(conn.execute("UPDATE worker_jobs SET state=CASE WHEN attempts>=max_attempts THEN 'failed' ELSE 'queued' END,owner=NULL,lease_expires=0,retry_at=CASE WHEN attempts>=max_attempts THEN 0 ELSE retry_at END,result=CASE WHEN worker='archive_dedup' AND attempts>=max_attempts THEN ? ELSE result END,updated=? WHERE state='running' AND lease_expires<=?",params![terminal,now,now])?)}
fn claim(conn:&mut Connection,worker:&str,id:&str,owner:&str,ttl:i64)->Result<Option<i64>>{let now=auth::now();let tx=conn.transaction()?;let row=tx.query_row("SELECT state,lease_expires,attempts,max_attempts,lease_fence,retry_at FROM worker_jobs WHERE id=? AND worker=?",params![id,worker],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,r.get::<_,i64>(5)?))).optional()?;let Some(row)=row else{tx.commit()?;return Ok(None)};if !matches!(row.0.as_str(),"queued"|"running")||row.5>now||row.2>=row.3||(row.0=="running"&&row.1>now){tx.commit()?;return Ok(None)}let fence=row.4+1;let changed=tx.execute("UPDATE worker_jobs SET state='running',owner=?,lease_expires=?,lease_fence=?,attempts=attempts+1,updated=? WHERE id=? AND worker=? AND lease_fence=?",params![owner,now+ttl,fence,now,id,worker,row.4])?;tx.commit()?;Ok((changed==1).then_some(fence))}
fn heartbeat(conn:&Connection,id:&str,owner:&str,fence:i64,ttl:i64)->Result<bool>{let now=auth::now();Ok(conn.execute("UPDATE worker_jobs SET lease_expires=?,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![now+ttl,now,id,owner,fence,now])?==1)}
fn terminal(conn:&Connection,id:&str,worker:&str,owner:&str,fence:i64,state:&str,result:Option<&Value>)->Result<bool>{let now=auth::now();let text=result.map(serde_json::to_string).transpose()?;Ok(conn.execute("UPDATE worker_jobs SET state=?,result=?,owner=NULL,lease_expires=0,retry_at=0,last_error=NULL,updated=? WHERE id=? AND worker=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![state,text,now,id,worker,owner,fence,now])?==1)}
fn fail(conn:&Connection,id:&str,worker:&str,owner:&str,fence:i64,error:&str,archive:bool)->Result<String>{let now=auth::now();let row=conn.query_row("SELECT attempts,max_attempts FROM worker_jobs WHERE id=? AND worker=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![id,worker,owner,fence,now],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional()?;let Some((attempts,max_attempts))=row else{return Ok("lost".into())};let exhausted=attempts>=max_attempts;let state=if exhausted{"failed"}else{"queued"};let delay=std::cmp::min(3600,30*(1i64<<((attempts-1).max(0) as u32)));let result=if archive&&exhausted{Some(serde_json::to_string(&json!({"version":1,"state":"failed","error":"archive-operation-failed"}))?)}else{None};let safe=if worker=="media"{"media-derivative-failed"}else if worker=="archive_dedup"{"archive-operation-failed"}else{"worker-operation-failed"};let changed=conn.execute("UPDATE worker_jobs SET state=?,result=?,owner=NULL,lease_expires=0,retry_at=?,last_error=?,updated=? WHERE id=? AND worker=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![state,result,if exhausted{0}else{now+delay},safe,now,id,worker,owner,fence,now])?;if changed==0{Ok("lost".into())}else{let _=error;Ok(state.into())}}

async fn notification_once(config:&Config,owner:&str)->Result<Option<String>>{lifecycle::require_writable(config)?;let now=auth::now();let mut conn=db::open(&config.db)?;conn.execute("UPDATE notification_events SET state=CASE WHEN attempts>=max_attempts THEN 'failed' ELSE 'queued' END,owner=NULL,lease_expires=0,retry_at=0,last_error=CASE WHEN attempts>=max_attempts THEN 'notification-delivery-failed' ELSE last_error END,updated=? WHERE state='running' AND lease_expires<=?",params![now,now])?;let tx=conn.transaction()?;let row=tx.query_row("SELECT e.id,e.kind,e.payload,e.lease_fence,e.attempts,e.max_attempts,c.destination_env FROM notification_events e JOIN notification_config c ON c.user_id=e.owner_id WHERE e.state='queued' AND e.retry_at<=? AND e.attempts<e.max_attempts AND c.enabled=1 ORDER BY e.created,e.delivery_key LIMIT 1",params![now],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,r.get::<_,i64>(5)?,r.get::<_,String>(6)?))).optional()?;let Some(row)=row else{tx.commit()?;return Ok(None)};let fence=row.3+1;if tx.execute("UPDATE notification_events SET state='running',owner=?,lease_expires=?,lease_fence=?,attempts=attempts+1,updated=? WHERE id=? AND state='queued' AND lease_fence=?",params![owner,now+60,fence,now,row.0,row.3])?!=1{tx.rollback()?;return Ok(None)}tx.commit()?;let parsed:Value=serde_json::from_str(&row.2)?;let body=parsed.get("payload").and_then(Value::as_object).context("invalid-notification-event")?;let text=body.get("text").and_then(Value::as_str).map(ToOwned::to_owned).unwrap_or_else(||format!("{}: {}",row.1,serde_json::to_string(body).unwrap_or_default()));let destination=std::env::var(&row.6).ok().filter(|v|v.starts_with("https://"));let delivered=if let Some(url)=destination{http_clients::webhook().post(url).timeout(Duration::from_secs(10)).json(&json!({"text":text})).send().await.map(|r|r.status().is_success()).unwrap_or(false)}else{false};let conn=db::open(&config.db)?;let current=auth::now();if delivered{let changed=conn.execute("UPDATE notification_events SET state='sent',owner=NULL,lease_expires=0,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![current,row.0,owner,fence,current])?;return Ok(Some(if changed==1{"sent"}else{"lost"}.into()))}let current_row=conn.query_row("SELECT attempts,max_attempts FROM notification_events WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![row.0,owner,fence,current],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional()?;let Some((attempts,max_attempts))=current_row else{return Ok(Some("lost".into()))};let exhausted=attempts>=max_attempts;let state=if exhausted{"failed"}else{"queued"};let delay=if exhausted{0}else{std::cmp::min(3600,30*(1i64<<((attempts-1).max(0) as u32)))};conn.execute("UPDATE notification_events SET state=?,owner=NULL,lease_expires=0,retry_at=?,last_error='notification-delivery-failed',updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![state,if exhausted{0}else{current+delay},current,row.0,owner,fence,current])?;Ok(Some(state.into()))}

fn media_once(config:&Config,owner:&str)->Result<Option<String>>{lifecycle::require_writable(config)?;let mut conn=db::open(&config.db)?;recover(&conn,auth::now())?;let row=conn.query_row("SELECT id,payload FROM worker_jobs WHERE worker='media' AND state='queued' AND retry_at<=? AND attempts<max_attempts ORDER BY created,id LIMIT 1",params![auth::now()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;let Some((id,payload_text))=row else{return Ok(None)};let Some(fence)=claim(&mut conn,"media",&id,owner,3600)? else{return Ok(None)};let payload:Value=serde_json::from_str(&payload_text)?;let result=media::run_derivative_payload(config,&payload);let conn=db::open(&config.db)?;match result{Ok(derivative)=>{if !heartbeat(&conn,&id,owner,fence,3600)?{return Ok(Some("lost".into()))};let value=json!({"state":"succeeded","derivative_id":derivative});Ok(Some(if terminal(&conn,&id,"media",owner,fence,"succeeded",Some(&value))?{"succeeded"}else{"lost"}.into()))},Err(e)=>{let state=fail(&conn,&id,"media",owner,fence,&e.to_string(),false)?;if state=="failed"{let value=json!({"state":"failed","error":"media-derivative-failed"});let _=conn.execute("UPDATE worker_jobs SET result=? WHERE id=? AND worker='media' AND state='failed'",params![serde_json::to_string(&value)?,id]);}Ok(Some(state))}}}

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
fn archive_once(config:&Config,owner:&str)->Result<Option<String>>{lifecycle::require_writable(config)?;if std::env::var("NAS_ARCHIVE_DEDUP_ENABLED").ok().as_deref()!=Some("1"){return Ok(None)}let mut conn=db::open(&config.db)?;recover(&conn,auth::now())?;let row=conn.query_row("SELECT id,payload FROM worker_jobs WHERE worker='archive_dedup' AND state='queued' AND retry_at<=? AND attempts<max_attempts ORDER BY created,id LIMIT 1",params![auth::now()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;let Some((id,text))=row else{return Ok(None)};let Some(fence)=claim(&mut conn,"archive_dedup",&id,owner,3600)? else{return Ok(None)};let payload:Value=serde_json::from_str(&text)?;let root=archive_root(config,&payload);let result=root.and_then(|root|match payload["operation"].as_str().unwrap_or(""){"create"=>archive_create(&root,&payload),"extract"=>archive_extract(&root,&payload),"find"=>archive_find(&root),"deduplicate"=>archive_dedup(&root,&payload),_=>bail!("invalid-archive-dedup-job")});let conn=db::open(&config.db)?;match result{Ok(artifact)=>{if !heartbeat(&conn,&id,owner,fence,3600)?{return Ok(Some("lost".into()))};let value=json!({"version":1,"state":"succeeded","artifact":artifact});Ok(Some(if terminal(&conn,&id,"archive_dedup",owner,fence,"succeeded",Some(&value))?{"succeeded"}else{"lost"}.into()))},Err(e)=>Ok(Some(fail(&conn,&id,"archive_dedup",owner,fence,&e.to_string(),true)?))}}

pub async fn run_notification()->Result<()> {
    let config=Config::load()?;
    while lifecycle::is_read_only(&config){if lifecycle::needs_external_quiesce(&config){let _=maintenance::set_ungated_read_only(true);}sleep(Duration::from_secs(1)).await}
    db::ensure_current_schema(&config)?;
    let owner=worker_owner("notification");
    let catalog_interval=std::env::var("NAS_CATALOG_INTERVAL").ok().and_then(|v|v.parse::<u64>().ok()).unwrap_or(60).clamp(5,3600);
    let mut next_catalog=Instant::now();
    loop{
        if lifecycle::is_read_only(&config){if lifecycle::needs_external_quiesce(&config){let _=maintenance::set_ungated_read_only(true);}sleep(Duration::from_secs(1)).await;continue}
        if Instant::now()>=next_catalog{
            if let Ok(_permit)=scheduler::background_io(Duration::from_secs(1)).await{
                let cfg=config.clone();
                match tokio::task::spawn_blocking(move||catalog::reconcile_all(&cfg)).await{
                    Ok(Ok(_))=>{},Ok(Err(error))=>eprintln!("catalog-error: {error}"),Err(error)=>eprintln!("catalog-worker-join-error: {error}")
                }
            }
            next_catalog=Instant::now()+Duration::from_secs(catalog_interval);
        }
        let result=notification_once(&config,&owner).await?;
        if result.is_none(){sleep(Duration::from_secs(poll())).await}
    }
}

pub async fn run_media()->Result<()>{let config=Config::load()?;while lifecycle::is_read_only(&config){if lifecycle::needs_external_quiesce(&config){let _=maintenance::set_ungated_read_only(true);}sleep(Duration::from_secs(1)).await}db::ensure_current_schema(&config)?;let owner=worker_owner("media");loop{if lifecycle::is_read_only(&config){if lifecycle::needs_external_quiesce(&config){let _=maintenance::set_ungated_read_only(true);}sleep(Duration::from_secs(1)).await;continue}let mut worked=false;
    // Upload completion queues media_index_outbox so the gallery can become
    // usable without waiting for a full filesystem rescan.  Keep this in the
    // same worker loop as derivative jobs; previously the queue was produced
    // but never consumed in production.
    if media::process_index_outbox(&config,64)? > 0{worked=true}
    for _ in 0..64{if media_once(&config,&owner)?.is_none(){break}worked=true}
    if !worked{sleep(Duration::from_secs(poll())).await}
}}
pub async fn run_archive_dedup()->Result<()>{let config=Config::load()?;while lifecycle::is_read_only(&config){if lifecycle::needs_external_quiesce(&config){let _=maintenance::set_ungated_read_only(true);}sleep(Duration::from_secs(1)).await}db::ensure_current_schema(&config)?;let owner=worker_owner("archive");loop{if lifecycle::is_read_only(&config){if lifecycle::needs_external_quiesce(&config){let _=maintenance::set_ungated_read_only(true);}sleep(Duration::from_secs(1)).await;continue}if archive_once(&config,&owner)?.is_none(){sleep(Duration::from_secs(poll())).await}}}

pub async fn run_catalog()->Result<()> {let config=Config::load()?;while lifecycle::is_read_only(&config){sleep(Duration::from_secs(1)).await}db::ensure_current_schema(&config)?;let interval=std::env::var("NAS_CATALOG_INTERVAL").ok().and_then(|v|v.parse::<u64>().ok()).unwrap_or(60).clamp(5,3600);loop{if lifecycle::is_read_only(&config){sleep(Duration::from_secs(1)).await;continue}let cfg=config.clone();match tokio::task::spawn_blocking(move||catalog::reconcile_all(&cfg)).await{Ok(Ok(summary))=>eprintln!("catalog: {}",serde_json::to_string(&summary).unwrap_or_default()),Ok(Err(error))=>eprintln!("catalog-error: {error}"),Err(error)=>eprintln!("catalog-worker-join-error: {error}")}sleep(Duration::from_secs(interval)).await}}

pub async fn run_catalog_once()->Result<()> {let config=Config::load()?;db::ensure_current_schema(&config)?;println!("{}",serde_json::to_string(&catalog::reconcile_all(&config)?)?);Ok(())}

pub async fn run_media_once()->Result<()> {let config=Config::load()?;let state=media_once(&config,&worker_owner("media-once"))?;println!("{}",serde_json::to_string(&json!({"state":state}))?);Ok(())}
pub async fn run_archive_once()->Result<()> {let config=Config::load()?;let state=archive_once(&config,&worker_owner("archive-once"))?;println!("{}",serde_json::to_string(&json!({"state":state}))?);Ok(())}
pub async fn run_notification_once()->Result<()> {let config=Config::load()?;let state=notification_once(&config,&worker_owner("notification-once")).await?;println!("{}",serde_json::to_string(&json!({"state":state}))?);Ok(())}

fn restore_retry_seconds()->i64{std::env::var("NAS_RESTORE_RETRY_SECONDS").ok().and_then(|v|v.parse::<i64>().ok()).unwrap_or(60).clamp(10,3600)}
fn restore_work_pending(config:&Config,now:i64)->Result<bool>{
    let conn=db::open(&config.db)?;let cutoff=now-restore_retry_seconds();
    let restore:i64=conn.query_row("SELECT count(*) FROM restore_requests WHERE state='queued' OR (state='running' AND (owner IS NOT NULL OR updated<=?))",params![cutoff],|r|r.get(0)).unwrap_or(0);
    Ok(restore>0)
}

fn backup_queue_work_pending(config:&Config,now:i64)->Result<bool>{let conn=db::open(&config.db)?;let queued:i64=conn.query_row("SELECT count(*) FROM worker_jobs WHERE worker='backup' AND ((state='queued' AND retry_at<=? AND attempts<max_attempts) OR (state='running' AND lease_expires<=?))",params![now,now],|r|r.get(0)).unwrap_or(0);Ok(queued>0)}
fn maintenance_pending(config:&Config,now:i64)->Result<bool>{
    if !snapshots::due_backups(config,now)?.is_empty(){return Ok(true)}
    if !snapshots::pending_backup_prunes(config,now)?.is_empty(){return Ok(true)}
    if restore_work_pending(config,now)?{return Ok(true)}
    backup_queue_work_pending(config,now)
}

fn recover_restore_requests(config:&Config,now:i64)->Result<usize>{
    let conn=db::open(&config.db)?;let cutoff=now-restore_retry_seconds();
    Ok(conn.execute("UPDATE restore_requests SET state='queued',owner=NULL,started=NULL,updated=? WHERE state='running' AND (owner IS NOT NULL OR updated<=?)",params![now,cutoff])?)
}
fn backup_drill_work_pending(config:&Config)->Result<bool>{let conn=db::open(&config.db)?;Ok(conn.query_row("SELECT count(*) FROM backup_restore_drills WHERE state IN ('queued','running')",[],|r|r.get::<_,i64>(0)).unwrap_or(0)>0)}
#[derive(Debug)]struct DrillMetrics{files:i64,logical_bytes:i64,format_version:i64,verify_ms:i64,restore_ms:i64,rto_ms:i64}
fn elapsed_ms(start:Instant)->i64{i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX)}
fn valid_drill_component(value:&str)->bool{!value.is_empty()&&value.len()<=128&&value.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'.'|b'_'|b'-'))&&value!="."&&value!=".."}
fn create_private_drill_dir(path:&Path)->Result<()> {let mut builder=fs::DirBuilder::new();builder.mode(0o700);builder.create(path)?;fs::set_permissions(path,fs::Permissions::from_mode(0o700))?;let meta=fs::symlink_metadata(path)?;if meta.file_type().is_symlink()||!meta.is_dir()||(meta.permissions().mode()&0o077)!=0{bail!("invalid-backup-drill-root")}Ok(())}
fn cleanup_drill_parent(path:&Path)->Result<()>  {match fs::symlink_metadata(path){Ok(meta)=>{if meta.file_type().is_symlink()||!meta.is_dir(){bail!("invalid-backup-drill-root")}fs::remove_dir_all(path)?;Ok(())},Err(error)if error.kind()==std::io::ErrorKind::NotFound=>Ok(()),Err(error)=>Err(error.into())}}
async fn execute_backup_drill<F>(drill:&snapshots::BackupRestoreDrill,base:&Path,keys:&BTreeMap<i64,Vec<u8>>,kek:&[u8],mut fenced:F)->Result<DrillMetrics> where F:FnMut()->Result<()> {
    if !valid_drill_component(&drill.id){bail!("invalid-backup-drill-id")}let parent=base.join(format!("shnas-backup-drill-{}",drill.id));cleanup_drill_parent(&parent)?;create_private_drill_dir(&parent)?;let live=parent.join("live");create_private_drill_dir(&live)?;let total=Instant::now();
    let result=async{fenced()?;let target=backup::BackupTarget::new(&drill.target)?;let manifest=backup::read_repository_manifest(&target,&drill.repository_id,&drill.snapshot_id,keys).await?;snapshots::validate_backup_logical_metadata(&drill.scope,&manifest)?;let(files,logical_bytes,format_version)=backup::manifest_stats(&manifest)?;let verify_start=Instant::now();let verified=backup::restore_scoped_repository_backup(&drill.target,&drill.repository_id,&drill.scope,&drill.source_owner_id,&drill.snapshot_id,&live,keys,kek,true,||fenced()).await?;if verified!="verified"{bail!("backup-drill-verify-unexpected-state")}let verify_ms=elapsed_ms(verify_start);fenced()?;let restore_start=Instant::now();let restored=backup::restore_scoped_repository_backup(&drill.target,&drill.repository_id,&drill.scope,&drill.source_owner_id,&drill.snapshot_id,&live,keys,kek,false,||fenced()).await?;if restored!="committed"{bail!("backup-drill-restore-unexpected-state")}let finalized=backup::finalize_restore(&live,||fenced())?;if finalized!="finalized"{bail!("backup-drill-finalize-unexpected-state")}let restore_ms=elapsed_ms(restore_start);Ok::<DrillMetrics,anyhow::Error>(DrillMetrics{files,logical_bytes,format_version,verify_ms,restore_ms,rto_ms:elapsed_ms(total)})}.await;
    let cleanup=cleanup_drill_parent(&parent);match(result,cleanup){(Ok(metrics),Ok(()))=>Ok(metrics),(Err(error),_)=>Err(error),(Ok(_),Err(error))=>Err(error)}
}
async fn backup_drill_once(config:&Config,owner:&str)->Result<Option<String>>{lifecycle::require_writable(config)?;let now=auth::now();let Some(drill)=snapshots::claim_backup_restore_drill(config,owner,now)? else{return Ok(None)};let rpo=(now-drill.backup_finished).max(0);let result=async{let(keys,_active,kek)=backup::keyring_from_env()?;execute_backup_drill(&drill,&std::env::temp_dir(),&keys,&kek,||Ok(())).await}.await;let finished=auth::now();match result{Ok(metrics)=>{snapshots::finish_backup_restore_drill(config,&drill.id,owner,"succeeded","isolated-restore-ok",Some(metrics.files),Some(metrics.logical_bytes),Some(metrics.format_version),Some(rpo),Some(metrics.verify_ms),Some(metrics.restore_ms),Some(metrics.rto_ms),finished)?;Ok(Some("succeeded".into()))},Err(error)=>{snapshots::finish_backup_restore_drill(config,&drill.id,owner,"failed",&error.to_string(),None,None,None,Some(rpo),None,None,None,finished)?;Ok(Some("failed".into()))}}}

fn current_prune_protected(config:&Config,job:&snapshots::BackupPruneJob)->Result<Vec<String>>{let pins=snapshots::backup_pinned_snapshot_ids(config,&job.schedule_id)?.into_iter().collect::<std::collections::BTreeSet<_>>();let mut protected=snapshots::backup_unpruned_snapshot_ids(config,&job.schedule_id)?;protected.retain(|id|!job.stale_snapshot_ids.contains(id)||pins.contains(id));for id in pins{if !protected.contains(&id){protected.push(id)}}Ok(protected)}
async fn build_prune_plan(config:&Config,job:&snapshots::BackupPruneJob,keys:&BTreeMap<i64,Vec<u8>>)->Result<Value>{let protected=current_prune_protected(config,job)?;match backup::plan_repository_prune(&job.target,&job.repository_id,&job.stale_snapshot_ids,&protected,keys).await{Ok(plan)=>Ok(plan),Err(error)if error.to_string()=="backup-manifest-missing"&&snapshots::backup_snapshot_ids_all_failed(config,&job.schedule_id,&job.stale_snapshot_ids)?=>{for snapshot_id in &job.stale_snapshot_ids{if backup::repository_manifest_exists(&job.target,&job.repository_id,snapshot_id).await?{return Err(error)}}backup::empty_repository_prune_plan(&job.repository_id,&job.stale_snapshot_ids,&protected)},Err(error)=>Err(error)}}
async fn process_backup_prunes(config:&Config,now:i64)->Result<Vec<Value>>{
    let mut out=Vec::new();
    for mut job in snapshots::pending_backup_prunes(config,now)?{
        let pins=snapshots::backup_pinned_snapshot_ids(config,&job.schedule_id)?.into_iter().collect::<std::collections::BTreeSet<_>>();let pinned_stale=job.stale_snapshot_ids.iter().filter(|id|pins.contains(*id)).cloned().collect::<Vec<_>>();if !pinned_stale.is_empty(){snapshots::defer_backup_prune_job(config,&job.id,"snapshot-pinned-by-restore-or-drill",auth::now())?;out.push(json!({"id":job.id,"state":"pinned","snapshot_ids":pinned_stale}));continue}let(keys,_,_)=backup::keyring_from_env()?;
        if job.plan.is_none(){match build_prune_plan(config,&job,&keys).await{Ok(plan)=>{snapshots::persist_backup_prune_plan(config,&job.id,&plan,auth::now())?;job.plan=Some(plan);},Err(error)=>{let text=error.to_string();snapshots::record_backup_prune_job_error(config,&job.id,&text,auth::now())?;out.push(json!({"id":job.id,"state":"retry-plan","error":text}));continue}}}
        let execution=async{let protected=current_prune_protected(config,&job)?;let plan=job.plan.as_ref().context("backup-prune-job-not-planned")?;backup::execute_repository_prune_plan(&job.target,plan,&protected,&keys).await}.await;
        match execution{
            Ok(result)=>{let protected=current_prune_protected(config,&job)?;let changed=snapshots::complete_backup_prune(config,&job,&protected,&serde_json::to_string(&result)?,auth::now())?;out.push(json!({"id":job.id,"state":"complete","pruned_runs":changed,"result":result}));},
            Err(error)=>{let text=error.to_string();snapshots::record_backup_prune_job_error(config,&job.id,&text,auth::now())?;out.push(json!({"id":job.id,"state":"retry-execute","error":text}));}
        }
    }
    Ok(out)
}

async fn due_backups_once(config:&Config,owner:&str,now:i64)->Result<Vec<Value>>{
    let mut out=Vec::new();
    for due in snapshots::due_backups(config,now)?{
        let Some(run)=snapshots::claim_backup_run(config,&due,owner,now,3600)? else{continue};
        let mut last_heartbeat=Instant::now();let mut last_progress_write:Option<Instant>=None;let mut last_progress_phase="";
        let result=async {
            let source=snapshots::backup_scope_root(config,&run.due.source_owner_id,&run.due.scope)?;let logical_metadata=snapshots::backup_logical_metadata(config,&run.due.scope)?;let(keys,active,kek)=backup::keyring_from_env()?;
            let target=backup::BackupTarget::new(&run.due.target)?;let previous_snapshot=snapshots::backup_latest_unpruned_snapshot_id(config,&run.due.id)?;
            let previous_manifest=if let Some(previous_snapshot)=previous_snapshot{match backup::read_repository_manifest(&target,&run.due.repository_id,&previous_snapshot,&keys).await{Ok(manifest)=>Some(manifest),Err(error)if error.to_string()=="backup-manifest-missing"=>None,Err(error)=>return Err(error)}}else{None};
            backup::create_scoped_repository_incremental_backup_with_metadata_and_progress(&source,&run.due.target,&run.due.repository_id,&run.due.scope,&run.due.source_owner_id,&logical_metadata,previous_manifest.as_ref(),&keys,active,&kek,Some(&run.snapshot_id),backup::CHUNK_BYTES,||{
                if last_heartbeat.elapsed()>=Duration::from_secs(20){if !snapshots::heartbeat_backup_run(config,&run.run_id,owner,3600)?{bail!("backup-run-lease-lost")};last_heartbeat=Instant::now();}Ok(())
            },|progress|{
                let instant=Instant::now();let complete=progress.files_total==Some(progress.files_done)||progress.bytes_total==Some(progress.bytes_done);let due=last_progress_write.is_none_or(|previous|instant.duration_since(previous)>=Duration::from_secs(2));if progress.phase!=last_progress_phase||due||complete{let files_done=i64::try_from(progress.files_done)?;let files_total=progress.files_total.map(i64::try_from).transpose()?;let bytes_done=i64::try_from(progress.bytes_done)?;let bytes_total=progress.bytes_total.map(i64::try_from).transpose()?;snapshots::update_backup_run_progress(config,&run,progress.phase,files_done,files_total,bytes_done,bytes_total,auth::now())?;last_progress_write=Some(instant);last_progress_phase=progress.phase;}Ok(())
            }).await?;
            let manifest=backup::read_repository_manifest(&target,&run.due.repository_id,&run.snapshot_id,&keys).await?;let stats=backup::manifest_stats(&manifest)?;snapshots::update_backup_run_progress(config,&run,"finalizing",stats.0,Some(stats.0),stats.1,Some(stats.1),auth::now())?;let incremental=manifest.get("incremental").and_then(Value::as_object);let detail=incremental.map(|value|format!("incremental base={} reused={} hardlink_reused={} hashed={}",value.get("base_snapshot").and_then(Value::as_str).unwrap_or("none"),value.get("reused_files").and_then(Value::as_u64).unwrap_or(0),value.get("hardlink_reused_files").and_then(Value::as_u64).unwrap_or(0),value.get("hashed_files").and_then(Value::as_u64).unwrap_or(0))).unwrap_or_default();Ok::<_,anyhow::Error>((stats,detail))
        }.await;
        let finished=auth::now();let(state,detail,stats)=match result{Ok((stats,detail))=>("succeeded",detail,Some(stats)),Err(error)=>("failed",error.to_string(),None)};let(files,bytes,format)=stats.map(|value|(Some(value.0),Some(value.1),Some(value.2))).unwrap_or((None,None,None));snapshots::finish_backup_run(config,&run,state,&detail,files,bytes,format,finished)?;
        let mut retention=None;
        if state=="succeeded"{let(stale,retained)=snapshots::backup_retention_sets(config,&run.due.id)?;if !stale.is_empty(){let job=snapshots::enqueue_backup_prune_request(config,&run.due.id,&run.due.repository_id,&run.due.target,&stale,&retained,auth::now())?;retention=Some(json!({"job_id":job,"state":"queued","stale":stale.len(),"retained":retained.len()}));}}
        else{let protected=snapshots::backup_unpruned_snapshot_ids(config,&run.due.id)?;let failed_snapshot=vec![run.snapshot_id.clone()];let job=snapshots::enqueue_backup_prune_request(config,&run.due.id,&run.due.repository_id,&run.due.target,&failed_snapshot,&protected,auth::now())?;retention=Some(json!({"job_id":job,"state":"failed-run-cleanup-queued","protected":protected.len()}));}
        out.push(json!({"id":run.due.id,"run_id":run.run_id,"snapshot_id":run.snapshot_id,"state":state,"detail":detail,"retention":retention}));
    }
    Ok(out)
}

async fn reconcile_restore_logical_metadata(config:&Config,actor:Option<&str>,target_location:&str,repository:&str,scope:&str,snapshot:&str,keys:&BTreeMap<i64,Vec<u8>>)->Result<()> {let target=backup::BackupTarget::new(target_location)?;let manifest=backup::read_repository_manifest(&target,repository,snapshot,keys).await?;snapshots::reconcile_backup_logical_metadata(config,actor,scope,&manifest)}
fn restore_pending(config:&Config,id:&str,owner:&str,detail:String)->Result<Option<String>>{let conn=db::open(&config.db)?;conn.execute("UPDATE restore_requests SET state='running',detail=?,updated=?,owner=NULL WHERE id=? AND owner=?",params![detail.chars().take(512).collect::<String>(),auth::now(),id,owner])?;Ok(Some("running".into()))}
fn restore_success(config:&Config,id:&str,owner:&str,detail:&str)->Result<Option<String>>{let finished=auth::now();let conn=db::open(&config.db)?;conn.execute("UPDATE restore_requests SET state='succeeded',detail=?,finished=?,updated=?,owner=NULL,finalized=1 WHERE id=? AND owner=?",params![detail,finished,finished,id,owner])?;Ok(Some("succeeded".into()))}
fn restore_commit_visible(prior_detail:&str,recovery:&str)->bool{prior_detail.starts_with("committed")&&matches!(recovery,"completed"|"none")||prior_detail.starts_with("restore-intent")&&recovery=="completed"}

async fn restore_once(config:&Config,owner:&str,guard:&mut maintenance::Guard)->Result<Option<String>>{
    let now=auth::now();let conn=db::open(&config.db)?;
    let row=conn.query_row("SELECT id,target,snapshot_id,mode,keyring_env,kek_env,repository_id,scope,source_owner_id,detail,requested_by FROM restore_requests WHERE state='queued' AND repository_id IS NOT NULL AND scope IS NOT NULL AND source_owner_id IS NOT NULL ORDER BY created,id LIMIT 1",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?,r.get::<_,String>(8)?,r.get::<_,String>(9)?,r.get::<_,Option<String>>(10)?))).optional()?;
    let Some((id,target,snapshot,mode,keyring_ref,kek_ref,repository,scope,source_owner,prior_detail,requested_by))=row else{return Ok(None)};
    if conn.execute("UPDATE restore_requests SET state='running',owner=?,started=COALESCE(started,?),updated=? WHERE id=? AND state='queued'",params![owner,now,now,id])?!=1{return Ok(None)}
    drop(conn);
    let expected_keyring=std::env::var("NAS_BACKUP_KEYRING_ENV").unwrap_or_else(|_|"NAS_BACKUP_KEYRING".into());let expected_kek=std::env::var("NAS_BACKUP_KEK_ENV").unwrap_or_else(|_|"NAS_BACKUP_KEK".into());
    let destination=match snapshots::restore_scope_root(config,&source_owner,&scope){Ok(value)=>value,Err(error)=>{let finished=auth::now();let conn=db::open(&config.db)?;conn.execute("UPDATE restore_requests SET state='failed',detail=?,finished=?,updated=?,owner=NULL WHERE id=? AND owner=?",params![error.to_string().chars().take(512).collect::<String>(),finished,finished,id,owner])?;return Ok(Some("failed".into()))}};
    if keyring_ref!=expected_keyring||kek_ref!=expected_kek||!matches!(mode.as_str(),"restore"|"verify"){let finished=auth::now();let detail=if keyring_ref!=expected_keyring||kek_ref!=expected_kek{"invalid-backup-secret-ref"}else{"invalid-restore-request"};let conn=db::open(&config.db)?;conn.execute("UPDATE restore_requests SET state='failed',detail=?,finished=?,updated=?,owner=NULL WHERE id=? AND owner=?",params![detail,finished,finished,id,owner])?;return Ok(Some("failed".into()))}
    let(keys,_active,kek)=backup::keyring_from_env()?;
    let recovery=match backup::recover_restore(&destination,||guard.renew()){Ok(value)=>value,Err(error)=>{if prior_detail.starts_with("committed")||prior_detail.starts_with("restore-intent"){return restore_pending(config,&id,owner,format!("committed; recovery-pending:{error}"))}let finished=auth::now();let conn=db::open(&config.db)?;conn.execute("UPDATE restore_requests SET state='failed',detail=?,finished=?,updated=?,owner=NULL WHERE id=? AND owner=?",params![error.to_string().chars().take(512).collect::<String>(),finished,finished,id,owner])?;return Ok(Some("failed".into()))}};
    let recover_committed=restore_commit_visible(&prior_detail,&recovery);
    if recover_committed{
        if let Err(error)=reconcile_restore_logical_metadata(config,requested_by.as_deref(),&target,&repository,&scope,&snapshot,&keys).await{return restore_pending(config,&id,owner,format!("committed; metadata-pending:{error}"))}
        if recovery=="completed"{match backup::finalize_restore(&destination,||guard.renew()){Ok(value)if value=="finalized"=>{},Ok(other)=>return restore_pending(config,&id,owner,format!("committed; finalize-pending:{other}")),Err(error)=>return restore_pending(config,&id,owner,format!("committed; finalize-pending:{error}"))}}
        return restore_success(config,&id,owner,"finalized-recovered")
    }
    if prior_detail.starts_with("committed"){return restore_pending(config,&id,owner,format!("committed; unexpected-recovery-state:{recovery}"))}
    if recovery=="completed"{let finished=auth::now();let conn=db::open(&config.db)?;conn.execute("UPDATE restore_requests SET state='failed',detail='restore-recovery-unowned',finished=?,updated=?,owner=NULL WHERE id=? AND owner=?",params![finished,finished,id,owner])?;return Ok(Some("failed".into()))}
    if mode=="restore"{let conn=db::open(&config.db)?;conn.execute("UPDATE restore_requests SET detail='restore-intent',updated=? WHERE id=? AND owner=? AND state='running'",params![auth::now(),id,owner])?;}
    let restored=backup::restore_scoped_repository_backup(&target,&repository,&scope,&source_owner,&snapshot,&destination,&keys,&kek,mode=="verify",||guard.renew()).await;
    match restored{
        Ok(value)if mode=="verify"&&value=="verified"=>{let finished=auth::now();let conn=db::open(&config.db)?;conn.execute("UPDATE restore_requests SET state='succeeded',detail='verified',finished=?,updated=?,owner=NULL,finalized=1 WHERE id=? AND owner=?",params![finished,finished,id,owner])?;Ok(Some("succeeded".into()))},
        Ok(value)if mode=="restore"&&value=="committed"=>{let conn=db::open(&config.db)?;conn.execute("UPDATE restore_requests SET detail='committed',updated=? WHERE id=? AND owner=? AND state='running'",params![auth::now(),id,owner])?;drop(conn);if let Err(error)=reconcile_restore_logical_metadata(config,requested_by.as_deref(),&target,&repository,&scope,&snapshot,&keys).await{return restore_pending(config,&id,owner,format!("committed; metadata-pending:{error}"))}match backup::finalize_restore(&destination,||guard.renew()){Ok(value)if value=="finalized"=>restore_success(config,&id,owner,"finalized"),Ok(other)=>restore_pending(config,&id,owner,format!("committed; finalize-pending:{other}")),Err(error)=>restore_pending(config,&id,owner,format!("committed; finalize-pending:{error}"))}},
        Ok(other)=>{let finished=auth::now();let conn=db::open(&config.db)?;conn.execute("UPDATE restore_requests SET state='failed',detail=?,finished=?,updated=?,owner=NULL WHERE id=? AND owner=?",params![format!("unexpected-restore-state:{other}"),finished,finished,id,owner])?;Ok(Some("failed".into()))},
        Err(error)=>{let finished=auth::now();let conn=db::open(&config.db)?;conn.execute("UPDATE restore_requests SET state='failed',detail=?,finished=?,updated=?,owner=NULL WHERE id=? AND owner=?",params![error.to_string().chars().take(512).collect::<String>(),finished,finished,id,owner])?;Ok(Some("failed".into()))}
    }
}

fn legacy_backup_snapshot_id(job_id:&str,requested:Option<String>)->String{requested.unwrap_or_else(||format!("job-{}",hex::encode(crate::security::sha256(job_id.as_bytes()))))}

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
        let(source,target,version,keyring_ref,kek_ref,snapshot)=backup_payload(&payload)?;let snapshot=legacy_backup_snapshot_id(&id,snapshot);
        let expected_keyring=std::env::var("NAS_BACKUP_KEYRING_ENV").unwrap_or_else(|_|"NAS_BACKUP_KEYRING".into());
        let expected_kek=std::env::var("NAS_BACKUP_KEK_ENV").unwrap_or_else(|_|"NAS_BACKUP_KEK".into());
        if keyring_ref!=expected_keyring||kek_ref!=expected_kek{bail!("invalid-backup-secret-ref")}
        let(keys,_active,kek)=backup::keyring_from_env()?;let hb=db::open(&config.db)?;
        backup::create_backup(Path::new(&source),&target,&keys,version,&kek,Some(&snapshot),backup::CHUNK_BYTES,||{
            guard.renew()?;if !heartbeat(&hb,&id,owner,fence,3600)?{bail!("fenced-job-required")}Ok(())
        }).await
    }.await;
    let conn=db::open(&config.db)?;
    match result{Ok(_)=>Ok(Some(if terminal(&conn,&id,"backup",owner,fence,"succeeded",None)?{"succeeded"}else{"lost"}.into())),Err(e)=>Ok(Some(fail(&conn,&id,"backup",owner,fence,&e.to_string(),false)?))}
}

fn run_snapshot_schedules_at(config:&Config,now:i64)->Result<Vec<Value>>{snapshots::run_due(config,now)}
pub fn run_snapshot_schedules_once(config:&Config)->Result<Vec<Value>>{run_snapshot_schedules_at(config,auth::now())}
fn spawn_snapshot_scheduler(config:Config)->Result<()> {
    let interval=Duration::from_secs(poll());
    std::thread::Builder::new().name("shnas-snapshot-scheduler".into()).spawn(move||loop{
        if !lifecycle::is_read_only(&config){if let Err(error)=run_snapshot_schedules_once(&config){eprintln!("snapshot schedule run failed: {error:#}")}}
        std::thread::sleep(interval);
    })?;
    Ok(())
}

async fn maintenance_once(config:&Config,owner:&str)->Result<bool>{lifecycle::require_writable(config)?;
    let now=auth::now();let _=snapshots::recover_expired_backup_runs(config,now)?;if !maintenance_pending(config,now)?{return Ok(false)}
    let mut worked=false;
    if !snapshots::pending_backup_prunes(config,now)?.is_empty(){let _=process_backup_prunes(config,now).await?;worked=true;}
    if !snapshots::due_backups(config,now)?.is_empty(){let _=due_backups_once(config,owner,now).await?;worked=true;}
    if restore_work_pending(config,auth::now())?||backup_queue_work_pending(config,auth::now())?{
        let mut guard=maintenance::Guard::acquire(&config.root,owner)?;
        let result=async{
            let current=auth::now();if restore_work_pending(config,current)?{recover_restore_requests(config,current)?;}
            let _=restore_once(config,owner,&mut guard).await?;let _=backup_queue_once(config,owner,&mut guard).await?;guard.renew()?;Ok::<(),anyhow::Error>(())
        }.await;
        let release=guard.release();result?;release?;worked=true;
    }
    Ok(worked)
}

pub async fn run_maintenance(_args:Vec<String>)->Result<()>{
    let config=Config::load()?;while lifecycle::is_read_only(&config){if lifecycle::needs_external_quiesce(&config){let _=maintenance::set_ungated_read_only(true);}sleep(Duration::from_secs(1)).await}db::ensure_current_schema(&config)?;let owner=worker_owner("maintenance");
    if let Err(error)=snapshots::reconcile(&config){eprintln!("snapshot catalog reconciliation failed: {error:#}")}
    if let Err(error)=snapshots::recover_backup_restore_drills(&config,auth::now()){eprintln!("backup restore drill recovery failed: {error:#}")}
    spawn_snapshot_scheduler(config.clone())?;
    let mut maintenance_due=Instant::now();let mut drill_due=Instant::now();
    loop{
        if lifecycle::is_read_only(&config){if lifecycle::needs_external_quiesce(&config){let _=maintenance::set_ungated_read_only(true);}sleep(Duration::from_secs(1)).await;continue}
        if let Err(error)=resource_limits::reconcile(&config){eprintln!("resource limit reconciliation failed: {error:#}")}
        if Instant::now()>=maintenance_due{
            if maintenance_once(&config,&owner).await?{maintenance_due=Instant::now();continue}
            maintenance_due=Instant::now()+Duration::from_secs(poll());
        }
        if Instant::now()>=drill_due{
            if backup_drill_work_pending(&config)?{let _=backup_drill_once(&config,&owner).await?;drill_due=Instant::now();continue}
            drill_due=Instant::now()+Duration::from_secs(poll());
        }
        sleep(Duration::from_secs(1)).await;
    }
}

#[cfg(test)]
mod phase3_restore_lifecycle_tests{
    use super::*;
    use std::{net::IpAddr,sync::Arc};

    fn test_config(root:&Path)->Config{Config{root:root.to_path_buf(),db:root.join(".shnas.db"),static_root:root.join("web"),host:"127.0.0.1".parse::<IpAddr>().unwrap(),port:0,secret:Arc::new(b"phase3-worker-test-secret".to_vec()),session_ttl:3600,device_ttl:86400,max_upload:1024*1024,default_quota_admin:0,default_quota_user:0,total_quota_bytes:0,trusted_proxies:Arc::new(Vec::new()),bootstrap_token:Arc::new(String::new()),totp_keyring:Arc::new(String::new()),totp_active_version:1,password_max_age:0,trash_ttl_days:30,version_keep:10,version_ttl_days:90,shared_ttl_max:86400,shared_ttl_default:1800,upload_publish_attempts:8,upload_public_base:Arc::new(String::new()),share_unlock_ttl:1800,share_rate_limit:5,share_failed_max_keys:100}}

    #[test]
    fn legacy_backup_jobs_get_stable_unique_snapshot_ids_when_missing(){
        let first=legacy_backup_snapshot_id("worker-job-1",None);let retry=legacy_backup_snapshot_id("worker-job-1",None);let second=legacy_backup_snapshot_id("worker-job-2",None);assert_eq!(first,retry,"retries of the same worker job must resume the same durable manifest");assert_ne!(first,second,"different worker jobs must not collapse identical content into one point-in-time snapshot");assert!(first.starts_with("job-")&&first.len()==68);assert_eq!(legacy_backup_snapshot_id("ignored",Some("explicit-snapshot".into())),"explicit-snapshot");
    }

    #[test]
    fn restore_commit_intent_recovers_the_commit_before_db_detail_update(){
        assert!(restore_commit_visible("restore-intent","completed"),"filesystem commit after durable intent must be recoverable even if detail was not advanced to committed");
        assert!(!restore_commit_visible("restore-intent","none"),"intent without a journal means the restore can be executed again");
        assert!(!restore_commit_visible("restore-intent","rolled-back"),"rolled-back intent must retry the restore rather than finalize");
        assert!(restore_commit_visible("committed","completed"));
        assert!(restore_commit_visible("committed; metadata-pending","none"),"after finalize-before-db-update, absent journal plus committed detail is still a completed restore");
        assert!(!restore_commit_visible("","completed"),"an unowned committed journal must never be silently adopted by another restore request");
    }

    #[test]
    fn restore_retry_backoff_distinguishes_crash_from_intentional_pending(){
        let temporary=tempfile::tempdir().unwrap();let root=temporary.path().join("data");fs::create_dir(&root).unwrap();let config=test_config(&root);db::initialize(&config).unwrap();let now=10_000i64;let conn=db::open(&config.db).unwrap();conn.execute("INSERT INTO restore_requests(id,target,snapshot_id,mode,keyring_env,kek_env,state,detail,owner,created,updated) VALUES('r1','file:///tmp/target','snap','restore','KR','KEK','running','committed; metadata-pending',NULL,1,?)",params![now]).unwrap();drop(conn);assert!(!restore_work_pending(&config,now).unwrap(),"intentional ownerless pending restore must back off");assert_eq!(recover_restore_requests(&config,now).unwrap(),0);let conn=db::open(&config.db).unwrap();conn.execute("UPDATE restore_requests SET owner='dead-worker' WHERE id='r1'",[]).unwrap();drop(conn);assert!(restore_work_pending(&config,now).unwrap(),"crashed owned restore must be recoverable immediately");assert_eq!(recover_restore_requests(&config,now).unwrap(),1);let conn=db::open(&config.db).unwrap();let state:String=conn.query_row("SELECT state FROM restore_requests WHERE id='r1'",[],|row|row.get(0)).unwrap();assert_eq!(state,"queued");conn.execute("UPDATE restore_requests SET state='running',owner=NULL,updated=? WHERE id='r1'",params![now-4000]).unwrap();drop(conn);assert!(restore_work_pending(&config,now).unwrap(),"expired ownerless retry must become runnable");assert_eq!(recover_restore_requests(&config,now).unwrap(),1);
    }

    #[test]
    fn due_snapshot_schedule_runs_independently_of_maintenance_queue(){
        let temporary=tempfile::tempdir().unwrap();let root=temporary.path().join("data");fs::create_dir(&root).unwrap();let config=test_config(&root);db::initialize(&config).unwrap();
        fs::create_dir_all(root.join("homes/user-1")).unwrap();fs::write(root.join("homes/user-1/data.txt"),b"snapshot-scheduler").unwrap();
        let conn=db::open(&config.db).unwrap();conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('user-1','snapshot-user','user','x',0,'active',1)",[]).unwrap();conn.execute("INSERT INTO snapshot_schedules(id,owner_id,scope,interval_seconds,keep_count,enabled,last_run,last_state,next_run,created) VALUES('snapshot-due','user-1','home',3600,2,1,0,NULL,1,1)",[]).unwrap();drop(conn);
        assert!(!maintenance_pending(&config,10_000).unwrap(),"snapshot schedule must not depend on the long-running maintenance queue");
        let rows=run_snapshot_schedules_at(&config,10_000).unwrap();assert_eq!(rows.len(),1);assert_eq!(rows[0]["state"],"succeeded");
        let conn=db::open(&config.db).unwrap();let(last,state,next):(i64,String,i64)=conn.query_row("SELECT last_run,last_state,next_run FROM snapshot_schedules WHERE id='snapshot-due'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();assert_eq!((last,state.as_str(),next),(10_000,"succeeded",13_600));
    }

    #[test]
    fn drill_only_work_does_not_require_global_maintenance_guard(){
        let temporary=tempfile::tempdir().unwrap();let root=temporary.path().join("data");fs::create_dir(&root).unwrap();let config=test_config(&root);db::initialize(&config).unwrap();let conn=db::open(&config.db).unwrap();conn.execute("INSERT INTO backup_restore_drills(id,schedule_id,repository_id,target,snapshot_id,scope,source_owner_id,backup_finished,state,detail,created,updated) VALUES('drill-only',NULL,'repo-drill-only','file:///tmp/drill-only','snap-drill-only','home','user-1',1,'queued','',1,1)",[]).unwrap();drop(conn);assert!(backup_drill_work_pending(&config).unwrap(),"queued drill must be visible to the dedicated drill loop");assert!(!maintenance_pending(&config,1).unwrap(),"drill-only work must not require the global maintenance guard");
    }

    #[test]
    fn drill_staging_directory_is_private(){
        let temporary=tempfile::tempdir().unwrap();let path=temporary.path().join("private-drill");create_private_drill_dir(&path).unwrap();let meta=fs::symlink_metadata(&path).unwrap();assert!(meta.is_dir()&&!meta.file_type().is_symlink());assert_eq!(meta.permissions().mode()&0o0777,0o700);cleanup_drill_parent(&path).unwrap();assert!(!path.exists());
    }

    #[tokio::test]
    async fn drill_id_cannot_escape_staging_base(){
        let temporary=tempfile::tempdir().unwrap();let source=temporary.path().join("source");let target_path=temporary.path().join("target");let base=temporary.path().join("base");let outside=temporary.path().join("outside-marker");fs::create_dir(&source).unwrap();fs::create_dir(&base).unwrap();fs::write(source.join("payload.txt"),b"payload").unwrap();fs::write(&outside,b"keep").unwrap();let mut keys=BTreeMap::new();keys.insert(1,vec![0x11;32]);let kek=vec![0x22;32];let target=format!("file://{}",target_path.display());backup::create_scoped_repository_backup(&source,&target,"repo-drill-id","home","user-1",&keys,1,&kek,Some("snap-drill-id"),64*1024,||Ok(())).await.unwrap();for bad in ["../outside","child/name","..",".","bad\\name","드릴"]{let drill=snapshots::BackupRestoreDrill{id:bad.into(),schedule_id:None,repository_id:"repo-drill-id".into(),target:target.clone(),snapshot_id:"snap-drill-id".into(),scope:"home".into(),source_owner_id:"user-1".into(),backup_finished:1};assert_eq!(execute_backup_drill(&drill,&base,&keys,&kek,||Ok(())).await.expect_err("unsafe drill id must fail before staging I/O").to_string(),"invalid-backup-drill-id");}assert_eq!(fs::read(&outside).unwrap(),b"keep");assert_eq!(fs::read_dir(&base).unwrap().count(),0,"invalid drill ids must not create staging entries");
    }

    #[tokio::test]
    async fn isolated_backup_restore_drill_restores_and_cleans_staging(){
        let temporary=tempfile::tempdir().unwrap();let source=temporary.path().join("source");let target_path=temporary.path().join("target");let drill_base=temporary.path().join("drills");fs::create_dir(&source).unwrap();fs::create_dir(&drill_base).unwrap();fs::write(source.join("payload.txt"),b"restore-drill-payload").unwrap();let mut keys=BTreeMap::new();keys.insert(1,vec![0x11;32]);let kek=vec![0x22;32];let target=format!("file://{}",target_path.display());backup::create_scoped_repository_backup(&source,&target,"repo-drill","home","user-1",&keys,1,&kek,Some("snap-drill"),64*1024,||Ok(())).await.unwrap();let drill=snapshots::BackupRestoreDrill{id:"drill-1".into(),schedule_id:Some("schedule-1".into()),repository_id:"repo-drill".into(),target:target.clone(),snapshot_id:"snap-drill".into(),scope:"home".into(),source_owner_id:"user-1".into(),backup_finished:1};let metrics=execute_backup_drill(&drill,&drill_base,&keys,&kek,||Ok(())).await.expect("isolated drill");assert_eq!(metrics.files,1);assert_eq!(metrics.logical_bytes,21);assert_eq!(metrics.format_version,3);assert!(metrics.rto_ms>=metrics.verify_ms);assert!(metrics.rto_ms>=metrics.restore_ms);assert!(!drill_base.join("shnas-backup-drill-drill-1").exists(),"drill staging must be removed after success");
    }

    #[test]
    fn execute_time_restore_pin_protects_snapshot_from_old_prune_plan(){
        let temporary=tempfile::tempdir().unwrap();let root=temporary.path().join("data");fs::create_dir(&root).unwrap();let config=test_config(&root);db::initialize(&config).unwrap();let target="file:///tmp/phase3-pin-target";let conn=db::open(&config.db).unwrap();conn.execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,next_run,created,repository_id,source_owner_id,deleted) VALUES('schedule-pin','home',?,3600,1,1,0,1,'repo-pin','user-1',0)",params![target]).unwrap();conn.execute("INSERT INTO backup_runs(id,schedule_id,scope,target,state,detail,started,finished,repository_id,snapshot_id,source_owner_id,pruned) VALUES('run-old','schedule-pin','home',?,'succeeded','',1,2,'repo-pin','snap-old','user-1',0)",params![target]).unwrap();conn.execute("INSERT INTO backup_runs(id,schedule_id,scope,target,state,detail,started,finished,repository_id,snapshot_id,source_owner_id,pruned) VALUES('run-new','schedule-pin','home',?,'succeeded','',3,4,'repo-pin','snap-new','user-1',0)",params![target]).unwrap();conn.execute("INSERT INTO restore_requests(id,target,snapshot_id,mode,keyring_env,kek_env,state,detail,created,updated,repository_id,scope,source_owner_id,finalized) VALUES('restore-pin',?,'snap-old','verify','KR','KEK','queued','',5,5,'repo-pin','home','user-1',0)",params![target]).unwrap();drop(conn);let job=snapshots::BackupPruneJob{id:"job-old-plan".into(),schedule_id:"schedule-pin".into(),repository_id:"repo-pin".into(),target:target.into(),stale_snapshot_ids:vec!["snap-old".into()],retained_snapshot_ids:vec!["snap-new".into()],plan:None};let protected=current_prune_protected(&config,&job).unwrap();assert!(protected.contains(&"snap-old".to_owned()),"restore queued after plan creation must protect stale snapshot at execution time");assert!(protected.contains(&"snap-new".to_owned()));let prune_id=snapshots::enqueue_backup_prune_request(&config,"schedule-pin","repo-pin",target,&["snap-old".into()],&["snap-new".into()],6).unwrap();snapshots::defer_backup_prune_job(&config,&prune_id,"snapshot-pinned-by-restore-or-drill",6).unwrap();assert!(snapshots::pending_backup_prunes(&config,7).unwrap().is_empty(),"pinned prune must back off without completing");let conn=db::open(&config.db).unwrap();let attempts:i64=conn.query_row("SELECT attempts FROM backup_prune_jobs WHERE id=?",params![prune_id],|row|row.get(0)).unwrap();assert_eq!(attempts,0,"pin deferral is not a target failure and must not consume retry attempts");conn.execute("UPDATE restore_requests SET state='succeeded' WHERE id='restore-pin'",[]).unwrap();drop(conn);let retry=snapshots::pending_backup_prunes(&config,66).unwrap();assert_eq!(retry.len(),1,"terminal restore must release the deferred prune for automatic cleanup");assert_eq!(retry[0].id,prune_id);let protected=current_prune_protected(&config,&job).unwrap();assert!(!protected.contains(&"snap-old".to_owned()),"terminal restore releases the retention pin");assert!(protected.contains(&"snap-new".to_owned()));
    }

    #[tokio::test]
    async fn failed_run_without_manifest_gets_empty_cleanup_plan(){
        let temporary=tempfile::tempdir().unwrap();let root=temporary.path().join("data");fs::create_dir(&root).unwrap();let config=test_config(&root);db::initialize(&config).unwrap();let target_path=temporary.path().join("backup-target");let target=format!("file://{}",target_path.display());let conn=db::open(&config.db).unwrap();conn.execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,next_run,created,repository_id,deleted) VALUES('schedule-1','home',?,3600,1,1,0,1,'repo-cleanup',0)",params![target]).unwrap();conn.execute("INSERT INTO backup_runs(id,schedule_id,scope,target,state,detail,started,finished,repository_id,snapshot_id,pruned) VALUES('run-1','schedule-1','home',?,'failed','source-failed-before-manifest',1,2,'repo-cleanup','snap-no-manifest',0)",params![target]).unwrap();drop(conn);let job=snapshots::BackupPruneJob{id:"job-1".into(),schedule_id:"schedule-1".into(),repository_id:"repo-cleanup".into(),target:target.clone(),stale_snapshot_ids:vec!["snap-no-manifest".into()],retained_snapshot_ids:vec![],plan:None};let mut keys=BTreeMap::new();keys.insert(1,vec![0x11;32]);let plan=build_prune_plan(&config,&job,&keys).await.expect("manifest-first failed run with no manifest needs no remote objects deleted");assert_eq!(plan["stale_snapshot_ids"],json!(["snap-no-manifest"]));assert_eq!(plan["deletable_chunks"],json!([]));assert!(!backup::repository_manifest_exists(&target,"repo-cleanup","snap-no-manifest").await.unwrap());let result=backup::execute_repository_prune_plan(&target,&plan,&[],&keys).await.unwrap();assert_eq!(result["deleted_manifests"],0);assert_eq!(result["deleted_chunks"],0);
    }
}
