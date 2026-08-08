use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, files, mutations, paths, security,
};
use anyhow::{bail, Context, Result};
use axum::{body::Body, http::HeaderMap, response::Response};
use futures_util::StreamExt;
use http_body_util::BodyExt;
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::{
        fd::{AsRawFd, RawFd},
        unix::{ffi::OsStrExt, fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt}},
    },
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

const UPLOAD_PART_MIN:u64=4*1024*1024;
const UPLOAD_PART_MAX:u64=32*1024*1024;
static CONTENT_RANGE:Lazy<Regex>=Lazy::new(||Regex::new(r"^bytes (\d+)-(\d+)/(\d+)$").unwrap());
static MEDIA_SUFFIXES:&[&str]=&["jpg","jpeg","png","webp","heic","heif","mp4","mov","webm"];

#[derive(Clone, Debug)]
pub struct UploadSession {
    pub id:String,
    pub owner_id:String,
    pub scope:String,
    pub path:String,
    pub name:String,
    pub total_bytes:u64,
    pub received_bytes:u64,
    pub state:String,
    pub expires:i64,
    pub reservation_id:Option<String>,
    pub approved:bool,
    pub lease_token:Option<String>,
    pub lease_expires:i64,
    pub quota_owner_id:Option<String>,
    pub generation:i64,
    pub finalizing:bool,
    pub final_path:Option<String>,
    pub lease_fence:i64,
    pub artifact_sha256:Option<String>,
    pub artifact_bytes:Option<u64>,
    pub retain_seconds:u64,
    pub guest_file_verifier:Option<String>,
    pub part_size:u64,
}

fn session_from_row(row:&rusqlite::Row<'_>)->rusqlite::Result<UploadSession>{
    Ok(UploadSession{
        id:row.get("id")?,owner_id:row.get("owner_id")?,scope:row.get("scope")?,path:row.get("path")?,name:row.get("name")?,
        total_bytes:row.get::<_,i64>("total_bytes")?.max(0) as u64,received_bytes:row.get::<_,i64>("received_bytes")?.max(0) as u64,
        state:row.get("state")?,expires:row.get("expires")?,reservation_id:row.get("reservation_id")?,approved:row.get::<_,i64>("approved")?!=0,
        lease_token:row.get("lease_token")?,lease_expires:row.get("lease_expires")?,quota_owner_id:row.get("quota_owner_id")?,generation:row.get("generation")?,
        finalizing:row.get::<_,i64>("finalizing")?!=0,final_path:row.get("final_path")?,lease_fence:row.get("lease_fence")?,artifact_sha256:row.get("artifact_sha256")?,
        artifact_bytes:row.get::<_,Option<i64>>("artifact_bytes")?.map(|v|v.max(0) as u64),retain_seconds:row.get::<_,i64>("retain_seconds")?.max(0) as u64,
        guest_file_verifier:row.get("guest_file_verifier")?,part_size:row.get::<_,i64>("part_size")?.max(0) as u64,
    })
}

pub fn feature_enabled(config:&Config,name:&str)->Result<bool>{
    let conn=db::open(&config.db)?;
    Ok(conn.query_row("SELECT enabled FROM feature_flags WHERE name=?",params![name],|r|r.get::<_,i64>(0)).optional()?.is_some_and(|v|v!=0))
}

pub fn require_resumable(config:&Config)->Result<()>{if !feature_enabled(config,"resumable_upload")?{bail!("feature-disabled")}Ok(())}

fn query_session(conn:&Connection,owner:&str,id:&str)->Result<Option<UploadSession>>{
    Ok(conn.query_row("SELECT * FROM upload_sessions WHERE id=? AND owner_id=?",params![id,owner],session_from_row).optional()?)
}

pub fn status(config:&Config,user:&SessionUser,id:&str,parts:bool)->Result<Value>{
    require_resumable(config)?;
    let conn=db::open(&config.db)?;let row=query_session(&conn,&user.id,id)?.context("upload-session-not-found")?;
    if parts{
        let root=auth::scope_root(config,user,&row.scope)?;
        let received=if row.part_size>0{parallel_received(&row,&root)?}else{Vec::new()};
        let received_bytes=if row.part_size>0{received.iter().map(|&index|parallel_expected(&row,index).map(|(_,n)|n).unwrap_or(0)).sum()}else{row.received_bytes};
        Ok(json!({"v":1,"id":row.id,"received_bytes":received_bytes,"total_bytes":row.total_bytes,"state":row.state,"expires":row.expires,"part_size":row.part_size,"received_parts":received}))
    }else{
        Ok(json!({"v":1,"id":row.id,"received_bytes":row.received_bytes,"total_bytes":row.total_bytes,"state":row.state,"expires":row.expires}))
    }
}

fn validate_create_dto(object:&Map<String,Value>)->Result<()> {
    let required=["v","scope","path","name","total_bytes"];
    if required.iter().any(|key|!object.contains_key(*key)){bail!("invalid-resumable-dto")}
    let allowed=["v","scope","path","name","total_bytes","idempotency_key","retain_seconds","guest_file_password","part_size"];
    if object.keys().any(|key|!allowed.contains(&key.as_str())){bail!("invalid-resumable-dto")}
    if object.get("v").and_then(Value::as_i64)!=Some(1){bail!("invalid-resumable-dto")}
    Ok(())
}

fn ensure_destination(root:&Path,raw_path:&str)->Result<PathBuf>{
    let decoded=paths::decode_path(raw_path)?;
    let relative=Path::new(&decoded);
    if relative.is_absolute(){bail!("invalid-upload-destination")}
    for component in relative.components(){
        match component{
            Component::Normal(name)=>{let text=name.to_str().context("invalid-upload-destination")?;paths::valid_name(text)?;},
            Component::CurDir=>{},
            _=>bail!("invalid-upload-destination"),
        }
    }
    let destination=paths::safe_path(root,raw_path)?;
    if fs::symlink_metadata(&destination).is_err(){fs::create_dir_all(&destination)?;mutations::cooperative_permissions(&destination)?;}
    let meta=fs::symlink_metadata(&destination)?;
    if meta.file_type().is_symlink()||!meta.is_dir(){bail!("invalid-upload-destination")}
    Ok(destination)
}

