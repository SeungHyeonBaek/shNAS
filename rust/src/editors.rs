use crate::{auth::{self,SessionUser},config::Config,db,files,http_clients,mutations,paths,resource_limits,security};
use anyhow::{bail,Context,Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD,Engine as _};
use once_cell::sync::Lazy;
use rusqlite::{params,OptionalExtension};
use serde_json::{json,Value};
use std::{collections::{HashMap,HashSet},fs::{self,OpenOptions},io::Write,os::unix::fs::{MetadataExt,OpenOptionsExt},path::{Path,PathBuf},sync::Mutex};
use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;
use subtle::ConstantTimeEq;

static OFFICE_SOURCES:Lazy<Mutex<HashMap<String,(PathBuf,i64)>>>=Lazy::new(||Mutex::new(HashMap::new()));
fn hwp_suffixes()->HashSet<&'static str>{["hwp","hwpx"].into_iter().collect()}
fn hwp_native()->HashSet<&'static str>{["hwp","hwpx","hml"].into_iter().collect()}
fn hwp_convert()->HashSet<&'static str>{["bmp","docm","docx","dotm","dotx","epub","fb2","gif","html","htm","jpg","odt","ott","pdf","pdfa","png","rtf","txt"].into_iter().collect()}
fn text_suffixes()->HashSet<&'static str>{["txt","text","md","log","tsv","json","yml","yaml","xml","ini","conf","js","mjs","ts","py","java","c","cc","cpp","h","go","rs","rb","php","sh","css","html","htm","sql","toml"].into_iter().collect()}
fn office_types()->HashMap<&'static str,&'static str>{[("docx","word"),("doc","word"),("odt","word"),("rtf","word"),("txt","word"),("xlsx","cell"),("xls","cell"),("ods","cell"),("csv","cell"),("pptx","slide"),("ppt","slide"),("odp","slide")].into_iter().collect()}
fn office_editable()->HashSet<&'static str>{["docx","xlsx","pptx","odt","ods","odp","txt","csv","rtf"].into_iter().collect()}
fn office_save_types()->HashSet<&'static str>{["bmp","csv","doc","docm","docx","dot","dotm","dotx","djvu","epub","fb2","fodt","gif","htm","html","jpg","jpeg","odt","ods","odp","otp","ott","pdf","pdfa","png","pot","potm","potx","pps","ppsm","ppsx","ppt","pptm","pptx","rtf","txt","xls","xlsb","xlsm","xlsx","xlt","xltm","xltx","xps"].into_iter().collect()}
fn office_image_types()->HashSet<&'static str>{["bmp","gif","jpg","jpeg","png"].into_iter().collect()}
fn suffix(path:&Path)->String{path.extension().and_then(|v|v.to_str()).unwrap_or("").to_ascii_lowercase()}
fn editor_ttl()->i64{std::env::var("NAS_EDITOR_GRANT_TTL").ok().and_then(|v|v.parse().ok()).unwrap_or(3600).max(60)}
fn guest_ttl()->i64{std::env::var("NAS_GUEST_EDIT_GRANT_TTL").ok().and_then(|v|v.parse().ok()).unwrap_or(300).max(60)}
fn office_ttl()->i64{std::env::var("NAS_OFFICE_GRANT_TTL").ok().and_then(|v|v.parse().ok()).unwrap_or(3600).max(60)}
fn hwp_source_max()->u64{std::env::var("NAS_HWP_SOURCE_MAX").ok().and_then(|v|v.parse().ok()).unwrap_or(256*1024*1024)}
fn hwp_save_max()->usize{std::env::var("NAS_HWP_SAVE_MAX").ok().and_then(|v|v.parse().ok()).unwrap_or(512*1024*1024)}
fn text_max()->usize{std::env::var("NAS_TEXT_EDIT_MAX").ok().and_then(|v|v.parse().ok()).unwrap_or(4*1024*1024)}
fn office_save_max()->usize{std::env::var("NAS_OFFICE_SAVE_MAX").ok().and_then(|v|v.parse().ok()).unwrap_or(512*1024*1024)}
fn office_public()->String{std::env::var("NAS_OFFICE_PUBLIC_URL").unwrap_or_default().trim_end_matches('/').to_owned()}
// Editing is an optional capability. An installed editor app supplies the
// internal address; the environment variable remains the fallback so an
// appliance configured before the app store existed keeps editing after upgrade.
fn office_internal()->String{
    let config=crate::config::current();
    crate::apps::service_url(config.as_ref(),"documents.edit","onlyoffice",&std::env::var("NAS_OFFICE_INTERNAL_URL").unwrap_or_default()).unwrap_or_default()
}
fn callback_base()->String{std::env::var("NAS_OFFICE_CALLBACK_BASE").unwrap_or_default().trim_end_matches('/').to_owned()}
fn office_jwt_secret()->String{std::env::var("NAS_OFFICE_JWT_SECRET").unwrap_or_default()}
pub fn office_enabled()->bool{!office_internal().is_empty()&&!office_public().is_empty()&&!office_jwt_secret().is_empty()&&!callback_base().is_empty()}
fn hmac_hex(key:&[u8],data:&[u8])->String{hex::encode(security::hmac_sha256(key,data))}
fn quoted(params:&[(&str,&str)])->String{let mut s=url::form_urlencoded::Serializer::new(String::new());for(k,v)in params{s.append_pair(k,v);}s.finish()}

fn editor_grant(config:&Config,kind:&str,user:&SessionUser,scope:&str,path:&str,expires:i64,mtime_ns:i64,size:u64)->String{let payload=format!("{kind}\0{}\0{scope}\0{path}\0edit\0{expires}\0{mtime_ns}\0{size}",user.id);let mac=hmac_hex(&config.secret,format!("shnas/{kind}-grant/v1\0{payload}").as_bytes());format!("{expires}.edit.{mtime_ns}.{size}.{}",&mac[..40])}
#[derive(Clone,Copy)]pub struct EditorGrant{pub mtime_ns:i64,pub size:u64,pub expires:i64}
fn parse_editor_grant(config:&Config,kind:&str,owner:&str,scope:&str,path:&str,token:&str)->Option<EditorGrant>{let p=token.split('.').collect::<Vec<_>>();if p.len()!=5||p[1]!="edit"{return None}let expires=p[0].parse::<i64>().ok()?;let mtime=p[2].parse::<i64>().ok()?;let size=p[3].parse::<u64>().ok()?;let now=auth::now();if expires<=now||expires>now+editor_ttl()*2{return None}let payload=format!("{kind}\0{owner}\0{scope}\0{path}\0edit\0{expires}\0{mtime}\0{size}");let mac=hmac_hex(&config.secret,format!("shnas/{kind}-grant/v1\0{payload}").as_bytes());if !bool::from(mac[..40].as_bytes().ct_eq(p[4].as_bytes())){return None}Some(EditorGrant{mtime_ns:mtime,size,expires})}
fn meta_mtime_ns(m:&fs::Metadata)->i64{m.mtime().saturating_mul(1_000_000_000).saturating_add(m.mtime_nsec())}
fn supported(kind:&str,path:&Path)->bool{let ext=suffix(path);if kind=="hwp"{hwp_suffixes().contains(ext.as_str())}else{text_suffixes().contains(ext.as_str())}}
fn editor_limit(kind:&str)->usize{if kind=="hwp"{hwp_save_max()}else{text_max()}}
pub fn editor_body_limit(kind:&str)->usize{editor_limit(kind)}

