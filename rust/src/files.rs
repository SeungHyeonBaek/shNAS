use crate::{auth::{self, SessionUser}, catalog, config::Config, db, paths, perf};
use anyhow::{bail, Context, Result};
use axum::{http::{HeaderValue, StatusCode}, response::{IntoResponse, Response}};
use once_cell::sync::Lazy;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{collections::HashMap, fs, os::unix::fs::PermissionsExt, path::{Path, PathBuf}, sync::Mutex, time::{Duration, Instant, UNIX_EPOCH}};

const URL_QUOTE_SET:&AsciiSet=&NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');
const DISPLAY_USAGE_CACHE_TTL:Duration=Duration::from_secs(2);
static DISPLAY_QUOTA_USAGE:Lazy<Mutex<HashMap<PathBuf,(Instant,u64)>>>=Lazy::new(||Mutex::new(HashMap::new()));
static DISPLAY_RAW_USAGE:Lazy<Mutex<HashMap<PathBuf,(Instant,u64)>>>=Lazy::new(||Mutex::new(HashMap::new()));
static DISPLAY_LOGICAL_SCOPE_USAGE:Lazy<Mutex<HashMap<PathBuf,(Instant,u64)>>>=Lazy::new(||Mutex::new(HashMap::new()));

pub fn usage(root:&Path)->u64 {
    let mut total=0u64;let walker=walkdir::WalkDir::new(root).follow_links(false).into_iter();
    for e in walker.filter_map(Result::ok){if e.file_type().is_file(){if let Ok(m)=e.metadata(){total=total.saturating_add(m.len())}}}total
}

/// Bytes that count against a logical quota.
///
/// Upload workers preallocate resumable payloads under `.uploads` and
/// encrypted-vault payloads under `.parts`. Those files are already covered
/// by their database quota reservation. Counting them here as well would
/// charge an in-flight upload twice.
pub fn quota_usage(root:&Path)->u64 {
    let mut total=0u64;
    let walker=walkdir::WalkDir::new(root).follow_links(false).into_iter().filter_entry(|entry|{
        let name=entry.file_name().to_string_lossy();
        name!=".uploads" && name!=".parts"
    });
    for e in walker.filter_map(Result::ok){if e.file_type().is_file(){if let Ok(m)=e.metadata(){total=total.saturating_add(m.len())}}}
    total
}

/// User-visible payload bytes in a scope. Hidden shNAS working trees are
/// excluded because uploads, trash, versions, and staging are protected by
/// their own reservations/retention plus the appliance-wide capacity guard.
pub fn logical_scope_usage(root:&Path)->u64 {
    const INTERNAL_ROOT_DIRS:[&str;5]=[".uploads",".trash",".versions",".thumbs",".previews"];
    let mut total=0u64;
    let walker=walkdir::WalkDir::new(root).follow_links(false).into_iter().filter_entry(|entry|{
        !(entry.depth()==1&&entry.file_type().is_dir()&&INTERNAL_ROOT_DIRS.contains(&entry.file_name().to_string_lossy().as_ref()))
    });
    for e in walker.filter_map(Result::ok){if e.file_type().is_file(){if let Ok(m)=e.metadata(){total=total.saturating_add(m.len())}}}
    total
}

pub fn vault_usage(config:&Config,user_id:&str)->u64{let root=config.root.join(".vaults").join(user_id);if root.is_dir(){quota_usage(&root)}else{0}}

fn cached_display_usage(cache:&Mutex<HashMap<PathBuf,(Instant,u64)>>,root:&Path,scan:fn(&Path)->u64)->u64{
    let now=Instant::now();
    if let Some((at,value))=cache.lock().unwrap().get(root).copied(){
        if now.duration_since(at)<DISPLAY_USAGE_CACHE_TTL{return value}
    }
    let value=scan(root);
    let mut cache=cache.lock().unwrap();
    if cache.len()>256{cache.retain(|_,(at,_)|now.duration_since(*at)<Duration::from_secs(30));}
    cache.insert(root.to_path_buf(),(now,value));
    value
}
fn cached_quota_usage(root:&Path)->u64{cached_display_usage(&DISPLAY_QUOTA_USAGE,root,quota_usage)}
fn cached_usage(root:&Path)->u64{cached_display_usage(&DISPLAY_RAW_USAGE,root,usage)}
fn cached_logical_scope_usage(root:&Path)->u64{cached_display_usage(&DISPLAY_LOGICAL_SCOPE_USAGE,root,logical_scope_usage)}
fn cached_vault_usage(config:&Config,user_id:&str)->u64{let root=config.root.join(".vaults").join(user_id);if root.is_dir(){cached_quota_usage(&root)}else{0}}