fn clamp_shared_ttl(config:&Config,value:Option<i64>)->Result<u64>{
    let Some(value)=value else{return Ok(0)};
    if value<60||value>config.shared_ttl_max{bail!("invalid-shared-ttl")}
    Ok(value as u64)
}

pub fn create(config:&Config,user:&SessionUser,body:&Value)->Result<Value>{
    require_resumable(config)?;
    let object=body.as_object().context("invalid-resumable-dto")?;validate_create_dto(object)?;
    let scope=object.get("scope").and_then(Value::as_str).context("invalid-resumable-dto")?;
    let raw_path=object.get("path").and_then(Value::as_str).context("invalid-resumable-dto")?;
    let name=object.get("name").and_then(Value::as_str).context("invalid-resumable-dto")?;paths::valid_name(name)?;
    let total=object.get("total_bytes").and_then(Value::as_u64).context("invalid-resumable-dto")?;
    if total>config.max_upload{bail!("invalid-resumable-dto")}
    let mut part_size=object.get("part_size").and_then(Value::as_u64).unwrap_or(0);
    if part_size!=0&&!(UPLOAD_PART_MIN..=UPLOAD_PART_MAX).contains(&part_size){bail!("invalid-upload-part-size")}
    if total==0{part_size=0}
    let key=object.get("idempotency_key").and_then(Value::as_str).unwrap_or("");if key.len()>128{bail!("invalid-resumable-dto")}
    let root=auth::scope_root(config,user,scope)?;mutations::require_scope_write(config,user,scope)?;ensure_destination(&root,raw_path)?;
    let retain=if scope=="shared"{clamp_shared_ttl(config,object.get("retain_seconds").and_then(Value::as_i64))?}else{0};
    if user.guest{
        if scope!="shared"{bail!("guest-scope-forbidden")}
        // Guest per-file password verifier is ported with the share/guest cluster.
        bail!("guest-file-password-required")
    }
    if object.contains_key("guest_file_password"){bail!("invalid-resumable-dto")}
    let conn=db::open(&config.db)?;
    if !key.is_empty(){
        if let Some(old)=conn.query_row("SELECT * FROM upload_sessions WHERE owner_id=? AND idempotency_key=?",params![user.id,key],session_from_row).optional()?{
            if old.scope!=scope||old.path!=raw_path||old.name!=name||old.total_bytes!=total||old.guest_file_verifier.is_some(){bail!("idempotency-conflict")}
            return Ok(json!({"v":1,"id":old.id,"expires":old.expires,"upload_url":format!("/api/v2/uploads/resumable/{}",old.id)}))
        }
    }
    drop(conn);
    let quota_owner=mutations::quota_owner_id(user,scope).unwrap_or_else(||user.id.clone());
    let reservation=mutations::check_quota(config,Some(&quota_owner),&root,scope,total)?;
    let ident=security::random_token(24);let now=auth::now();let expires=now+config.session_ttl.min(86_400);
    let inserted=(||->Result<()> {
        // Serialize session creation up front instead of letting concurrent
        // deferred transactions collide during their read-to-write upgrade.
        let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(stale)=tx.query_row("SELECT id,received_bytes,expires,lease_expires FROM upload_sessions WHERE owner_id=? AND scope=? AND path=? AND name=? AND state IN ('created','uploading')",params![user.id,scope,raw_path,name],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?))).optional()?{
            let reclaimable=stale.2<=now||(stale.1==0&&stale.3<=now);
            if !reclaimable{bail!("upload-destination-busy")}
            tx.execute("UPDATE upload_sessions SET state='revoked',lease_token=NULL,lease_expires=0,lease_fence=lease_fence+1,generation=generation+1,updated=? WHERE id=?",params![now,stale.0])?;
        }
        let key_value:Option<String>=if key.is_empty(){None}else{Some(key.to_owned())};
        tx.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,reservation_id,idempotency_key,quota_owner_id,retain_seconds,guest_file_verifier,part_size) VALUES(?,?,?,?,?,?,0,'created',?,?,?,?,?,?,?,?,?)",params![ident,user.id,scope,raw_path,name,total as i64,expires,now,now,reservation,key_value,quota_owner,retain as i64,Option::<String>::None,part_size as i64])?;
        if let Some(rid)=reservation.as_deref(){tx.execute("UPDATE quota_reservations SET expires=? WHERE id=?",params![expires,rid])?;}
        tx.commit()?;Ok(())
    })();
    if let Err(error)=inserted{mutations::release_quota(config,reservation.as_deref());return Err(error)}
    Ok(json!({"v":1,"id":ident,"expires":expires,"upload_url":format!("/api/v2/uploads/resumable/{ident}")}))
}

fn uploads_root(root:&Path)->Result<PathBuf>{mutations::internal_dir(root,".uploads")}
fn parallel_root(root:&Path,id:&str,create:bool)->Result<PathBuf>{
    let base=uploads_root(root)?;let parts=base.join(format!("{id}.parts"));
    if create&&fs::symlink_metadata(&parts).is_err(){fs::create_dir(&parts)?;fs::set_permissions(&parts,fs::Permissions::from_mode(0o770))?;}
    if let Ok(meta)=fs::symlink_metadata(&parts){if meta.file_type().is_symlink()||!meta.is_dir(){bail!("invalid-upload-part")}}
    Ok(parts)
}
fn parallel_marker(root:&Path,id:&str,index:u64,create:bool)->Result<PathBuf>{let parts=parallel_root(root,id,create)?;let marker=parts.join(format!("{index}.ok"));if let Ok(meta)=fs::symlink_metadata(&marker){if meta.file_type().is_symlink()||!meta.is_file(){bail!("invalid-upload-part")}}Ok(marker)}
fn parallel_expected(row:&UploadSession,index:u64)->Result<(u64,u64)>{if row.part_size==0{bail!("parallel-upload-disabled")};let count=row.total_bytes.div_ceil(row.part_size);if index>=count{bail!("invalid-upload-part")};let start=index*row.part_size;Ok((start,row.part_size.min(row.total_bytes-start)))}
fn parallel_received(row:&UploadSession,root:&Path)->Result<Vec<u64>>{
    if row.part_size==0{return Ok(Vec::new())};let count=row.total_bytes.div_ceil(row.part_size);let parts=parallel_root(root,&row.id,false)?;if fs::symlink_metadata(&parts).is_err(){return Ok(Vec::new())};let mut received=Vec::new();
    for index in 0..count{let marker=parallel_marker(root,&row.id,index,false)?;if fs::symlink_metadata(&marker).is_err(){continue};let raw=fs::read_to_string(&marker)?;let stored:u64=raw.trim().parse().context("invalid-upload-part")?;if stored!=parallel_expected(row,index)?.1{bail!("invalid-upload-part")};received.push(index)}
    Ok(received)
}