pub fn editor_staging_path(config:&Config,user:&SessionUser,kind:&str,q:&HashMap<String,String>)->Result<PathBuf>{
    let owner=q.get("owner").map(String::as_str).unwrap_or("");let scope=q.get("scope").map(String::as_str).unwrap_or("home");let path=q.get("path").map(String::as_str).unwrap_or("");let token=q.get("grant").map(String::as_str).unwrap_or("");
    if owner!=user.id{bail!("forbidden")};let grant=parse_editor_grant(config,kind,owner,scope,path,token).context("forbidden")?;let root=auth::scope_root(config,user,scope)?;let target=paths::safe_path(&root,path)?;let m=fs::symlink_metadata(&target)?;
    if m.file_type().is_symlink()||!m.is_file(){bail!("not-found")};if !supported(kind,&target){bail!("unsupported-media")};if meta_mtime_ns(&m)!=grant.mtime_ns||m.len()!=grant.size{bail!("editor-conflict")};
    let uploads=mutations::internal_dir(&root,".uploads")?;Ok(uploads.join(format!("{kind}-stream-{}",security::random_token(18))))
}

fn guest_grant(config:&Config,user:&SessionUser,scope:&str,path:&str,expires:i64)->String{let payload=format!("{}\0{}\0{scope}\0{path}\0{expires}",user.id,user.sid);let mac=hmac_hex(&config.secret,format!("shNAS/guest-edit-grant/v1\0{payload}").as_bytes());format!("{expires}.{mac}")}
fn guest_grant_valid(config:&Config,user:&SessionUser,scope:&str,path:&str,token:&str)->bool{if !user.guest{return false}let p=token.split('.').collect::<Vec<_>>();if p.len()!=2{return false}let Ok(expires)=p[0].parse::<i64>()else{return false};let n=auth::now();if expires<=n||expires>n+guest_ttl()*2{return false}let expected=guest_grant(config,user,scope,path,expires);expected.as_bytes().ct_eq(token.as_bytes()).into()}
/// Authorize a guest mutation against one uploaded file or an uploaded folder.
///
/// A folder does not have a credential row of its own.  Folder deletion is
/// therefore allowed only when every regular file below it belongs to this
/// guest and has the supplied verifier.  The complete tree is collected and
/// checked before this function returns, so callers never start deleting a
/// partially authorized folder.
pub fn require_guest_file_password(config:&Config,user:&SessionUser,scope:&str,root:&Path,target:&Path,password:Option<&str>,recursive:bool)->Result<()> {
    if !user.guest{return Ok(())}
    if scope!="shared"{bail!("guest-scope-forbidden")}
    let subject=target.canonicalize()?.to_string_lossy().into_owned();
    // The file-wide budget survives a new anonymous session. A visitor cannot
    // reset guessing limits by clearing cookies or using another browser.
    if !auth::security_budget(config,"guest-file-day",&subject,100,86_400)?
        || !auth::security_budget(config,"guest-file-window",&subject,10,300)?
        || !auth::security_budget(config,"guest-file-visitor",&format!("{}\0{subject}",user.sid),5,300)? {
        bail!("guest-file-throttled")
    }
    let password=password.context("guest-file-password-required")?;
    let expected=security::guest_file_password_verifier(&config.secret,password).context("guest-file-password-invalid")?;
    let metadata=fs::symlink_metadata(target)?;
    if metadata.file_type().is_symlink(){bail!("symlink-mutation-forbidden")}

    let mut paths_to_check=Vec::new();
    if metadata.is_file(){
        paths_to_check.push(files::rel(target,root)?);
    }else if metadata.is_dir()&&recursive{
        for entry in walkdir::WalkDir::new(target).min_depth(1).follow_links(false){
            let entry=entry?;
            if entry.file_type().is_symlink(){bail!("symlink-mutation-forbidden")}
            if entry.file_type().is_file(){paths_to_check.push(files::rel(entry.path(),root)?)}
            else if !entry.file_type().is_dir(){bail!("guest-file-password-invalid")}
        }
    }else if metadata.is_dir(){
        bail!("guest-folder-forbidden")
    }else{
        bail!("guest-file-password-invalid")
    }
    // An empty directory has no durable guest ownership proof.  Letting a
    // guest remove it would allow deletion of another user's empty folder.
    if paths_to_check.is_empty(){bail!("guest-file-password-invalid")}

    let conn=db::open(&config.db)?;
    let mut statement=conn.prepare("SELECT verifier FROM guest_file_credentials WHERE owner_id=? AND path=?")?;
    for path in paths_to_check{
        let stored=statement.query_row(params![user.id,path],|row|row.get::<_,String>(0)).optional()?.context("guest-file-password-invalid")?;
        if !bool::from(stored.as_bytes().ct_eq(expected.as_bytes())){bail!("guest-file-password-invalid")}
    }
    Ok(())
}

fn guest_password_ok(config:&Config,user:&SessionUser,scope:&str,path:&str,password:&str)->Result<()> {
    let root=auth::scope_root(config,user,scope)?;
    let target=paths::safe_path(&root,path)?;
    require_guest_file_password(config,user,scope,&root,&target,Some(password),false)
}
fn inherit_guest(config:&Config,user:&SessionUser,scope:&str,src:&str,dst:&str)->Result<()> {if !user.guest{return Ok(())}if scope!="shared"{bail!("guest-scope-forbidden")};let n=auth::now();let mut conn=db::open(&config.db)?;let tx=conn.transaction()?;let verifier=tx.query_row("SELECT verifier FROM guest_file_credentials WHERE owner_id=? AND path=?",params![user.id,src],|r|r.get::<_,String>(0)).optional()?.context("guest-file-password-invalid")?;let expiry=tx.query_row("SELECT expires FROM shared_expiries WHERE owner_id=? AND path=?",params![user.id,src],|r|r.get::<_,i64>(0)).optional()?.filter(|v|*v>n).context("guest-file-password-invalid")?;tx.execute("INSERT INTO guest_file_credentials(path,owner_id,verifier,created) VALUES(?,?,?,?)",params![dst,user.id,verifier,n])?;tx.execute("INSERT INTO shared_expiries(path,owner_id,expires,created) VALUES(?,?,?,?)",params![dst,user.id,expiry,n])?;tx.commit()?;Ok(())}