pub fn mime_for(name:&str)->String {
    let suffix=Path::new(name).extension().and_then(|v|v.to_str()).unwrap_or("").to_ascii_lowercase();
    let custom=match suffix.as_str(){"hwp"=>Some("application/x-hwp"),"hwpx"=>Some("application/hwp+zip"),"md"=>Some("text/markdown"),"yml"|"yaml"=>Some("text/yaml"),"toml"|"log"|"ini"|"conf"=>Some("text/plain"),"heic"=>Some("image/heic"),"heif"=>Some("image/heif"),"avif"=>Some("image/avif"),"mkv"=>Some("video/x-matroska"),"m4v"=>Some("video/x-m4v"),"opus"=>Some("audio/opus"),"flac"=>Some("audio/flac"),"7z"=>Some("application/x-7z-compressed"),"zst"=>Some("application/zstd"),_=>None};
    custom.map(str::to_owned).or_else(||mime_guess::from_path(name).first_raw().map(str::to_owned)).unwrap_or_else(||"application/octet-stream".into())
}

pub fn rel(path:&Path,root:&Path)->Result<String>{let value=path.strip_prefix(root)?.to_string_lossy().replace(char::from(92),"/");Ok(if value.is_empty(){".".into()}else{value})}

fn item_with_entry_count(path:&Path,root:&Path,count_entries:bool)->Result<Value>{
    let meta=fs::symlink_metadata(path)?;if meta.file_type().is_symlink(){bail!("symlink-not-listed")};let directory=meta.is_dir();let modified=meta.modified()?.duration_since(UNIX_EPOCH).unwrap_or_default();
    let mut value=json!({"name":path.file_name().and_then(|v|v.to_str()).unwrap_or(""),"path":rel(path,root)?,"directory":directory,"size":meta.len(),"modified":modified.as_secs() as i64,"revision":format!("{}",modified.as_nanos()),"type":mime_for(path.file_name().and_then(|v|v.to_str()).unwrap_or(""))});
    if directory{let count=if count_entries{fs::read_dir(path).ok().map(|iter|iter.filter_map(Result::ok).filter(|e|!e.file_name().to_string_lossy().starts_with('.')).count())}else{None};value.as_object_mut().unwrap().insert("entries".into(),count.map(|v|json!(v)).unwrap_or(Value::Null));}
    Ok(value)
}
pub fn item(path:&Path,root:&Path)->Result<Value>{item_with_entry_count(path,root,true)}
fn listing_item(path:&Path,root:&Path)->Result<Value>{item_with_entry_count(path,root,false)}

fn list_names(directory:&Path)->Result<(Vec<String>,usize)>{
    let mut entries:Vec<(bool,String,String)>=Vec::new();let mut folders=0;for entry in fs::read_dir(directory)?{let entry=entry?;let name=entry.file_name().to_string_lossy().into_owned();if name.starts_with('.'){continue};let ft=entry.file_type()?;if ft.is_symlink(){continue};let dir=ft.is_dir();if dir{folders+=1};entries.push((!dir,name.to_lowercase(),name));}
    entries.sort();Ok((entries.into_iter().map(|(_,_,n)|n).collect(),folders))
}


pub fn list_directory(config:&Config,user:&SessionUser,scope:&str,raw_path:&str,cursor:&str,limit:usize,sort:&str,ascending:bool,paged:bool)->Result<Value>{
    let root=auth::scope_root(config,user,scope)?;fs::create_dir_all(&root).ok();let directory=paths::safe_path(&root,raw_path)?;let meta=fs::symlink_metadata(&directory)?;if meta.file_type().is_symlink()||!meta.is_dir(){bail!("not-directory")};
    if paged{return catalog::list_page(config,&catalog::namespace(user,scope),&root,&directory,cursor,limit.clamp(50,500),sort,ascending)}
    let(names,_)=list_names(&directory)?;let rows=names.into_iter().filter_map(|n|item(&directory.join(n),&root).ok()).collect::<Vec<_>>();Ok(json!({"path":rel(&directory,&root)?,"items":rows}))
}