fn open_nofollow(path:&Path,read:bool,write:bool,create:bool,create_new:bool,mode:u32)->io::Result<File>{
    let mut options=OpenOptions::new();options.read(read).write(write).create(create).create_new(create_new).mode(mode).custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC);options.open(path)
}
fn flock(file:&File,flags:i32)->io::Result<()>{let rc=unsafe{libc::flock(file.as_raw_fd(),flags)};if rc==0{Ok(())}else{Err(io::Error::last_os_error())}}
struct FileLock(File);impl Drop for FileLock{fn drop(&mut self){unsafe{libc::flock(self.0.as_raw_fd(),libc::LOCK_UN);}}}
fn lock_file(path:&Path,nonblocking:bool)->Result<FileLock>{let file=open_nofollow(path,true,true,true,false,0o600)?;flock(&file,libc::LOCK_EX|if nonblocking{libc::LOCK_NB}else{0})?;Ok(FileLock(file))}

fn ensure_parallel_file(root:&Path,row:&UploadSession)->Result<PathBuf>{
    let uploads=uploads_root(root)?;let target=uploads.join(format!("{}.part",row.id));let lock=uploads.join(format!("{}.alloc.lock",row.id));let _guard=lock_file(&lock,false)?;
    match fs::symlink_metadata(&target){
        Err(e) if e.kind()==io::ErrorKind::NotFound=>{let file=open_nofollow(&target,true,true,false,true,0o660)?;file.set_len(row.total_bytes)?;file.sync_all()?;},
        Err(e)=>return Err(e.into()),
        Ok(meta)=>{if meta.file_type().is_symlink()||!meta.is_file()||meta.len()!=row.total_bytes{bail!("invalid-upload-part")}},
    }
    Ok(target)
}

pub fn remove_parallel_state(root:&Path,id:&str){
    if let Ok(parts)=parallel_root(root,id,false){let _=fs::remove_dir_all(parts);}
    if let Ok(base)=uploads_root(root){let _=fs::remove_file(base.join(format!("{id}.alloc.lock")));}
}

fn content_length(headers:&HeaderMap)->Result<u64>{headers.get("content-length").and_then(|v|v.to_str().ok()).context("invalid-content-length")?.parse().context("invalid-content-length")}
fn content_range(headers:&HeaderMap)->Result<(u64,u64,u64)>{let raw=headers.get("content-range").and_then(|v|v.to_str().ok()).context("invalid-content-range")?;let caps=CONTENT_RANGE.captures(raw).context("invalid-content-range")?;Ok((caps[1].parse()?,caps[2].parse()?,caps[3].parse()?))}

async fn drain_body(body:Body,expected:u64)->Result<()> {let mut stream=body.into_data_stream();let mut total=0u64;while let Some(chunk)=stream.next().await{let chunk=chunk?;total=total.saturating_add(chunk.len() as u64);if total>expected{bail!("upload-body-too-large")}}if total!=expected{bail!("upload-disconnected")}Ok(())}
async fn write_body(mut file:tokio::fs::File,body:Body,expected:u64)->Result<()> {let mut stream=body.into_data_stream();let mut total=0u64;while let Some(chunk)=stream.next().await{let chunk=chunk?;total=total.saturating_add(chunk.len() as u64);if total>expected{bail!("upload-body-too-large")};file.write_all(&chunk).await?;}if total!=expected{bail!("upload-disconnected")};file.sync_all().await?;Ok(())}

fn upload_candidate(requested:&Path,index:u64)->PathBuf{
    if index==0{return requested.to_path_buf()}
    let stem=requested.file_stem().and_then(|v|v.to_str()).unwrap_or("");let suffix=requested.extension().and_then(|v|v.to_str()).map(|v|format!(".{v}")).unwrap_or_default();requested.with_file_name(format!("{stem} ({index}){suffix}"))
}
fn first_free_candidate(requested:&Path)->Result<PathBuf>{for index in 0..1_000_000u64{let candidate=upload_candidate(requested,index);match fs::symlink_metadata(&candidate){Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(candidate),Err(e)=>return Err(e.into()),Ok(_)=>{}}}bail!("upload-destination-exhausted")}
fn publish_simple(temp:&Path,requested:&Path)->Result<PathBuf>{for index in 0..1_000_000u64{let dst=upload_candidate(requested,index);match mutations::rename_noreplace(temp,&dst){Ok(())=>return Ok(dst),Err(error) if mutations::is_exists_error(&error)=>continue,Err(error)=>return Err(error)}}bail!("upload-destination-exhausted")}

pub async fn public_upload(config:&Config,owner_id:&str,scope:&str,root:&Path,target:&Path,headers:&HeaderMap,body:Body)->Result<PathBuf>{
    let length=content_length(headers)?;if length>config.max_upload{bail!("upload-too-large")};let reservation=mutations::check_quota(config,Some(owner_id),root,scope,length)?;let name=target.file_name().and_then(|v|v.to_str()).context("invalid-name")?;
    let temp=loop{let candidate=target.with_file_name(format!(".{name}.{}.part",hex::encode(rand::random::<[u8;16]>() )));match open_nofollow(&candidate,false,true,false,true,0o660){Ok(file)=>break(candidate,file),Err(e) if e.kind()==io::ErrorKind::AlreadyExists=>continue,Err(e)=>{mutations::release_quota(config,reservation.as_deref());return Err(e.into())}}};
    let (temp_path,file)=temp;let result=async{write_body(tokio::fs::File::from_std(file),body,length).await?;let dst=publish_simple(&temp_path,target)?;mutations::cooperative_permissions(&dst)?;if scope=="shared"{mutations::register_shared_owner(config,owner_id,&files::rel(&dst,root)?)?;}Ok::<_,anyhow::Error>(dst)}.await;let _=fs::remove_file(&temp_path);mutations::release_quota(config,reservation.as_deref());result
}