fn stage_bytes(config:&Config,user:&SessionUser,scope:&str,root:&Path,target:&Path,bytes:&[u8],replace:bool,prefix:&str)->Result<()> {let old=fs::symlink_metadata(target).ok().filter(|m|m.is_file()&&!m.file_type().is_symlink()).map(|m|m.len()).unwrap_or(0);let growth=if replace{(bytes.len() as u64).saturating_sub(old)}else{bytes.len() as u64};let owner=mutations::quota_owner_id(user,scope);let reservation=mutations::check_quota(config,owner.as_deref(),root,scope,growth)?;let result=(||->Result<()>{if replace&&!user.guest&&target.exists(){let _=mutations::capture_version(config,user,scope,root,target);}let uploads=mutations::internal_dir(root,".uploads")?;let staging=uploads.join(format!("{prefix}-{}",security::random_token(18)));let mut f=OpenOptions::new().write(true).create_new(true).mode(0o660).open(&staging)?;f.write_all(bytes)?;f.sync_all()?;drop(f);if replace{fs::rename(&staging,target)?}else{mutations::rename_noreplace(&staging,target)?}mutations::cooperative_permissions(target)?;Ok(())})();mutations::release_quota(config,reservation.as_deref());result}

fn stage_file(config:&Config,user:&SessionUser,scope:&str,root:&Path,target:&Path,staging:&Path,size:u64,replace:bool)->Result<()> {
    let old=fs::symlink_metadata(target).ok().filter(|m|m.is_file()&&!m.file_type().is_symlink()).map(|m|m.len()).unwrap_or(0);let growth=if replace{size.saturating_sub(old)}else{size};let owner=mutations::quota_owner_id(user,scope);let reservation=mutations::check_quota(config,owner.as_deref(),root,scope,growth)?;
    let result=(||->Result<()>{if !staging.is_file()||staging.symlink_metadata()?.file_type().is_symlink(){bail!("invalid-editor-body")};if staging.metadata()?.len()!=size{bail!("invalid-editor-body")};if replace&&!user.guest&&target.exists(){let _=mutations::capture_version(config,user,scope,root,target);}if replace{fs::rename(staging,target)?}else{mutations::rename_noreplace(staging,target)?}mutations::cooperative_permissions(target)?;Ok(())})();
    mutations::release_quota(config,reservation.as_deref());result
}

pub fn editor_save_staged(config:&Config,user:&SessionUser,kind:&str,q:&HashMap<String,String>,staging:&Path,size:u64)->Result<Value>{
    let owner=q.get("owner").map(String::as_str).unwrap_or("");let scope=q.get("scope").map(String::as_str).unwrap_or("home");let path=q.get("path").map(String::as_str).unwrap_or("");let token=q.get("grant").map(String::as_str).unwrap_or("");if owner!=user.id{bail!("forbidden")};let grant=parse_editor_grant(config,kind,owner,scope,path,token).context("forbidden")?;
    if size>editor_limit(kind) as u64{bail!("invalid-editor-body")};if kind=="hwp"&&size==0{bail!("editor-empty-result")};let root=auth::scope_root(config,user,scope)?;mutations::require_scope_write(config,user,scope)?;mutations::require_shared_owner(config,user,scope,path,false)?;let target=paths::safe_path(&root,path)?;let m=fs::symlink_metadata(&target)?;
    if m.file_type().is_symlink()||!m.is_file(){bail!("not-found")};if !supported(kind,&target){bail!("unsupported-media")};if meta_mtime_ns(&m)!=grant.mtime_ns||m.len()!=grant.size{bail!("editor-conflict")};stage_file(config,user,scope,&root,&target,staging,size,true)?;mutations::audit_event(config,&user.id,&format!("{kind}.save"),path,json!(size))?;Ok(json!({"saved":true,"size":size}))
}

pub fn editor_session(config:&Config,user:&SessionUser,kind:&str,body:&Value)->Result<Value>{if body.get("v").and_then(Value::as_i64)!=Some(1){bail!("invalid-editor-dto")};let scope=body.get("scope").and_then(Value::as_str).unwrap_or("home");let relative=body.get("path").and_then(Value::as_str).unwrap_or("");let root=auth::scope_root(config,user,scope)?;mutations::require_scope_write(config,user,scope)?;let source=paths::safe_path(&root,relative)?;let m=fs::symlink_metadata(&source)?;if m.file_type().is_symlink()||!m.is_file(){bail!("not-found")};if !supported(kind,&source){bail!("unsupported-media")};mutations::require_shared_owner(config,user,scope,relative,false)?;if user.guest&&!guest_grant_valid(config,user,scope,relative,body.get("guest_edit_grant").and_then(Value::as_str).unwrap_or("")){bail!("guest-file-password-invalid")};if m.len()>editor_limit(kind) as u64{bail!("editor-source-too-large")};let expires=auth::now()+editor_ttl();let mtime=meta_mtime_ns(&m);let grant=editor_grant(config,kind,user,scope,relative,expires,mtime,m.len());let endpoint=if kind=="hwp"{"hwp"}else{"text"};let query=quoted(&[("owner",&user.id),("scope",scope),("path",relative),("grant",&grant)]);let mut out=json!({"v":1,"kind":kind,"file_name":source.file_name().and_then(|v|v.to_str()).unwrap_or(""),"grant":grant,"expires":expires,"size":m.len(),"mtime_ns":mtime,"content_url":format!("/api/v2/files/{endpoint}-content?{query}"),"save_url":format!("/api/v2/files/{endpoint}-save?{query}"),"save_as_url":format!("/api/v2/files/{endpoint}-save-as?{query}")});if kind=="hwp"{out["format"]=json!(if suffix(&source)=="hwpx"{"hwpx"}else{"hwp"});out["studio_url"]=json!("/assets/vendor/rhwp/index.html")}else{out["encoding"]=json!("utf-8")};mutations::audit_event(config,&user.id,&format!("{kind}.session"),relative,json!("edit"))?;Ok(out)}
pub fn editor_content(config:&Config,user:&SessionUser,kind:&str,q:&HashMap<String,String>)->Result<(PathBuf,String)>{let owner=q.get("owner").map(String::as_str).unwrap_or("");let scope=q.get("scope").map(String::as_str).unwrap_or("home");let path=q.get("path").map(String::as_str).unwrap_or("");let token=q.get("grant").map(String::as_str).unwrap_or("");if owner!=user.id{bail!("forbidden")};let grant=parse_editor_grant(config,kind,owner,scope,path,token).context("forbidden")?;let root=auth::scope_root(config,user,scope)?;let source=paths::safe_path(&root,path)?;let m=fs::symlink_metadata(&source)?;if m.file_type().is_symlink()||!m.is_file(){bail!("not-found")};if !supported(kind,&source){bail!("unsupported-media")};if meta_mtime_ns(&m)!=grant.mtime_ns||m.len()!=grant.size{bail!("editor-conflict")};if m.len()>editor_limit(kind) as u64{bail!("editor-source-too-large")};Ok((source.clone(),source.file_name().and_then(|v|v.to_str()).unwrap_or("file").to_owned()))}
pub fn editor_save(config:&Config,user:&SessionUser,kind:&str,q:&HashMap<String,String>,payload:&[u8])->Result<Value>{let owner=q.get("owner").map(String::as_str).unwrap_or("");let scope=q.get("scope").map(String::as_str).unwrap_or("home");let path=q.get("path").map(String::as_str).unwrap_or("");let token=q.get("grant").map(String::as_str).unwrap_or("");if owner!=user.id{bail!("forbidden")};let grant=parse_editor_grant(config,kind,owner,scope,path,token).context("forbidden")?;if payload.len()>editor_limit(kind){bail!("invalid-editor-body")};if kind=="hwp"&&payload.is_empty(){bail!("editor-empty-result")};if kind=="text"&&std::str::from_utf8(payload).is_err(){bail!("invalid-text-encoding")};let root=auth::scope_root(config,user,scope)?;mutations::require_scope_write(config,user,scope)?;mutations::require_shared_owner(config,user,scope,path,false)?;let target=paths::safe_path(&root,path)?;let m=fs::symlink_metadata(&target)?;if m.file_type().is_symlink()||!m.is_file(){bail!("not-found")};if !supported(kind,&target){bail!("unsupported-media")};if meta_mtime_ns(&m)!=grant.mtime_ns||m.len()!=grant.size{bail!("editor-conflict")};stage_bytes(config,user,scope,&root,&target,payload,true,kind)?;mutations::audit_event(config,&user.id,&format!("{kind}.save"),path,json!(payload.len()))?;Ok(json!({"saved":true,"size":payload.len()}))}