pub fn touch_metadata(config:&Config,user:&SessionUser,scope:&str,path:&str){if let Ok(conn)=db::open(&config.db){let _=conn.execute("INSERT INTO file_metadata(owner_id,scope,path,tags,favorite,accessed) VALUES(?,?,?,'[]',0,?) ON CONFLICT(owner_id,scope,path) DO UPDATE SET accessed=excluded.accessed",params![user.id,scope,path,auth::now()]);}}

pub fn transfer_target(config:&Config,user:&SessionUser,scope:&str,raw_path:&str)->Result<(PathBuf,String)>{
    let root=auth::scope_root(config,user,scope)?;
    let target=paths::safe_path(&root,raw_path)?;
    let meta=fs::symlink_metadata(&target)?;
    if meta.file_type().is_symlink()||!meta.is_file(){bail!("not-found")};
    let resolved=fs::canonicalize(&target)?;
    let canonical_root=fs::canonicalize(&root)?;
    if resolved!=canonical_root&&!resolved.starts_with(&canonical_root){bail!("path-outside-root")};
    let name=resolved.file_name().and_then(|v|v.to_str()).unwrap_or("file").to_owned();
    Ok((resolved,name))
}

pub fn accel_resolved_response(config:&Config,resolved:&Path,name:&str,download:bool)->Result<Response>{
    let canonical_root=fs::canonicalize(&config.root)?;let resolved=fs::canonicalize(resolved)?;
    if resolved!=canonical_root&&!resolved.starts_with(&canonical_root){bail!("path-outside-root")};
    let relative=resolved.strip_prefix(&canonical_root)?;
    let rel=relative.components().map(|c|utf8_percent_encode(&c.as_os_str().to_string_lossy(),URL_QUOTE_SET).to_string()).collect::<Vec<_>>().join("/");
    let disposition=if download{"attachment"}else{"inline"};let encoded=utf8_percent_encode(name,URL_QUOTE_SET).to_string();perf::x_accel();let mut response=StatusCode::OK.into_response();auth::apply_common_headers(response.headers_mut());response.headers_mut().insert("content-type",HeaderValue::from_str(&mime_for(name))?);response.headers_mut().insert("accept-ranges",HeaderValue::from_static("bytes"));response.headers_mut().insert("content-disposition",HeaderValue::from_str(&format!("{disposition}; filename*=UTF-8''{encoded}"))?);response.headers_mut().insert("x-accel-redirect",HeaderValue::from_str(&format!("/__shnas_data__/{rel}"))?);Ok(response)
}

pub fn accel_response(config:&Config,user:&SessionUser,scope:&str,raw_path:&str,download:bool)->Result<Response>{
    let(resolved,name)=transfer_target(config,user,scope,raw_path)?;accel_resolved_response(config,&resolved,&name,download)
}

pub fn capabilities_me(config:&Config,user:&SessionUser)->Result<Value>{
    Ok(json!({"user":{"id":user.id,"username":user.username,"role":user.role,"state":user.state,"must_change_password":user.must_change_password,"quota_bytes":user.quota_bytes,"usage_bytes":cached_quota_usage(&config.root.join("homes").join(&user.id))+cached_vault_usage(config,&user.id),"profile":{"display_name":user.display_name,"email":user.email,"timezone":user.timezone,"locale":user.locale},"guest":user.guest,"created":user.created,"password_changed":user.password_changed,"privacy_mode":user.privacy_mode,"device_id":user.device_id},"csrf":user.csrf,"resources":["home","shared"],"capabilities":auth::capabilities(config)?}))
}

pub fn total_usage_with_connection(config:&Config,conn:&Connection)->Result<u64>{
    let reserved:i64=conn.query_row("SELECT COALESCE(SUM(bytes),0) FROM quota_reservations",[],|r|r.get(0))?;
    Ok(quota_usage(&config.root).saturating_add(reserved.max(0) as u64))
}

pub fn total_usage(config:&Config)->Result<u64>{
    let conn=db::open(&config.db)?;
    total_usage_with_connection(config,&conn)
}

pub fn shared_quota_limit_with_connection(conn:&Connection)->Result<u64>{
    let raw=conn.query_row("SELECT value FROM settings WHERE name='quota:shared_bytes'",[],|r|r.get::<_,String>(0)).optional()?;
    let Some(raw)=raw else{return Ok(0)};
    let value=raw.parse::<u64>().context("invalid-shared-quota-setting")?;
    if value>(1u64<<50){bail!("invalid-shared-quota-setting")};
    Ok(value)
}