pub async fn direct_upload(config:&Config,user:&SessionUser,headers:&HeaderMap,scope:&str,raw_path:&str,name:&str,body:Body)->Result<Value>{
    let length=content_length(headers)?;if length>config.max_upload{bail!("upload-too-large")};paths::valid_name(name)?;let(root,parent,owner)=mutations::mutation_boundary(config,user,scope,raw_path,true)?;let requested=parent.join(name);let reservation=mutations::check_quota(config,owner.as_deref(),&root,scope,length)?;
    let temp=loop{let candidate=requested.with_file_name(format!(".{}.{}.part",name,hex::encode(rand::random::<[u8;16]>() )));match open_nofollow(&candidate,false,true,false,true,0o660){Ok(file)=>break(candidate,file),Err(e) if e.kind()==io::ErrorKind::AlreadyExists=>continue,Err(e)=>{mutations::release_quota(config,reservation.as_deref());return Err(e.into())}}};
    let (temp_path,file)=temp;let result=async{write_body(tokio::fs::File::from_std(file),body,length).await?;let dst=publish_simple(&temp_path,&requested)?;mutations::cooperative_permissions(&dst)?;let relative=files::rel(&dst,&root)?;if scope=="shared"{mutations::register_shared_owner(config,&user.id,&relative)?;}files::item(&dst,&root)}.await;
    let _=fs::remove_file(&temp_path);mutations::release_quota(config,reservation.as_deref());result
}

fn marker_write(parts:&Path,index:u64,size:u64)->Result<()> {let temp=parts.join(format!(".{index}-{}.ok.tmp",security::random_token(8)));let marker=parts.join(format!("{index}.ok"));let mut options=OpenOptions::new();options.write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC);let mut file=options.open(&temp)?;use std::io::Write;write!(file,"{size}")?;file.sync_all()?;fs::rename(&temp,&marker).map_err(anyhow::Error::from).or_else(|error|{let _=fs::remove_file(&temp);Err(error)})}

pub async fn put_chunk(config:&Config,user:&SessionUser,headers:&HeaderMap,id:&str,part_index:Option<u64>,body:Body)->Result<Value>{
    require_resumable(config)?;let length=content_length(headers)?;if length>config.max_upload{bail!("invalid-content-range")};let(start,end,total)=content_range(headers)?;if end<start||end-start+1!=length{bail!("invalid-content-range")};let now=auth::now();
    if let Some(index)=part_index{
        let conn=db::open(&config.db)?;let row=query_session(&conn,&user.id,id)?.context("upload-session-not-found")?;drop(conn);
        if !row.approved||!matches!(row.state.as_str(),"created"|"uploading")||row.expires<=now{bail!("upload-session-not-ready")};if row.part_size==0{bail!("parallel-upload-disabled")};let(expected_start,expected_size)=parallel_expected(&row,index)?;if total!=row.total_bytes||start!=expected_start||end!=start+expected_size-1||length!=expected_size{bail!("content-range-conflict")};
        let root=auth::scope_root(config,user,&row.scope)?;let target=ensure_parallel_file(&root,&row)?;let parts=parallel_root(&root,id,true)?;let marker=parallel_marker(&root,id,index,true)?;let lock_path=parts.join(format!("{index}.lock"));let _lock=lock_file(&lock_path,true).map_err(|e|{let busy=e.downcast_ref::<io::Error>().and_then(|v|v.raw_os_error()).is_some_and(|code|code==libc::EWOULDBLOCK||code==libc::EAGAIN);if busy{anyhow::anyhow!("upload-part-busy")}else{e}})?;
        if fs::symlink_metadata(&marker).is_ok(){let stored:u64=fs::read_to_string(&marker)?.trim().parse().context("invalid-upload-part")?;if stored!=expected_size{bail!("invalid-upload-part")};drain_body(body,length).await?;return Ok(json!({"v":1,"id":id,"part":index,"size":expected_size,"already_present":true}))}
        let std_file=open_nofollow(&target,true,true,false,false,0o660)?;let mut file=tokio::fs::File::from_std(std_file);file.seek(std::io::SeekFrom::Start(start)).await?;write_body(file,body,length).await?;marker_write(&parts,index,expected_size)?;
        let marker_bytes=parallel_received(&row,&root)?.into_iter().map(|part|parallel_expected(&row,part).map(|(_,n)|n).unwrap_or(0)).sum::<u64>();
        let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;let fresh=tx.query_row("SELECT state,expires FROM upload_sessions WHERE id=? AND owner_id=?",params![id,user.id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?))).optional()?.context("upload-session-not-ready")?;if !matches!(fresh.0.as_str(),"created"|"uploading")||fresh.1<=auth::now(){bail!("upload-session-not-ready")};let renewed=row.expires.max(auth::now()+config.session_ttl.min(86_400));tx.execute("UPDATE upload_sessions SET received_bytes=MAX(received_bytes,MIN(total_bytes,?)),state='uploading',updated=?,expires=? WHERE id=? AND owner_id=?",params![marker_bytes as i64,auth::now(),renewed,id,user.id])?;if let Some(rid)=row.reservation_id.as_deref(){tx.execute("UPDATE quota_reservations SET expires=? WHERE id=?",params![renewed,rid])?;}tx.commit()?;
        return Ok(json!({"v":1,"id":id,"part":index,"size":expected_size}));
    }
    let lease=security::random_token(24);let (row,fence)={let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;let row=query_session(&tx,&user.id,id)?.context("upload-session-not-found")?;if !row.approved||!matches!(row.state.as_str(),"created"|"uploading")||row.expires<=now||total!=row.total_bytes||start!=row.received_bytes||end>=total{bail!("content-range-conflict")};let changed=tx.execute("UPDATE upload_sessions SET lease_token=?,lease_expires=?,lease_fence=lease_fence+1 WHERE id=? AND received_bytes=? AND state IN ('created','uploading') AND finalizing=0 AND (lease_token IS NULL OR lease_expires<=?)",params![lease,now+60,id,start as i64,now])?;if changed==0{bail!("upload-lease-conflict")};let fence:i64=tx.query_row("SELECT lease_fence FROM upload_sessions WHERE id=?",params![id],|r|r.get(0))?;tx.commit()?;(row,fence)};
    let result=async{
        let root=auth::scope_root(config,user,&row.scope)?;let part=uploads_root(&root)?.join(format!("{id}.part"));let std_file=open_nofollow(&part,true,true,true,false,0o660)?;let current=std_file.metadata()?.len();if current<start{bail!("upload-offset-conflict")};if current>start{std_file.set_len(start)?};let mut file=tokio::fs::File::from_std(std_file);file.seek(std::io::SeekFrom::Start(start)).await?;let mut stream=body.into_data_stream();let mut written=0u64;let mut last_heartbeat=Instant::now();while let Some(chunk)=stream.next().await{let chunk=chunk?;written+=chunk.len() as u64;if written>length{bail!("upload-body-too-large")};file.write_all(&chunk).await?;if last_heartbeat.elapsed()>=Duration::from_secs(20){if !heartbeat(config,id,&lease,fence)?{bail!("upload-lease-conflict")};last_heartbeat=Instant::now();}}if written!=length{bail!("upload-disconnected")};file.sync_all().await?;
        let mut conn=db::open(&config.db)?;let tx=conn.transaction()?;let changed=tx.execute("UPDATE upload_sessions SET received_bytes=?,state='uploading',updated=?,lease_token=NULL,lease_expires=0 WHERE id=? AND received_bytes=? AND lease_token=? AND lease_fence=? AND lease_expires>?",params![(end+1) as i64,auth::now(),id,start as i64,lease,fence,auth::now()])?;if changed==0{bail!("upload-offset-conflict")};tx.commit()?;Ok::<_,anyhow::Error>(json!({"v":1,"id":id,"received_bytes":end+1,"total_bytes":total,"state":"uploading","expires":row.expires}))
    }.await;
    if result.is_err(){let _=release_chunk_lease(config,id,&lease,fence);}result
}