pub async fn editor_save_as(config:&Config,user:&SessionUser,kind:&str,q:&HashMap<String,String>,mut payload:Vec<u8>)->Result<Value>{let owner=q.get("owner").map(String::as_str).unwrap_or("");let scope=q.get("scope").map(String::as_str).unwrap_or("home");let src=q.get("path").map(String::as_str).unwrap_or("");let token=q.get("grant").map(String::as_str).unwrap_or("");if owner!=user.id||parse_editor_grant(config,kind,owner,scope,src,token).is_none(){bail!("forbidden")};let root=auth::scope_root(config,user,scope)?;mutations::require_scope_write(config,user,scope)?;mutations::require_shared_owner(config,user,scope,src,false)?;let target=paths::safe_path(&root,src)?;if !target.is_file()||target.symlink_metadata()?.file_type().is_symlink()||!supported(kind,&target){bail!("unsupported-media")};let mut name=q.get("name").map(|v|v.trim().to_owned()).unwrap_or_default();let requested=q.get("format").map(|v|v.trim_start_matches('.').to_ascii_lowercase()).unwrap_or_default();if name.is_empty(){bail!("invalid-save-as-name")};if Path::new(&name).extension().is_none(){let default_ext=suffix(&target);let chosen=if requested.is_empty(){default_ext.as_str()}else{requested.as_str()};name.push('.');name.push_str(chosen)}paths::valid_name(&name)?;let out=suffix(Path::new(&name));if !requested.is_empty()&&out!=requested{bail!("invalid-save-as-name")};if kind=="hwp"&&!hwp_native().contains(out.as_str())&&!hwp_convert().contains(out.as_str()){bail!("invalid-save-as-name")};if kind=="text"&&!text_suffixes().contains(out.as_str()){bail!("invalid-save-as-name")};if payload.len()>editor_limit(kind){bail!("invalid-editor-body")};if kind=="hwp"&&payload.is_empty(){bail!("editor-empty-result")};if kind=="text"&&std::str::from_utf8(&payload).is_err(){bail!("invalid-text-encoding")};if kind=="hwp"&&!hwp_native().contains(out.as_str()){payload=office_convert_bytes(config,&payload,&suffix(&target),&out,&name).await?}let dir=paths::safe_path(&root,q.get("directory").map(String::as_str).unwrap_or(""))?;if !dir.is_dir()||dir.symlink_metadata()?.file_type().is_symlink(){bail!("invalid-save-as-path")};let destination=dir.join(&name);stage_bytes(config,user,scope,&root,&destination,&payload,false,&format!("{kind}-copy"))?;let relative=files::rel(&destination,&root)?;if scope=="shared"{if user.guest{inherit_guest(config,user,scope,src,&relative)?}else{mutations::register_shared_owner(config,&user.id,&relative)?}}mutations::audit_event(config,&user.id,&format!("{kind}.save_as"),&relative,json!(payload.len()))?;Ok(json!({"saved":true,"size":payload.len(),"path":relative}))}

pub async fn editor_save_as_staged(config:&Config,user:&SessionUser,kind:&str,q:&HashMap<String,String>,staging:PathBuf,size:u64)->Result<Value>{let owner=q.get("owner").map(String::as_str).unwrap_or("");let scope=q.get("scope").map(String::as_str).unwrap_or("home");let src=q.get("path").map(String::as_str).unwrap_or("");let token=q.get("grant").map(String::as_str).unwrap_or("");if owner!=user.id||parse_editor_grant(config,kind,owner,scope,src,token).is_none(){bail!("forbidden")};if size>editor_limit(kind) as u64||size==0{bail!("invalid-editor-body")};let root=auth::scope_root(config,user,scope)?;mutations::require_scope_write(config,user,scope)?;mutations::require_shared_owner(config,user,scope,src,false)?;let target=paths::safe_path(&root,src)?;if !target.is_file()||target.symlink_metadata()?.file_type().is_symlink()||!supported(kind,&target){bail!("unsupported-media")};let mut name=q.get("name").map(|v|v.trim().to_owned()).unwrap_or_default();let requested=q.get("format").map(|v|v.trim_start_matches('.').to_ascii_lowercase()).unwrap_or_default();if name.is_empty(){bail!("invalid-save-as-name")};if Path::new(&name).extension().is_none(){let default_ext=suffix(&target);let chosen=if requested.is_empty(){default_ext.as_str()}else{requested.as_str()};name.push('.');name.push_str(chosen)}paths::valid_name(&name)?;let out=suffix(Path::new(&name));if !requested.is_empty()&&out!=requested{bail!("invalid-save-as-name")};if kind=="hwp"&&!hwp_native().contains(out.as_str())&&!hwp_convert().contains(out.as_str()){bail!("invalid-save-as-name")};if kind!="hwp"{bail!("invalid-editor-body")};let dir=paths::safe_path(&root,q.get("directory").map(String::as_str).unwrap_or(""))?;if !dir.is_dir()||dir.symlink_metadata()?.file_type().is_symlink(){bail!("invalid-save-as-path")};let destination=dir.join(&name);let (final_stage,final_size)=if hwp_native().contains(out.as_str()){(staging,size)}else{let uploads=mutations::internal_dir(&root,".uploads")?;office_convert_file(config,staging,&suffix(&target),&out,&name,&uploads).await?};stage_file(config,user,scope,&root,&destination,&final_stage,final_size,false)?;let relative=files::rel(&destination,&root)?;if scope=="shared"{if user.guest{inherit_guest(config,user,scope,src,&relative)?}else{mutations::register_shared_owner(config,&user.id,&relative)?}}mutations::audit_event(config,&user.id,"hwp.save_as",&relative,json!(final_size))?;Ok(json!({"saved":true,"size":final_size,"path":relative}))}