pub fn shared_quota_limit(config:&Config)->Result<u64>{let conn=db::open(&config.db)?;shared_quota_limit_with_connection(&conn)}

fn team_folder_quota(config:&Config,scope:&str)->Result<u64>{
    let Some(folder)=scope.strip_prefix("team:") else{return Ok(0)};
    let conn=db::open(&config.db)?;
    Ok(conn.query_row("SELECT quota_bytes FROM team_folders WHERE id=?",params![folder],|r|r.get::<_,i64>(0)).optional()?.unwrap_or(0).max(0) as u64)
}

fn home_quota(config:&Config,user:&SessionUser,scope:&str)->Result<(String,u64)>{
    let owner=scope.strip_prefix("home:").unwrap_or(&user.id);
    let conn=db::open(&config.db)?;
    let quota=conn.query_row("SELECT quota_bytes FROM users WHERE id=?",params![owner],|r|r.get::<_,i64>(0)).optional()?.context("user-not-found")?;
    Ok((owner.to_owned(),quota.max(0) as u64))
}

pub fn storage_summary(config:&Config,user:&SessionUser,scope:&str)->Result<Value>{
    let root=auth::scope_root(config,user,scope)?;
    let stat=statvfs(&root)?;
    let physical_total=stat.0;
    let physical_free=stat.1;
    let physical_used=physical_total.saturating_sub(physical_free);
    let appliance_total=if config.total_quota_bytes>0{physical_total.min(config.total_quota_bytes)}else{physical_total};
    let appliance_used=if config.total_quota_bytes>0{total_usage(config)?}else{physical_used};
    let appliance_free=appliance_total.saturating_sub(appliance_used).min(physical_free);
    let appliance_policy=if config.total_quota_bytes>0{"global-quota"}else{"physical"};
    let conn=db::open(&config.db)?;
    let reservation_owner=if scope=="home"{Some(user.id.as_str())}else{scope.strip_prefix("home:")};
    let reserved_bytes=if scope=="shared"{
        conn.query_row("SELECT COALESCE(SUM(bytes),0) FROM quota_reservations WHERE scope='shared' AND (expires=0 OR expires>?)",params![auth::now()],|r|r.get::<_,i64>(0)).unwrap_or(0).max(0) as u64
    }else if let Some(owner)=reservation_owner{
        conn.query_row("SELECT COALESCE(SUM(bytes),0) FROM quota_reservations WHERE user_id=?",params![owner],|r|r.get::<_,i64>(0)).unwrap_or(0).max(0) as u64
    }else{0};

    let (used,total,free,quota_bytes,quota_free,policy)=if scope=="shared"{
        let used=cached_logical_scope_usage(&root);
        let quota=shared_quota_limit_with_connection(&conn)?;
        let quota_free=if quota>0{Some(quota.saturating_sub(used))}else{None};
        let total=if quota>0{quota}else{appliance_total};
        let free=quota_free.map(|v|v.min(appliance_free)).unwrap_or(appliance_free);
        (used,total,free,quota,quota_free,if quota>0{"shared-quota"}else{"shared-unmetered"})
    }else if scope.starts_with("team:"){
        let used=cached_usage(&root);
        let quota=team_folder_quota(config,scope)?;
        let quota_free=if quota>0{Some(quota.saturating_sub(used))}else{None};
        let total=if quota>0{quota}else{appliance_total};
        let free=quota_free.map(|v|v.min(appliance_free)).unwrap_or(appliance_free);
        (used,total,free,quota,quota_free,if quota>0{"team-quota"}else{"team-unmetered"})
    }else{
        let (owner,quota)=home_quota(config,user,scope)?;
        let used=cached_quota_usage(&root)+cached_vault_usage(config,&owner);
        let quota_free=if quota>0{Some(quota.saturating_sub(used))}else{None};
        let total=if quota>0{quota}else{appliance_total};
        let free=quota_free.map(|v|v.min(appliance_free)).unwrap_or(appliance_free);
        (used,total,free,quota,quota_free,if quota>0{"per-user-quota"}else{"home-unmetered"})
    };
    let upload_free=quota_free.map(|value|value.saturating_sub(reserved_bytes).min(appliance_free)).unwrap_or(appliance_free);
    Ok(json!({"v":1,"scope":scope,"total":total,"used":used,"free":free,"upload_free_bytes":upload_free,"reserved_bytes":reserved_bytes,
        "quota_bytes":quota_bytes,"quota_free_bytes":quota_free,"over_quota":quota_bytes>0&&used>quota_bytes,"policy":policy,
        "physical_total":physical_total,"physical_used":physical_used,"physical_free":physical_free,
        "appliance":{"total":appliance_total,"used":appliance_used,"free":appliance_free,"policy":appliance_policy}}))
}