fn heartbeat(config:&Config,id:&str,token:&str,fence:i64)->Result<bool>{let mut conn=db::open(&config.db)?;let tx=conn.transaction()?;let now=auth::now();let changed=tx.execute("UPDATE upload_sessions SET lease_expires=? WHERE id=? AND lease_token=? AND lease_fence=? AND state IN ('created','uploading') AND lease_expires>?",params![now+60,id,token,fence,now])?;tx.commit()?;Ok(changed!=0)}
fn release_chunk_lease(config:&Config,id:&str,token:&str,fence:i64)->Result<bool>{let mut conn=db::open(&config.db)?;let tx=conn.transaction()?;let changed=tx.execute("UPDATE upload_sessions SET lease_token=NULL,lease_expires=0,updated=? WHERE id=? AND lease_token=? AND lease_fence=?",params![auth::now(),id,token,fence])?;tx.commit()?;Ok(changed!=0)}

struct RetainedUpload{parent:File,source:File,source_name:String,retained_name:String,size:u64,digest:String,device:u64,inode:u64}
impl Drop for RetainedUpload{fn drop(&mut self){if let Ok(name)=CString::new(self.retained_name.as_bytes()){unsafe{libc::unlinkat(self.parent.as_raw_fd(),name.as_ptr(),0);}}}}
fn open_dir(path:&Path)->Result<File>{let mut options=OpenOptions::new();options.read(true).custom_flags(libc::O_DIRECTORY|libc::O_NOFOLLOW|libc::O_CLOEXEC);Ok(options.open(path)?)}
fn descriptor_identity(file:&File)->Result<(u64,String,u64,u64)>{let meta=file.metadata()?;if !meta.is_file(){bail!("regular-file-required")};let mut hash=Sha256::new();let mut offset=0u64;let mut buffer=vec![0u8;1024*1024];loop{let n=file.read_at(&mut buffer,offset)?;if n==0{break};hash.update(&buffer[..n]);offset+=n as u64;}Ok((offset,hex::encode(hash.finalize()),meta.dev(),meta.ino()))}
fn link_fd_noreplace(fd:RawFd,parent:RawFd,name:&str)->Result<()> {let source=CString::new(format!("/proc/self/fd/{fd}"))?;let target=CString::new(name)?;let rc=unsafe{libc::linkat(libc::AT_FDCWD,source.as_ptr(),parent,target.as_ptr(),libc::AT_SYMLINK_FOLLOW)};if rc==0{Ok(())}else{Err(io::Error::last_os_error().into())}}
fn retain_upload_source(source:&Path)->Result<RetainedUpload>{let parent_path=source.parent().context("invalid-upload")?;let parent=open_dir(parent_path)?;let source_name=source.file_name().and_then(|v|v.to_str()).context("invalid-upload")?.to_owned();let source_file=open_nofollow(source,true,false,false,false,0)?;let(size,digest,device,inode)=descriptor_identity(&source_file)?;for _ in 0..128{let retained_name=format!(".{source_name}.retained-{}",hex::encode(rand::random::<[u8;8]>()));match link_fd_noreplace(source_file.as_raw_fd(),parent.as_raw_fd(),&retained_name){Ok(())=>return Ok(RetainedUpload{parent,source:source_file,source_name,retained_name,size,digest,device,inode}),Err(error) if mutations::is_exists_error(&error)=>continue,Err(error)=>return Err(error)}}bail!("upload-retained-name-exhausted")}
fn unlink_original_if_same(retained:&RetainedUpload)->Result<()> {let name=CString::new(retained.source_name.as_bytes())?;let mut stat=std::mem::MaybeUninit::<libc::stat>::uninit();let rc=unsafe{libc::fstatat(retained.parent.as_raw_fd(),name.as_ptr(),stat.as_mut_ptr(),libc::AT_SYMLINK_NOFOLLOW)};if rc!=0{let e=io::Error::last_os_error();if e.kind()==io::ErrorKind::NotFound{return Ok(())}return Err(e.into())};let stat=unsafe{stat.assume_init()};if stat.st_dev as u64==retained.device&&stat.st_ino as u64==retained.inode{let rc=unsafe{libc::unlinkat(retained.parent.as_raw_fd(),name.as_ptr(),0)};if rc!=0{return Err(io::Error::last_os_error().into())}}Ok(())}
fn publish_retained(retained:&RetainedUpload,target:&Path)->Result<PathBuf>{let parent=open_dir(target.parent().context("invalid-destination")?)?;let name=target.file_name().and_then(|v|v.to_str()).context("invalid-destination")?;link_fd_noreplace(retained.source.as_raw_fd(),parent.as_raw_fd(),name)?;unlink_original_if_same(retained)?;let published=fs::symlink_metadata(target)?;let current=retained.source.metadata()?;if published.dev()!=current.dev()||published.ino()!=current.ino(){bail!("upload-artifact-changed")};let rc=unsafe{libc::fsync(parent.as_raw_fd())};if rc!=0{return Err(io::Error::last_os_error().into())}Ok(target.to_path_buf())}
fn reclaim_destination(retained:&RetainedUpload,requested:&Path,attempts:u64)->Result<PathBuf>{for index in 0..attempts{let candidate=upload_candidate(requested,index);match publish_retained(retained,&candidate){Ok(path)=>return Ok(path),Err(error) if mutations::is_exists_error(&error)=>continue,Err(error)=>return Err(error)}}bail!("upload-destination-contended")}