pub fn guest_edit(config:&Config,user:&SessionUser,body:&Value,password:&str)->Result<Value>{if !user.guest{bail!("guest-scope-forbidden")};if body.get("v").and_then(Value::as_i64)!=Some(1){bail!("invalid-editor-dto")};let scope=body.get("scope").and_then(Value::as_str).unwrap_or("shared");let path=body.get("path").and_then(Value::as_str).unwrap_or("");let root=auth::scope_root(config,user,scope)?;let source=paths::safe_path(&root,path)?;let m=fs::symlink_metadata(&source)?;if m.file_type().is_symlink()||!m.is_file(){bail!("not-found")};guest_password_ok(config,user,scope,path,password)?;let ext=suffix(&source);if !office_editable().contains(ext.as_str())&&!hwp_suffixes().contains(ext.as_str())&&!text_suffixes().contains(ext.as_str()){bail!("unsupported-media")};let expires=auth::now()+guest_ttl();Ok(json!({"v":1,"grant":guest_grant(config,user,scope,path,expires),"expires":expires}))}

fn office_grant(config:&Config,owner:&str,scope:&str,path:&str,expires:i64,mode:&str)->String{let payload=format!("{owner}\0{scope}\0{path}\0{mode}\0{expires}");let mac=hmac_hex(&config.secret,format!("shnas/office-grant/v1\0{payload}").as_bytes());format!("{expires}.{mode}.{}",&mac[..40])}
fn office_grant_valid(config:&Config,owner:&str,scope:&str,path:&str,token:&str)->Option<String>{let p=token.split('.').collect::<Vec<_>>();if p.len()!=3||!matches!(p[1],"edit"|"view"){return None}let expires=p[0].parse::<i64>().ok()?;let n=auth::now();if expires<=n||expires>n+office_ttl()*2{return None}let expected=office_grant(config,owner,scope,path,expires,p[1]);if !bool::from(expected.as_bytes().ct_eq(token.as_bytes())){return None}Some(p[1].to_owned())}
fn office_key(scope:&str,path:&str,mtime:i64,size:u64)->String{let raw=format!("shnas/office-key/v2\0{scope}\0{path}\0{mtime}\0{size}");hex::encode(security::sha256(raw.as_bytes()))[..32].to_owned()}
fn jwt(payload:&Value)->Result<String>{let secret=office_jwt_secret();if secret.is_empty(){bail!("office-disabled")};let head=URL_SAFE_NO_PAD.encode(serde_json::to_vec(&json!({"alg":"HS256","typ":"JWT"}))?);let body=URL_SAFE_NO_PAD.encode(serde_json::to_vec(payload)?);let signing=format!("{head}.{body}");let sig=URL_SAFE_NO_PAD.encode(security::hmac_sha256(secret.as_bytes(),signing.as_bytes()));Ok(format!("{signing}.{sig}"))}
fn jwt_payload(token:&str)->Option<Value>{let p=token.split('.').collect::<Vec<_>>();if p.len()!=3{return None}let secret=office_jwt_secret();let signing=format!("{}.{}",p[0],p[1]);let sig=URL_SAFE_NO_PAD.encode(security::hmac_sha256(secret.as_bytes(),signing.as_bytes()));if !bool::from(sig.as_bytes().ct_eq(p[2].as_bytes())){return None}serde_json::from_slice(&URL_SAFE_NO_PAD.decode(p[1]).ok()?).ok()}
fn load_user(config:&Config,id:&str)->Result<SessionUser>{let conn=db::open(&config.db)?;conn.query_row("SELECT id,username,role,state,quota_bytes,must_change_password,session_epoch,guest,created,COALESCE(password_changed,0),COALESCE(privacy_mode,0),COALESCE(display_name,''),COALESCE(email,''),COALESCE(timezone,''),COALESCE(locale,'') FROM users WHERE id=? AND state NOT IN ('disabled','retired')",params![id],|r|Ok(SessionUser{id:r.get(0)?,username:r.get(1)?,role:r.get(2)?,state:r.get(3)?,quota_bytes:r.get(4)?,must_change_password:r.get::<_,i64>(5)?!=0,session_epoch:r.get(6)?,guest:r.get::<_,i64>(7)?!=0,created:r.get(8)?,password_changed:r.get(9)?,privacy_mode:r.get::<_,i64>(10)?!=0,display_name:r.get(11)?,email:r.get(12)?,timezone:r.get(13)?,locale:r.get(14)?,csrf:String::new(),sid:String::new(),restricted:false,device_id:String::new()})).map_err(Into::into)}

pub fn office_session(config:&Config,user:&SessionUser,body:&Value)->Result<Value>{if !office_enabled(){bail!("office-disabled")};if body.get("v").and_then(Value::as_i64)!=Some(1){bail!("invalid-office-dto")};let scope=body.get("scope").and_then(Value::as_str).unwrap_or("home");let path=body.get("path").and_then(Value::as_str).unwrap_or("");let mode=body.get("mode").and_then(Value::as_str).unwrap_or("edit");if !matches!(mode,"edit"|"view"){bail!("invalid-office-dto")};let lang=match body.get("lang").and_then(Value::as_str).unwrap_or("en"){"ko"=>"ko",_=>"en"};let root=auth::scope_root(config,user,scope)?;let source=paths::safe_path(&root,path)?;let m=fs::symlink_metadata(&source)?;if m.file_type().is_symlink()||!m.is_file(){bail!("not-found")};let ext=suffix(&source);let kind=*office_types().get(ext.as_str()).context("unsupported-media")?;if mode=="edit"{if !office_editable().contains(ext.as_str()){bail!("unsupported-media")};mutations::require_scope_write(config,user,scope)?;mutations::require_shared_owner(config,user,scope,path,false)?;if user.guest&&!guest_grant_valid(config,user,scope,path,body.get("guest_edit_grant").and_then(Value::as_str).unwrap_or("")){bail!("guest-file-password-invalid")}}let expires=auth::now()+office_ttl();let resource_key=format!("{}\0{}\0{}",user.id,scope,path);let _=resource_limits::hold(config,resource_limits::OFFICE,&resource_key,resource_limits::office_request_bytes(m.len(),false),office_ttl()+300);let grant=office_grant(config,&user.id,scope,path,expires,mode);let key=office_key(scope,path,meta_mtime_ns(&m),m.len());let base=if callback_base().is_empty(){office_public()}else{callback_base()};let query=quoted(&[("owner",&user.id),("scope",scope),("path",path),("grant",&grant)]);let fetch=format!("{base}/api/v2/files/office-content?{query}");let callback=format!("{base}/api/v2/files/office-callback?{query}");let mut cfg=json!({"document":{"fileType":ext,"key":key,"title":source.file_name().and_then(|v|v.to_str()).unwrap_or("file"),"url":fetch,"permissions":{"edit":mode=="edit","download":true,"print":true}},"documentType":kind,"editorConfig":{"mode":mode,"lang":lang,"callbackUrl":callback,"user":{"id":user.id,"name":user.username},"customization":{"autosave":true,"forcesave":true}}});cfg["token"]=json!(jwt(&cfg)?);mutations::audit_event(config,&user.id,"office.session",path,json!(mode))?;let save_query=quoted(&[("owner",&user.id),("scope",scope),("path",path),("grant",&grant)]);Ok(json!({"v":1,"server":office_public(),"key":key,"mode":mode,"expires":expires,"save_as_url":format!("/api/v2/files/office-save-as?{save_query}"),"convert_save_url":format!("/api/v2/files/office-convert-save?{save_query}"),"config":cfg}))}
pub fn office_content(config:&Config,q:&HashMap<String,String>)->Result<(PathBuf,String)>{if !office_enabled(){bail!("office-disabled")};let owner=q.get("owner").map(String::as_str).unwrap_or("");let scope=q.get("scope").map(String::as_str).unwrap_or("home");let path=q.get("path").map(String::as_str).unwrap_or("");if office_grant_valid(config,owner,scope,path,q.get("grant").map(String::as_str).unwrap_or("")).is_none(){bail!("forbidden")};let user=load_user(config,owner)?;let root=auth::scope_root(config,&user,scope)?;let source=paths::safe_path(&root,path)?;let m=fs::symlink_metadata(&source)?;if m.file_type().is_symlink()||!m.is_file(){bail!("not-found")};Ok((source.clone(),source.file_name().and_then(|v|v.to_str()).unwrap_or("file").to_owned()))}