fn statvfs(path:&Path)->Result<(u64,u64)>{use std::ffi::CString;use std::os::unix::ffi::OsStrExt;let c=CString::new(path.as_os_str().as_bytes())?;let mut s=std::mem::MaybeUninit::<libc::statvfs>::uninit();let rc=unsafe{libc::statvfs(c.as_ptr(),s.as_mut_ptr())};if rc!=0{return Err(std::io::Error::last_os_error().into())};let s=unsafe{s.assume_init()};Ok(((s.f_blocks as u64)*(s.f_frsize as u64),(s.f_bavail as u64)*(s.f_frsize as u64)))}

pub fn ensure_cooperative_mode(path:&Path,is_dir:bool)->Result<()> {let mode=if is_dir{0o770}else{0o660};fs::set_permissions(path,fs::Permissions::from_mode(mode))?;Ok(())}

#[cfg(test)]
mod tests{
    use super::*;

    fn list_kind(name:&str)->u8{match Path::new(name).extension().and_then(|v|v.to_str()).unwrap_or("").to_ascii_lowercase().as_str(){"jpg"|"jpeg"|"png"|"gif"|"webp"=>1,"txt"|"md"|"log"|"csv"|"json"=>5,_=>8}}
    fn list_names_ordered(directory:&Path)->Result<(Vec<String>,usize)>{let mut entries=Vec::new();let mut folders=0;for entry in fs::read_dir(directory)?{let entry=entry?;let name=entry.file_name().to_string_lossy().into_owned();if name.starts_with('.')||entry.file_type()?.is_symlink(){continue};let dir=entry.file_type()?.is_dir();if dir{folders+=1};entries.push((!dir,if dir{0}else{list_kind(&name)},name.to_lowercase(),name));}entries.sort();Ok((entries.into_iter().map(|(_,_,_,name)|name).collect(),folders))}

    #[test]
    fn paged_listing_skips_child_directory_scan(){
        let temp=tempfile::tempdir().unwrap();
        let folder=temp.path().join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("child.txt"),b"child").unwrap();

        let detailed=item(&folder,temp.path()).unwrap();
        let paged=listing_item(&folder,temp.path()).unwrap();
        assert_eq!(detailed["entries"],json!(1));
        assert!(paged["entries"].is_null());
    }

    #[test]
    fn ordered_list_keeps_folders_first_and_groups_file_kinds(){
        let temp=tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("folder")).unwrap();
        fs::write(temp.path().join("notes.txt"),b"text").unwrap();
        fs::write(temp.path().join("photo.jpg"),b"image").unwrap();
        fs::write(temp.path().join("unknown.bin"),b"other").unwrap();

        let(names,folders)=list_names_ordered(temp.path()).unwrap();
        assert_eq!(folders,1);
        assert_eq!(names,["folder","photo.jpg","notes.txt","unknown.bin"]);
    }

    #[test]
    fn logical_scope_usage_counts_dotfiles_but_skips_only_internal_root_trees(){
        let temp=tempfile::tempdir().unwrap();
        fs::write(temp.path().join("visible.bin"),b"abc").unwrap();
        fs::write(temp.path().join(".user-hidden.bin"),b"1234").unwrap();
        for name in [".uploads",".trash",".versions",".thumbs",".previews"]{
            let dir=temp.path().join(name);fs::create_dir(&dir).unwrap();fs::write(dir.join("internal.bin"),vec![0u8;100]).unwrap();
        }
        let nested=temp.path().join("folder/.uploads");fs::create_dir_all(&nested).unwrap();fs::write(nested.join("user.bin"),b"12345").unwrap();
        assert_eq!(logical_scope_usage(temp.path()),12,"3 visible + 4 dotfile + 5 nested user payload bytes");
    }
}