fn all_parts_ready(row:&UploadSession,root:&Path)->Result<bool>{if row.part_size==0{return Ok(false)};let expected=row.total_bytes.div_ceil(row.part_size);Ok(parallel_received(row,root)?.len() as u64==expected)}
fn register_shared_expiry(config:&Config,owner:&str,path:&str,seconds:u64)->Result<i64>{let ttl=if seconds==0{config.shared_ttl_default as u64}else{seconds};if ttl<60||ttl>config.shared_ttl_max as u64{bail!("invalid-shared-ttl")};let now=auth::now();let conn=db::open(&config.db)?;conn.execute("INSERT INTO shared_expiries(path,owner_id,expires,created) VALUES(?,?,?,?) ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id,expires=excluded.expires,created=excluded.created",params![path,owner,now+ttl as i64,now])?;Ok(now+ttl as i64)}
fn enqueue_media_index_tx(conn:&Connection,row:&UploadSession,path:&str,now:i64)->Result<()> {let suffix=Path::new(path).extension().and_then(|v|v.to_str()).unwrap_or("").to_ascii_lowercase();if !MEDIA_SUFFIXES.contains(&suffix.as_str()){return Ok(())};let enabled=conn.query_row("SELECT enabled FROM feature_flags WHERE name='media'",[],|r|r.get::<_,i64>(0)).optional()?.unwrap_or(0)!=0;if !enabled{return Ok(())};conn.execute("INSERT INTO media_index_outbox(upload_id,owner_id,scope,path,state,attempts,retry_at,created,updated) VALUES(?,?,?,?,'queued',0,0,?,?) ON CONFLICT(upload_id) DO NOTHING",params![row.id,row.owner_id,row.scope,path,now,now])?;Ok(())}