async fn fetch_result(url:&str)->Result<Vec<u8>>{let parsed=url::Url::parse(url).map_err(|_|anyhow::anyhow!("office-bad-result-url"))?;if !matches!(parsed.scheme(),"http"|"https"){bail!("office-bad-result-url")};let allowed=[office_internal(),office_public()].into_iter().filter(|v|!v.is_empty()).filter_map(|v|url::Url::parse(&v).ok()).any(|u|u.host_str()==parsed.host_str()&&u.port_or_known_default()==parsed.port_or_known_default());if !allowed{bail!("office-bad-result-url")};let res=http_clients::office().get(parsed).timeout(std::time::Duration::from_secs(60)).send().await?;if !res.status().is_success(){bail!("office-unreachable")};let bytes=res.bytes().await?;if bytes.is_empty(){bail!("office-empty-result")};if bytes.len()>office_save_max(){bail!("office-result-too-large")};Ok(bytes.to_vec())}
pub async fn office_callback(config:&Config,q:&HashMap<String,String>,headers:&axum::http::HeaderMap,body:&Value)->Result<Value>{if !office_enabled(){bail!("office-disabled")};let owner=q.get("owner").map(String::as_str).unwrap_or("");let scope=q.get("scope").map(String::as_str).unwrap_or("home");let path=q.get("path").map(String::as_str).unwrap_or("");if office_grant_valid(config,owner,scope,path,q.get("grant").map(String::as_str).unwrap_or("" )).as_deref()!=Some("edit"){bail!("forbidden")};let token=body.get("token").and_then(Value::as_str).or_else(||headers.get("authorization").and_then(|v|v.to_str().ok()).and_then(|v|v.strip_prefix("Bearer "))).context("forbidden")?;let claims=jwt_payload(token).context("forbidden")?;let data=claims.get("payload").filter(|v|v.is_object()).unwrap_or(&claims);let status=data.get("status").and_then(Value::as_i64).unwrap_or(0);let resource_key=format!("{}\0{}\0{}",owner,scope,path);if status==4{resource_limits::release_hold(config,resource_limits::OFFICE,&resource_key);return Ok(json!({"error":0}))}if status==1{let _=resource_limits::renew_hold(config,resource_limits::OFFICE,&resource_key,office_ttl()+300);return Ok(json!({"error":0}))}if !matches!(status,2|6){return Ok(json!({"error":0}))}let url=data.get("url").and_then(Value::as_str).context("invalid-office-callback")?;let user=load_user(config,owner)?;let root=auth::scope_root(config,&user,scope)?;mutations::require_scope_write(config,&user,scope)?;mutations::require_shared_owner(config,&user,scope,path,false)?;let target=paths::safe_path(&root,path)?;if !target.is_file()||target.symlink_metadata()?.file_type().is_symlink(){bail!("not-found")};let edited=fetch_result(url).await?;stage_bytes(config,&user,scope,&root,&target,&edited,true,"office")?;mutations::audit_event(config,&user.id,"office.save",path,json!(status))?;if status==2{resource_limits::release_hold(config,resource_limits::OFFICE,&resource_key)}else{let _=resource_limits::renew_hold(config,resource_limits::OFFICE,&resource_key,office_ttl()+300);}Ok(json!({"error":0}))}

fn source_root()->PathBuf{PathBuf::from(std::env::var("NAS_OFFICE_SOURCE_ROOT").unwrap_or_else(|_|"/tmp/shnas-office-source".into()))}
fn source_sig(config:&Config,id:&str,expires:i64)->String{let mac=hmac_hex(&config.secret,format!("shnas/office-source/v1\0{id}\0{expires}").as_bytes());mac[..40].to_owned()}
fn publish_source_path(config:&Config,path:PathBuf,ext:&str)->Result<(String,String)>{if !path.is_file()||path.metadata()?.len()==0{bail!("office-empty-source")};if !matches!(ext,"hwp"|"hwpx"|"pdf"){bail!("office-invalid-source-type")};let id=security::random_token(24);let expires=auth::now()+600;let mut map=OFFICE_SOURCES.lock().unwrap();let n=auth::now();map.retain(|_,(p,e)|{if *e<=n{let _=fs::remove_file(p);false}else{true}});map.insert(id.clone(),(path,expires));let token=format!("{expires}.{id}.{}",source_sig(config,&id,expires));let base=if callback_base().is_empty(){"http://web:8080".to_owned()}else{callback_base()};Ok((id,format!("{base}/api/v2/files/office-source?token={}",urlencoding::encode(&token))))}
fn publish_source(config:&Config,payload:&[u8],ext:&str)->Result<(String,String)>{if payload.is_empty(){bail!("office-empty-source")};let root=source_root();fs::create_dir_all(&root)?;let path=root.join(format!("source-{}.{}",security::random_token(18),ext));let mut f=OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;f.write_all(payload)?;f.sync_all()?;publish_source_path(config,path,ext)}
pub fn office_source(config:&Config,token:&str)->Result<(PathBuf,String)>{let p=token.split('.').collect::<Vec<_>>();if p.len()!=3{bail!("office-source-expired")};let expires=p[0].parse::<i64>().map_err(|_|anyhow::anyhow!("office-source-expired"))?;let id=p[1];if expires<=auth::now()||!bool::from(source_sig(config,id,expires).as_bytes().ct_eq(p[2].as_bytes())){bail!("office-source-expired")};let map=OFFICE_SOURCES.lock().unwrap();let(path,e)=map.get(id).filter(|(_,e)|*e==expires).context("office-source-expired")?;if !path.is_file(){bail!("office-source-expired")};Ok((path.clone(),path.file_name().and_then(|v|v.to_str()).unwrap_or("source").to_owned()))}
fn remove_source(id:&str){if let Some((p,_))=OFFICE_SOURCES.lock().unwrap().remove(id){let _=fs::remove_file(p);}}
async fn fetch_result_file(url:&str,dir:&Path)->Result<(PathBuf,u64)>{let parsed=url::Url::parse(url).map_err(|_|anyhow::anyhow!("office-bad-result-url"))?;if !matches!(parsed.scheme(),"http"|"https"){bail!("office-bad-result-url")};let allowed=[office_internal(),office_public()].into_iter().filter(|v|!v.is_empty()).filter_map(|v|url::Url::parse(&v).ok()).any(|u|u.host_str()==parsed.host_str()&&u.port_or_known_default()==parsed.port_or_known_default());if !allowed{bail!("office-bad-result-url")};let res=http_clients::office().get(parsed).timeout(std::time::Duration::from_secs(120)).send().await?;if !res.status().is_success(){bail!("office-unreachable")};let max=office_save_max() as u64;let path=dir.join(format!("office-result-{}",security::random_token(18)));let mut out=tokio::fs::OpenOptions::new().write(true).create_new(true).open(&path).await?;let mut stream=res.bytes_stream();let mut total=0u64;while let Some(chunk)=stream.next().await{let chunk=chunk?;total=total.saturating_add(chunk.len() as u64);if total>max{let _=tokio::fs::remove_file(&path).await;bail!("office-result-too-large")};out.write_all(&chunk).await?}out.flush().await?;out.sync_all().await?;drop(out);if total==0{let _=tokio::fs::remove_file(&path).await;bail!("office-empty-result")};Ok((path,total))}

pub async fn office_convert_file(config:&Config,source:PathBuf,source_type:&str,output_type:&str,title:&str,output_dir:&Path)->Result<(PathBuf,u64)>{if !office_enabled(){bail!("office-disabled")};let src=source_type.trim_start_matches('.').to_ascii_lowercase();let out=output_type.trim_start_matches('.').to_ascii_lowercase();if !matches!(src.as_str(),"hwp"|"hwpx"|"pdf")||!office_save_types().contains(out.as_str()){bail!("office-invalid-output-type")};let size=source.metadata()?.len();let _memory_lease=resource_limits::acquire(config,resource_limits::OFFICE,resource_limits::office_request_bytes(size,true),420).await.ok();let(id,url)=publish_source_path(config,source,&src)?;let key=hex::encode(rand::random::<[u8;16]>());let mut body=json!({"async":false,"filetype":src,"key":key,"outputtype":if out=="jpeg"{"jpg"}else{&out},"title":title.chars().take(255).collect::<String>(),"url":url});if office_image_types().contains(out.as_str()){body["thumbnail"]=json!({"aspect":2,"first":true,"height":2400,"width":2400})}body["token"]=json!(jwt(&body)?);let endpoint=format!("{}/converter?shardkey={}",office_internal(),urlencoding::encode(&key));let result=async{let res=http_clients::office().post(endpoint).json(&body).timeout(std::time::Duration::from_secs(std::env::var("NAS_OFFICE_CONVERSION_TIMEOUT").ok().and_then(|v|v.parse().ok()).unwrap_or(300))).send().await?;if !res.status().is_success(){bail!("office-convert-failed")};let v:Value=res.json().await?;if v.get("error").and_then(Value::as_i64).unwrap_or(0)!=0{bail!("office-convert-error")};if v.get("endConvert").and_then(Value::as_bool)!=Some(true){bail!("office-convert-timeout")};fetch_result_file(v.get("fileUrl").and_then(Value::as_str).context("office-convert-invalid-result")?,output_dir).await}.await;remove_source(&id);result}

pub async fn office_convert_bytes(config:&Config,payload:&[u8],source_type:&str,output_type:&str,title:&str)->Result<Vec<u8>>{if !office_enabled(){bail!("office-disabled")};let src=source_type.trim_start_matches('.').to_ascii_lowercase();let out=output_type.trim_start_matches('.').to_ascii_lowercase();if !matches!(src.as_str(),"hwp"|"hwpx"|"pdf")||!office_save_types().contains(out.as_str()){bail!("office-invalid-output-type")};let _memory_lease=resource_limits::acquire(config,resource_limits::OFFICE,resource_limits::office_request_bytes(payload.len() as u64,true),420).await.ok();let(id,url)=publish_source(config,payload,&src)?;let key=hex::encode(rand::random::<[u8;16]>());let mut body=json!({"async":false,"filetype":src,"key":key,"outputtype":if out=="jpeg"{"jpg"}else{&out},"title":title.chars().take(255).collect::<String>(),"url":url});if office_image_types().contains(out.as_str()){body["thumbnail"]=json!({"aspect":2,"first":true,"height":2400,"width":2400})}body["token"]=json!(jwt(&body)?);let endpoint=format!("{}/converter?shardkey={}",office_internal(),urlencoding::encode(&key));let result=async{let res=http_clients::office().post(endpoint).json(&body).timeout(std::time::Duration::from_secs(std::env::var("NAS_OFFICE_CONVERSION_TIMEOUT").ok().and_then(|v|v.parse().ok()).unwrap_or(300))).send().await?;if !res.status().is_success(){bail!("office-convert-failed")};let v:Value=res.json().await?;if v.get("error").and_then(Value::as_i64).unwrap_or(0)!=0{bail!("office-convert-error")};if v.get("endConvert").and_then(Value::as_bool)!=Some(true){bail!("office-convert-timeout")};fetch_result(v.get("fileUrl").and_then(Value::as_str).context("office-convert-invalid-result")?).await}.await;remove_source(&id);result}

pub async fn office_save_as(config:&Config,user:&SessionUser,q:&HashMap<String,String>,body:&Value)->Result<Value>{let owner=q.get("owner").map(String::as_str).unwrap_or("");let scope=q.get("scope").map(String::as_str).unwrap_or("home");let src=q.get("path").map(String::as_str).unwrap_or("");if owner!=user.id||office_grant_valid(config,owner,scope,src,q.get("grant").map(String::as_str).unwrap_or("")).as_deref()!=Some("edit"){bail!("forbidden")};let root=auth::scope_root(config,user,scope)?;mutations::require_scope_write(config,user,scope)?;mutations::require_shared_owner(config,user,scope,src,false)?;let original=paths::safe_path(&root,src)?;if !original.is_file()||!office_editable().contains(suffix(&original).as_str()){bail!("unsupported-media")};let name=body.get("name").and_then(Value::as_str).map(str::trim).filter(|v|!v.is_empty()).context("invalid-office-save-as")?;paths::valid_name(name)?;let typ=body.get("file_type").and_then(Value::as_str).unwrap_or("").trim_start_matches('.').to_ascii_lowercase();if suffix(Path::new(name))!=typ||!office_save_types().contains(typ.as_str()){bail!("invalid-save-as-name")};let url=body.get("source_url").and_then(Value::as_str).context("invalid-office-save-as")?;let payload=fetch_result(url).await?;let dir=paths::safe_path(&root,body.get("directory").and_then(Value::as_str).unwrap_or(""))?;if !dir.is_dir()||dir.symlink_metadata()?.file_type().is_symlink(){bail!("invalid-save-as-path")};let dst=dir.join(name);stage_bytes(config,user,scope,&root,&dst,&payload,false,"office-copy")?;let relative=files::rel(&dst,&root)?;if scope=="shared"{if user.guest{inherit_guest(config,user,scope,src,&relative)?}else{mutations::register_shared_owner(config,&user.id,&relative)?}}Ok(json!({"saved":true,"size":payload.len(),"path":relative}))}
pub async fn office_convert_save(config:&Config,user:&SessionUser,q:&HashMap<String,String>,body:&Value)->Result<Value>{let owner=q.get("owner").map(String::as_str).unwrap_or("");let scope=q.get("scope").map(String::as_str).unwrap_or("home");let src=q.get("path").map(String::as_str).unwrap_or("");if owner!=user.id||office_grant_valid(config,owner,scope,src,q.get("grant").map(String::as_str).unwrap_or("")).as_deref()!=Some("edit"){bail!("forbidden")};let root=auth::scope_root(config,user,scope)?;mutations::require_scope_write(config,user,scope)?;mutations::require_shared_owner(config,user,scope,src,false)?;let name=body.get("name").and_then(Value::as_str).map(str::trim).filter(|v|!v.is_empty()).context("invalid-office-convert")?;paths::valid_name(name)?;let out=body.get("file_type").and_then(Value::as_str).unwrap_or("").trim_start_matches('.').to_ascii_lowercase();let source_type=body.get("source_type").and_then(Value::as_str).unwrap_or("pdf").trim_start_matches('.').to_ascii_lowercase();if source_type!="pdf"||suffix(Path::new(name))!=out||!office_image_types().contains(out.as_str()){bail!("invalid-save-as-name")};let source=fetch_result(body.get("source_url").and_then(Value::as_str).context("invalid-office-convert")?).await?;let payload=office_convert_bytes(config,&source,&source_type,&out,name).await?;let dir=paths::safe_path(&root,body.get("directory").and_then(Value::as_str).unwrap_or(""))?;if !dir.is_dir(){bail!("invalid-save-as-path")};let dst=dir.join(name);stage_bytes(config,user,scope,&root,&dst,&payload,false,"office-image-copy")?;let relative=files::rel(&dst,&root)?;if scope=="shared"{if user.guest{inherit_guest(config,user,scope,src,&relative)?}else{mutations::register_shared_owner(config,&user.id,&relative)?}}Ok(json!({"saved":true,"size":payload.len(),"path":relative}))}