pub fn complete(config:&Config,user:&SessionUser,id:&str)->Result<(Value,bool)>{
    require_resumable(config)?;let now=auth::now();let conn=db::open(&config.db)?;let mut row=query_session(&conn,&user.id,id)?.context("upload-session-not-found")?;drop(conn);if row.state=="complete"{return Ok((json!({"v":1,"id":id,"state":"complete","path":row.final_path.unwrap_or_default()}),false))};if !matches!(row.state.as_str(),"created"|"uploading")||row.finalizing||!row.approved||row.expires<=now{bail!("upload-session-not-ready")};if user.guest&&row.scope=="shared"&&row.guest_file_verifier.is_none(){bail!("guest-file-password-required")}
    let root=auth::scope_root(config,user,&row.scope)?;let part=uploads_root(&root)?.join(format!("{id}.part"));if row.total_bytes==0&&fs::symlink_metadata(&part).is_err(){let file=open_nofollow(&part,true,true,false,true,0o660)?;file.sync_all()?;}
    if row.part_size>0{if !all_parts_ready(&row,&root)?{bail!("incomplete-upload")};let meta=fs::symlink_metadata(&part)?;if meta.file_type().is_symlink()||!meta.is_file()||meta.len()!=row.total_bytes{bail!("incomplete-upload")};row.received_bytes=row.total_bytes;}else{let meta=fs::symlink_metadata(&part)?;if row.received_bytes!=row.total_bytes||meta.file_type().is_symlink()||!meta.is_file()||meta.len()!=row.total_bytes{bail!("incomplete-upload")}}
    let retained=retain_upload_source(&part)?;if retained.size!=row.total_bytes{bail!("incomplete-upload")};let requested=paths::safe_path(&root,&row.path)?.join(paths::valid_name(&row.name)?);let preclaimed=first_free_candidate(&requested)?;let preclaimed_rel=files::rel(&preclaimed,&root)?;let lease=security::random_token(24);
    let (generation,fence)={let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;let fresh=query_session(&tx,&user.id,id)?.context("upload-session-not-found")?;if !matches!(fresh.state.as_str(),"created"|"uploading")||fresh.finalizing||!fresh.approved||fresh.expires<=auth::now(){bail!("upload-session-not-ready")};if fresh.part_size>0{tx.execute("UPDATE upload_sessions SET received_bytes=? WHERE id=?",params![fresh.total_bytes as i64,id])?;}let changed=tx.execute("UPDATE upload_sessions SET lease_token=?,lease_expires=?,lease_fence=lease_fence+1,finalizing=1,final_path=?,artifact_bytes=?,artifact_sha256=?,generation=generation+1 WHERE id=? AND owner_id=? AND generation=? AND state IN ('created','uploading') AND finalizing=0 AND (lease_token IS NULL OR lease_expires<=?)",params![lease,auth::now()+60,preclaimed_rel,retained.size as i64,retained.digest,id,user.id,fresh.generation,auth::now()])?;if changed==0{bail!("upload-lease-conflict")};let(generation,fence)=tx.query_row("SELECT generation,lease_fence FROM upload_sessions WHERE id=? AND owner_id=?",params![id,user.id],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?;tx.execute("INSERT INTO upload_publications(upload_id,owner_id,scope,target_path,source_device,source_inode,artifact_bytes,artifact_sha256,state,created,updated) VALUES(?,?,?,?,?,?,?,?,'prepared',?,?) ON CONFLICT(upload_id) DO UPDATE SET target_path=excluded.target_path,source_device=excluded.source_device,source_inode=excluded.source_inode,artifact_bytes=excluded.artifact_bytes,artifact_sha256=excluded.artifact_sha256,state='prepared',updated=excluded.updated WHERE upload_publications.state='failed'",params![id,user.id,row.scope,preclaimed_rel,retained.device as i64,retained.inode as i64,retained.size as i64,retained.digest,auth::now(),auth::now()])?;tx.commit()?;(generation,fence)};
    let published=match reclaim_destination(&retained,&requested,config.upload_publish_attempts as u64){Ok(path)=>path,Err(error)=>{let _=release_finalizer(config,id,&user.id,generation,&lease,fence);return Err(error)}};mutations::cooperative_permissions(&published)?;let published_path=files::rel(&published,&root)?;
    let mut conn=db::open(&config.db)?;let tx=conn.transaction()?;let completed=auth::now();let changed=tx.execute("UPDATE upload_sessions SET state='complete',finalizing=0,final_path=?,updated=?,lease_token=NULL,lease_expires=0 WHERE id=? AND owner_id=? AND generation=? AND lease_token=? AND lease_fence=? AND finalizing=1 AND lease_expires>? AND artifact_bytes=? AND artifact_sha256=?",params![published_path,completed,id,user.id,generation,lease,fence,completed,retained.size as i64,retained.digest])?;if changed==0{bail!("upload-state-conflict")};let changed=tx.execute("UPDATE upload_publications SET state='committed',target_path=?,updated=? WHERE upload_id=? AND state='prepared' AND source_device=? AND source_inode=?",params![published_path,completed,id,retained.device as i64,retained.inode as i64])?;if changed==0{bail!("upload-state-conflict")};if row.scope=="shared"{tx.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,?) ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id,created=excluded.created",params![published_path,user.id,completed])?;}enqueue_media_index_tx(&tx,&row,&published_path,completed)?;if let Some(rid)=row.reservation_id.as_deref(){tx.execute("DELETE FROM quota_reservations WHERE id=? AND user_id=?",params![rid,row.quota_owner_id.as_deref().unwrap_or(&row.owner_id)])?;}tx.commit()?;drop(conn);remove_parallel_state(&root,id);if row.scope=="shared"{let _=register_shared_expiry(config,&user.id,&published_path,row.retain_seconds)?;}Ok((json!({"v":1,"id":id,"state":"complete","path":published_path}),true))
}
fn release_finalizer(config:&Config,id:&str,owner:&str,generation:i64,token:&str,fence:i64)->Result<bool>{let mut conn=db::open(&config.db)?;let tx=conn.transaction()?;let now=auth::now();let changed=tx.execute("UPDATE upload_sessions SET finalizing=0,lease_token=NULL,lease_expires=0,generation=generation+1,lease_fence=lease_fence+1,updated=? WHERE id=? AND owner_id=? AND generation=? AND lease_token=? AND lease_fence=? AND finalizing=1",params![now,id,owner,generation,token,fence])?;if changed!=0{tx.execute("UPDATE upload_publications SET state='failed',updated=? WHERE upload_id=? AND state='prepared'",params![now,id])?;}tx.commit()?;Ok(changed!=0)}

pub fn cancel(config:&Config,user:&SessionUser,id:&str)->Result<Value>{require_resumable(config)?;let now=auth::now();let(row,root)={let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;let row=query_session(&tx,&user.id,id)?.filter(|r|matches!(r.state.as_str(),"created"|"uploading")).context("upload-session-not-found")?;if row.finalizing{bail!("upload-lease-conflict")};tx.execute("UPDATE upload_sessions SET state='revoked',lease_token=NULL,lease_expires=0,lease_fence=lease_fence+1,generation=generation+1,updated=? WHERE id=?",params![now,id])?;if let Some(rid)=row.reservation_id.as_deref(){tx.execute("DELETE FROM quota_reservations WHERE id=? AND user_id=?",params![rid,row.quota_owner_id.as_deref().unwrap_or(&row.owner_id)])?;}tx.commit()?;let root=auth::scope_root(config,user,&row.scope)?;(row,root)};let _=fs::remove_file(uploads_root(&root)?.join(format!("{id}.part")));remove_parallel_state(&root,id);let _=row;Ok(json!({"v":1,"cancelled":true}))}

fn artifact_identity(path:&Path)->Result<(u64,String,u64,u64)>{let file=open_nofollow(path,true,false,false,false,0)?;descriptor_identity(&file)}
fn reconcile_scope_root(config:&Config,conn:&Connection,scope:&str,owner:&str)->Result<PathBuf>{if scope=="shared"{Ok(config.root.join("shared"))}else if let Some(folder)=scope.strip_prefix("team:"){let storage:String=conn.query_row("SELECT storage FROM team_folders WHERE id=?",params![folder],|r|r.get(0))?;Ok(config.root.join("teams").join(storage))}else if let Some(uid)=scope.strip_prefix("home:"){Ok(config.root.join("homes").join(uid))}else{Ok(config.root.join("homes").join(owner))}}

pub fn reconcile_upload_sessions(config:&Config)->Result<()> {
    let now=auth::now();let mut conn=db::open(&config.db)?;let tx=conn.transaction()?;
    let finalizers={let mut stmt=tx.prepare("SELECT u.*,p.source_device,p.source_inode FROM upload_sessions u LEFT JOIN upload_publications p ON p.upload_id=u.id WHERE u.state IN ('created','uploading') AND u.finalizing=1 AND (u.lease_token IS NULL OR u.lease_expires<=?)")?;stmt.query_map(params![now],|r|Ok((session_from_row(r)?,r.get::<_,Option<i64>>("source_device")?,r.get::<_,Option<i64>>("source_inode")?)))?.collect::<rusqlite::Result<Vec<_>>>()?};
    for(row,device,inode) in finalizers{let root=reconcile_scope_root(config,&tx,&row.scope,&row.owner_id)?;let target=paths::safe_path(&root,row.final_path.as_deref().unwrap_or(""))?;let matches=if let(Ok((size,digest,dev,ino)),Some(bytes),Some(expected))=(artifact_identity(&target),row.artifact_bytes,row.artifact_sha256.as_deref()){size==bytes&&digest==expected&&device.map(|v|v as u64==dev).unwrap_or(true)&&inode.map(|v|v as u64==ino).unwrap_or(true)}else{false};if matches{let changed=tx.execute("UPDATE upload_sessions SET state='complete',lease_token=NULL,lease_expires=0,finalizing=0,updated=? WHERE id=? AND owner_id=? AND generation=? AND lease_token IS ? AND lease_fence=? AND finalizing=1 AND artifact_bytes=? AND artifact_sha256=?",params![now,row.id,row.owner_id,row.generation,row.lease_token,row.lease_fence,row.artifact_bytes.map(|v|v as i64),row.artifact_sha256])?;if changed!=0{tx.execute("UPDATE upload_publications SET state='committed',updated=? WHERE upload_id=? AND state='prepared'",params![now,row.id])?;if let Some(rid)=row.reservation_id.as_deref(){tx.execute("DELETE FROM quota_reservations WHERE id=? AND user_id=?",params![rid,row.quota_owner_id.as_deref().unwrap_or(&row.owner_id)])?;}}}else{tx.execute("UPDATE upload_sessions SET finalizing=0,lease_token=NULL,lease_expires=0,generation=generation+1,lease_fence=lease_fence+1,updated=? WHERE id=? AND finalizing=1",params![now,row.id])?;tx.execute("UPDATE upload_publications SET state='failed',updated=? WHERE upload_id=? AND state='prepared'",params![now,row.id])?;}}
    tx.execute("UPDATE upload_sessions SET state='expired',lease_token=NULL,lease_expires=0,lease_fence=lease_fence+1,generation=generation+1,updated=? WHERE state IN ('created','uploading') AND finalizing=0 AND expires<=?",params![now,now])?;tx.execute("DELETE FROM quota_reservations WHERE expires>0 AND expires<=?",params![now])?;
    let live={let mut stmt=tx.prepare("SELECT * FROM upload_sessions WHERE state IN ('created','uploading') AND expires>? AND (lease_token IS NULL OR lease_expires<=?)")?;stmt.query_map(params![now,now],session_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?};
    for row in live{let mut reservation=row.reservation_id.clone();let exists=if let Some(rid)=reservation.as_deref(){tx.query_row("SELECT 1 FROM quota_reservations WHERE id=?",params![rid],|r|r.get::<_,i64>(0)).optional()?.is_some()}else{false};if !exists{let rid=hex::encode(rand::random::<[u8;16]>());tx.execute("INSERT INTO quota_reservations(id,user_id,bytes,created,expires) VALUES(?,?,?,?,?)",params![rid,row.quota_owner_id.as_deref().unwrap_or(&row.owner_id),row.total_bytes as i64,now,row.expires])?;tx.execute("UPDATE upload_sessions SET reservation_id=? WHERE id=?",params![rid,row.id])?;reservation=Some(rid);}else if let Some(rid)=reservation.as_deref(){tx.execute("UPDATE quota_reservations SET expires=? WHERE id=?",params![row.expires,rid])?;}let root=reconcile_scope_root(config,&tx,&row.scope,&row.owner_id)?;let part=mutations::internal_dir(&root,".uploads")?.join(format!("{}.part",row.id));let actual=if row.part_size>0{if let Ok(meta)=fs::symlink_metadata(&part){if meta.file_type().is_symlink()||!meta.is_file()||meta.len()!=row.total_bytes{bail!("invalid-upload-part")}}parallel_received(&row,&root)?.iter().map(|&i|parallel_expected(&row,i).map(|v|v.1).unwrap_or(0)).sum()}else{match fs::symlink_metadata(&part){Ok(meta)=>{if meta.file_type().is_symlink()||!meta.is_file(){bail!("invalid-upload-part")};if meta.len()>row.total_bytes{let file=open_nofollow(&part,false,true,false,false,0o660)?;file.set_len(row.total_bytes)?;file.sync_all()?;row.total_bytes}else{meta.len()}},Err(e) if e.kind()==io::ErrorKind::NotFound=>0,Err(e)=>return Err(e.into())}};tx.execute("UPDATE upload_sessions SET received_bytes=?,lease_token=NULL,lease_expires=0,updated=? WHERE id=?",params![actual as i64,now,row.id])?;}
    let vault_live={let mut stmt=tx.prepare("SELECT id,user_id,reservation_id,plaintext_size,chunk_count,expires FROM encrypted_vault_items WHERE state='uploading' AND expires>?")?;stmt.query_map(params![now],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,i64>(3)?.max(0) as u64,r.get::<_,i64>(4)?.max(0) as u64,r.get::<_,i64>(5)?)))?.collect::<rusqlite::Result<Vec<_>>>()?};
    for(id,owner,reservation,plain,count,expires)in vault_live{let total=plain.checked_add(count.checked_mul(28).context("invalid-vault-size")?).context("invalid-vault-size")?;let rid=reservation.unwrap_or_else(||hex::encode(rand::random::<[u8;16]>()));tx.execute("INSERT OR IGNORE INTO quota_reservations(id,user_id,bytes,created,expires) VALUES(?,?,?,?,?)",params![rid,owner,total as i64,now,expires])?;tx.execute("UPDATE quota_reservations SET bytes=?,expires=? WHERE id=? AND user_id=?",params![total as i64,expires,rid,owner])?;tx.execute("UPDATE encrypted_vault_items SET reservation_id=? WHERE id=? AND user_id=? AND state='uploading'",params![rid,id,owner])?;}
    tx.execute("DELETE FROM quota_reservations WHERE id IN (SELECT reservation_id FROM upload_sessions WHERE state IN ('expired','revoked') AND reservation_id IS NOT NULL)",[])?;tx.execute("DELETE FROM quota_reservations WHERE id NOT IN (SELECT reservation_id FROM upload_sessions WHERE state IN ('created','uploading') AND reservation_id IS NOT NULL UNION SELECT reservation_id FROM encrypted_vault_items WHERE state='uploading' AND expires>? AND reservation_id IS NOT NULL)",params![now])?;tx.commit()?;Ok(())
}