#[cfg(test)]
mod tests{
    use super::*;
    use std::{net::IpAddr,sync::Arc};

    fn test_config(root:&Path)->Config{Config{
        root:root.to_path_buf(),db:root.join(".shnas.db"),static_root:root.join("web"),host:"127.0.0.1".parse::<IpAddr>().unwrap(),port:0,
        secret:Arc::new(b"guest-password-test-secret".to_vec()),session_ttl:3600,device_ttl:86400,max_upload:1024*1024,
        default_quota_admin:0,default_quota_user:0,total_quota_bytes:0,trusted_proxies:Arc::new(Vec::new()),bootstrap_token:Arc::new(String::new()),
        totp_keyring:Arc::new(String::new()),totp_active_version:1,password_max_age:0,trash_ttl_days:30,version_keep:10,version_ttl_days:90,
        shared_ttl_max:86400,shared_ttl_default:1800,upload_publish_attempts:8,upload_public_base:Arc::new(String::new()),share_unlock_ttl:1800,
        share_rate_limit:5,share_failed_max_keys:100,oidc:None,ldap:None,
    }}

    fn guest(id:&str)->SessionUser{SessionUser{
        id:id.into(),username:id.into(),role:"user".into(),state:"active".into(),quota_bytes:0,must_change_password:false,session_epoch:0,
        guest:true,created:1,password_changed:1,privacy_mode:false,csrf:String::new(),sid:"guest-session".into(),restricted:false,
        device_id:String::new(),display_name:String::new(),email:String::new(),timezone:String::new(),locale:String::new(),
    }}

    fn setup()->(tempfile::TempDir,Config,SessionUser,SessionUser){
        let temporary=tempfile::tempdir().unwrap();
        let root=temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let config=test_config(&root);
        db::initialize(&config).unwrap();
        let conn=db::open(&config.db).unwrap();
        for (id,name) in [("guest-1","guest_one"),("guest-2","guest_two")]{
            conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created,password_changed,guest) VALUES(?,?,'user','x',0,'active',0,0,1,1,1)",params![id,name]).unwrap();
        }
        drop(conn);
        let shared=root.join("shared");
        fs::create_dir_all(&shared).unwrap();
        (temporary,config,guest("guest-1"),guest("guest-2"))
    }

    fn add_credential(config:&Config,owner:&str,path:&str,password:&str){
        let verifier=security::guest_file_password_verifier(&config.secret,password).unwrap();
        db::open(&config.db).unwrap().execute("INSERT OR REPLACE INTO guest_file_credentials(path,owner_id,verifier,created) VALUES(?,?,?,1)",params![path,owner,verifier]).unwrap();
    }

    #[test]
    fn guest_file_password_distinguishes_missing_invalid_and_owner(){
        let (_temporary,config,user,other)=setup();
        let root=config.root.join("shared");
        let target=root.join("single.txt");
        fs::write(&target,b"guest file").unwrap();
        add_credential(&config,&user.id,"single.txt","3141");

        assert_eq!(require_guest_file_password(&config,&user,"shared",&root,&target,None,false).unwrap_err().to_string(),"guest-file-password-required");
        assert_eq!(require_guest_file_password(&config,&user,"shared",&root,&target,Some("31ab"),false).unwrap_err().to_string(),"guest-file-password-invalid");
        assert_eq!(require_guest_file_password(&config,&user,"shared",&root,&target,Some("2718"),false).unwrap_err().to_string(),"guest-file-password-invalid");
        require_guest_file_password(&config,&user,"shared",&root,&target,Some("3141"),false).unwrap();

        add_credential(&config,&other.id,"single.txt","3141");
        assert_eq!(require_guest_file_password(&config,&user,"shared",&root,&target,Some("3141"),false).unwrap_err().to_string(),"guest-file-password-invalid");
    }

    #[test]
    fn guest_folder_password_requires_every_descendant_before_delete(){
        let (_temporary,config,user,other)=setup();
        let root=config.root.join("shared");
        let folder=root.join("folder");
        fs::create_dir_all(folder.join("nested")).unwrap();
        fs::write(folder.join("first.txt"),b"first").unwrap();
        fs::write(folder.join("nested/second.txt"),b"second").unwrap();
        add_credential(&config,&user.id,"folder/first.txt","3141");
        add_credential(&config,&user.id,"folder/nested/second.txt","3141");
        require_guest_file_password(&config,&user,"shared",&root,&folder,Some("3141"),true).unwrap();

        add_credential(&config,&other.id,"folder/nested/second.txt","3141");
        assert_eq!(require_guest_file_password(&config,&user,"shared",&root,&folder,Some("3141"),true).unwrap_err().to_string(),"guest-file-password-invalid");
        assert!(folder.join("first.txt").is_file());
        assert!(folder.join("nested/second.txt").is_file());

        add_credential(&config,&user.id,"folder/nested/second.txt","2718");
        assert_eq!(require_guest_file_password(&config,&user,"shared",&root,&folder,Some("3141"),true).unwrap_err().to_string(),"guest-file-password-invalid");
        assert!(folder.join("first.txt").is_file());
        assert!(folder.join("nested/second.txt").is_file());

        let empty=root.join("empty");
        fs::create_dir(&empty).unwrap();
        assert_eq!(require_guest_file_password(&config,&user,"shared",&root,&empty,Some("3141"),true).unwrap_err().to_string(),"guest-file-password-invalid");
    }
}
