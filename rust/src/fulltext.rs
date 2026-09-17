use crate::{auth, catalog, config::Config, db, documents, jobs, paths};
use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::{fs::{self,File,OpenOptions},io::Read,os::unix::fs::{MetadataExt,OpenOptionsExt},path::Path};

#[derive(Clone,Debug)]
struct CatalogRow{
    namespace:String,path:String,name:String,size:i64,modified_ns:i64,ctime_ns:i64,device:i64,inode:i64,mime:String,
}

#[derive(Clone,Debug)]
pub struct Hit{pub path:String,pub snippet:String,pub score:f64}

fn source_max()->u64{std::env::var("NAS_FULLTEXT_SOURCE_MAX_BYTES").ok().and_then(|v|v.parse().ok()).unwrap_or(64*1024*1024).clamp(1024*1024,256*1024*1024)}
fn result_max()->usize{std::env::var("NAS_FULLTEXT_RESULT_MAX_BYTES").ok().and_then(|v|v.parse().ok()).unwrap_or(4*1024*1024).clamp(64*1024,16*1024*1024)}
fn queue_batch()->usize{std::env::var("NAS_FULLTEXT_QUEUE_BATCH").ok().and_then(|v|v.parse().ok()).unwrap_or(2048).clamp(32,20_000)}
fn suffix(path:&str)->&str{Path::new(path).extension().and_then(|v|v.to_str()).unwrap_or("")}
fn plain_suffix(value:&str)->bool{matches!(value.to_ascii_lowercase().as_str(),"txt"|"md"|"log"|"csv"|"tsv"|"json"|"yml"|"yaml"|"xml"|"ini"|"conf"|"toml"|"sql"|"js"|"mjs"|"ts"|"py"|"java"|"c"|"cc"|"cpp"|"h"|"hpp"|"go"|"rs"|"rb"|"php"|"sh"|"bash"|"css"|"html"|"htm"|"tex")}
fn document_suffix(value:&str)->bool{matches!(value.to_ascii_lowercase().as_str(),"pdf"|"doc"|"docx"|"odt"|"rtf"|"dot"|"dotx"|"wps"|"pages"|"xls"|"xlsx"|"ods"|"xlsm"|"numbers"|"ppt"|"pptx"|"odp"|"pps"|"ppsx"|"key")}
fn supported(path:&str)->bool{let ext=suffix(path);plain_suffix(ext)||document_suffix(ext)}
fn ns_time(sec:i64,nsec:i64)->i64{sec.saturating_mul(1_000_000_000).saturating_add(nsec)}
fn same(row:&CatalogRow,meta:&fs::Metadata)->bool{
    meta.is_file()&&!meta.file_type().is_symlink()&&i64::try_from(meta.len()).ok()==Some(row.size)&&i64::try_from(meta.dev()).ok()==Some(row.device)&&i64::try_from(meta.ino()).ok()==Some(row.inode)&&ns_time(meta.mtime(),meta.mtime_nsec())==row.modified_ns&&ns_time(meta.ctime(),meta.ctime_nsec())==row.ctime_ns
}
fn catalog_row(config:&Config,namespace:&str,path:&str)->Result<Option<CatalogRow>>{let conn=db::open_readonly(&config.db)?;Ok(conn.query_row("SELECT namespace,path,name,size,modified_ns,ctime_ns,device,inode,mime FROM file_catalog WHERE namespace=? AND path=? AND deleted=0 AND directory=0",params![namespace,path],|r|Ok(CatalogRow{namespace:r.get(0)?,path:r.get(1)?,name:r.get(2)?,size:r.get(3)?,modified_ns:r.get(4)?,ctime_ns:r.get(5)?,device:r.get(6)?,inode:r.get(7)?,mime:r.get(8)?})).optional()?)}

fn clean_text(raw:&[u8],max:usize)->(String,bool){let decoded=String::from_utf8_lossy(raw);let mut out=String::with_capacity(decoded.len().min(max));let mut truncated=raw.len()>max;for c in decoded.chars(){let mapped=match c{'\r'=>'\n','\n'|'\t'=>c,c if c.is_control()=>' ',_=>c};if out.len().saturating_add(mapped.len_utf8())>max{truncated=true;break}out.push(mapped)}(out,truncated)}
fn plain_text(mut file:File)->Result<(String,bool)>{let max=result_max();let mut raw=Vec::with_capacity(max.saturating_add(1));file.by_ref().take(max.saturating_add(1) as u64).read_to_end(&mut raw)?;Ok(clean_text(&raw,max))}

fn store(config:&Config,row:&CatalogRow,status:&str,body:&str,truncated:bool,error:Option<&str>)->Result<()>{
    let now=auth::now();let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let current=tx.query_row("SELECT size,modified_ns,ctime_ns,device,inode FROM file_catalog WHERE namespace=? AND path=? AND deleted=0 AND directory=0",params![row.namespace,row.path],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?))).optional()?;
    if current!=Some((row.size,row.modified_ns,row.ctime_ns,row.device,row.inode)){bail!("fulltext-source-changed")}
    tx.execute("INSERT INTO fulltext_documents(namespace,path,name,size,modified_ns,ctime_ns,device,inode,mime,status,body,truncated,error_code,updated) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(namespace,path) DO UPDATE SET name=excluded.name,size=excluded.size,modified_ns=excluded.modified_ns,ctime_ns=excluded.ctime_ns,device=excluded.device,inode=excluded.inode,mime=excluded.mime,status=excluded.status,body=excluded.body,truncated=excluded.truncated,error_code=excluded.error_code,updated=excluded.updated",params![row.namespace,row.path,row.name,row.size,row.modified_ns,row.ctime_ns,row.device,row.inode,row.mime,status,body,i64::from(truncated),error.map(|v|v.chars().take(64).collect::<String>()),now])?;
    tx.commit()?;Ok(())
}
fn remove(config:&Config,namespace:&str,path:&str)->Result<()>{let conn=db::open(&config.db)?;conn.execute("DELETE FROM fulltext_documents WHERE namespace=? AND path=?",params![namespace,path])?;Ok(())}

pub fn schedule_namespace(config:&Config,namespace:&str)->Result<usize>{
    let conn=db::open(&config.db)?;conn.execute("DELETE FROM fulltext_documents WHERE namespace=? AND NOT EXISTS(SELECT 1 FROM file_catalog f WHERE f.namespace=fulltext_documents.namespace AND f.path=fulltext_documents.path AND f.deleted=0 AND f.directory=0)",params![namespace])?;
    let rows={let mut statement=conn.prepare("SELECT f.namespace,f.path,f.name,f.size,f.modified_ns,f.ctime_ns,f.device,f.inode,f.mime FROM file_catalog f LEFT JOIN fulltext_documents d ON d.namespace=f.namespace AND d.path=f.path WHERE f.namespace=? AND f.deleted=0 AND f.directory=0 AND (d.id IS NULL OR d.size<>f.size OR d.modified_ns<>f.modified_ns OR d.ctime_ns<>f.ctime_ns OR d.device<>f.device OR d.inode<>f.inode OR d.status='failed') ORDER BY f.path LIMIT ?")?;statement.query_map(params![namespace,i64::try_from(queue_batch())?],|r|Ok(CatalogRow{namespace:r.get(0)?,path:r.get(1)?,name:r.get(2)?,size:r.get(3)?,modified_ns:r.get(4)?,ctime_ns:r.get(5)?,device:r.get(6)?,inode:r.get(7)?,mime:r.get(8)?}))?.collect::<rusqlite::Result<Vec<_>>>()?};drop(conn);
    let mut queued=0usize;for row in rows{if !supported(&row.path){let _=remove(config,&row.namespace,&row.path);continue}if row.size<0||u64::try_from(row.size).unwrap_or(u64::MAX)>source_max(){store(config,&row,"too_large","",false,Some("source-too-large"))?;continue}let key=format!("{}:{}",row.namespace,hex::encode(crate::security::sha256(row.path.as_bytes())));jobs::enqueue(config,"fulltext.extract",Some(&key),&json!({"v":1,"namespace":row.namespace,"path":row.path}),6)?;store(config,&row,"queued","",false,None)?;queued=queued.saturating_add(1)}Ok(queued)
}

fn payload(value:&Value)->Result<(&str,&str)>{let object=value.as_object().context("invalid-fulltext-job")?;if object.len()!=3||object.get("v").and_then(Value::as_i64)!=Some(1)||object.keys().any(|k|!matches!(k.as_str(),"v"|"namespace"|"path")){bail!("invalid-fulltext-job")};let namespace=object.get("namespace").and_then(Value::as_str).filter(|v|!v.is_empty()).context("invalid-fulltext-job")?;let path=object.get("path").and_then(Value::as_str).filter(|v|!v.is_empty()).context("invalid-fulltext-job")?;Ok((namespace,path))}
fn stable_error(error:&anyhow::Error)->&'static str{let text=error.to_string();if text.contains("timeout"){"extract-timeout"}else if text.contains("unavailable"){"extractor-unavailable"}else if text.contains("unsupported"){"unsupported"}else if text.contains("changed"){"source-changed"}else if text.contains("unsafe")||text.contains("symlink"){"unsafe-source"}else{"extract-failed"}}

async fn extract(config:&Config,job:&jobs::Job,owner:&str)->Result<Value>{
    let(namespace,path)=payload(&job.payload)?;let Some(row)=catalog_row(config,namespace,path)? else{remove(config,namespace,path)?;return Ok(json!({"state":"removed"}))};if !supported(&row.path){remove(config,namespace,path)?;return Ok(json!({"state":"unsupported"}))}if row.size<0||u64::try_from(row.size).unwrap_or(u64::MAX)>source_max(){store(config,&row,"too_large","",false,Some("source-too-large"))?;return Ok(json!({"state":"too_large"}))}
    let root=catalog::namespace_root(config,namespace)?;let source=paths::safe_path(&root,path)?;let mut options=OpenOptions::new();options.read(true).custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC);let retained=options.open(&source).map_err(|_|anyhow::anyhow!("fulltext-unsafe-source"))?;let before=retained.metadata()?;if !same(&row,&before){bail!("fulltext-source-changed")}
    let ext=suffix(&row.path).to_ascii_lowercase();let(text,truncated)=if plain_suffix(&ext){let clone=retained.try_clone()?;tokio::task::spawn_blocking(move||plain_text(clone)).await??}else{documents::extract_text_from_open_file(retained.try_clone()?,&ext,u64::try_from(row.size)?).await?};
    if !jobs::heartbeat(config,job,owner,300)?{bail!("fulltext-job-lease-lost")};let after=retained.metadata()?;let visible=fs::symlink_metadata(&source).map_err(|_|anyhow::anyhow!("fulltext-source-changed"))?;if !same(&row,&after)||!same(&row,&visible){bail!("fulltext-source-changed")};store(config,&row,"ready",&text,truncated,None)?;Ok(json!({"state":"ready","bytes":text.len(),"truncated":truncated}))
}

pub async fn process_one(config:&Config,owner:&str)->Result<Option<String>>{
    let _=jobs::recover(config)?;let Some(job)=jobs::claim(config,"fulltext.extract",owner,300)? else{return Ok(None)};let result=extract(config,&job,owner).await;match result{Ok(value)=>Ok(Some(if jobs::succeed_with_result(config,&job,owner,Some(&value))?{"succeeded"}else{"lost"}.into())),Err(error)=>{if let Ok((namespace,path))=payload(&job.payload){if let Ok(Some(row))=catalog_row(config,namespace,path){let code=stable_error(&error);let _=store(config,&row,"failed","",false,Some(code));}}let terminal=json!({"state":"failed","error":stable_error(&error)});Ok(Some(jobs::fail_with_result(config,&job,owner,&error.to_string(),Some(&terminal))?))}}
}

fn match_query(query:&str)->Option<String>{let tokens=query.split(|c:char|!c.is_alphanumeric()).filter(|v|!v.is_empty()).take(16).map(|v|format!("\"{}\"*",v.to_lowercase().replace('"',"\"\""))).collect::<Vec<_>>();(!tokens.is_empty()).then(||tokens.join(" AND "))}
fn safe_snippet(value:&str)->String{value.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(320).collect()}
pub fn search(config:&Config,namespace:&str,query:&str,limit:usize)->Result<Vec<Hit>>{let Some(expression)=match_query(query)else{return Ok(Vec::new())};let conn=db::open_readonly(&config.db)?;let mut statement=conn.prepare("SELECT d.path,snippet(fulltext_fts,2,'','',' … ',28),bm25(fulltext_fts,2.0,1.0,5.0) FROM fulltext_fts JOIN fulltext_documents d ON d.id=fulltext_fts.rowid JOIN file_catalog f ON f.namespace=d.namespace AND f.path=d.path WHERE fulltext_fts MATCH ? AND d.namespace=? AND d.status='ready' AND f.deleted=0 AND f.directory=0 ORDER BY bm25(fulltext_fts,2.0,1.0,5.0),d.name,d.path LIMIT ?")?;Ok(statement.query_map(params![expression,namespace,i64::try_from(limit.clamp(1,100))?],|r|Ok(Hit{path:r.get(0)?,snippet:safe_snippet(&r.get::<_,String>(1)?),score:r.get(2)?}))?.collect::<rusqlite::Result<Vec<_>>>()?)}
pub fn status(config:&Config,namespace:&str)->Result<Value>{let conn=db::open_readonly(&config.db)?;let mut counts=serde_json::Map::new();let mut statement=conn.prepare("SELECT status,count(*) FROM fulltext_documents WHERE namespace=? GROUP BY status ORDER BY status")?;for row in statement.query_map(params![namespace],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?)))?{let(state,count)=row?;counts.insert(state,json!(count));}Ok(Value::Object(counts))}

#[cfg(test)]
mod tests{
    use super::*;
    fn fixture()->(tempfile::TempDir,Config,String){let dir=tempfile::tempdir().unwrap();let config=Config::test(dir.path());db::initialize(&config).unwrap();let namespace="home:u1".to_owned();let root=config.root.join("homes/u1");fs::create_dir_all(&root).unwrap();fs::write(root.join("보고서.txt"),"분기별 복구 훈련 needle phrase").unwrap();catalog::reconcile_namespace(&config,&namespace,&root).unwrap();(dir,config,namespace)}
    #[test]
    fn fts_search_is_ranked_scoped_and_query_syntax_is_not_exposed(){let(_dir,config,namespace)=fixture();let row=catalog_row(&config,&namespace,"보고서.txt").unwrap().unwrap();store(&config,&row,"ready","분기별 복구 훈련 needle phrase",false,None).unwrap();let found=search(&config,&namespace,"needle",10).unwrap();assert_eq!(found.len(),1);assert_eq!(found[0].path,"보고서.txt");assert!(found[0].snippet.contains("needle"));assert!(search(&config,"home:other","needle",10).unwrap().is_empty());assert!(search(&config,&namespace,"\" OR * -",10).unwrap().is_empty());}
    #[test]
    fn identity_change_rejects_stale_text_and_ready_only_is_searchable(){let(_dir,config,namespace)=fixture();let row=catalog_row(&config,&namespace,"보고서.txt").unwrap().unwrap();store(&config,&row,"queued","secret needle",false,None).unwrap();assert!(search(&config,&namespace,"needle",10).unwrap().is_empty());let conn=db::open(&config.db).unwrap();conn.execute("UPDATE file_catalog SET size=size+1 WHERE namespace=? AND path=?",params![namespace,"보고서.txt"]).unwrap();drop(conn);assert!(store(&config,&row,"ready","secret needle",false,None).unwrap_err().to_string().contains("source-changed"));}
    #[tokio::test]
    async fn plain_text_job_indexes_from_retained_nofollow_handle(){let(_dir,config,namespace)=fixture();assert_eq!(process_one(&config,"fulltext-test").await.unwrap().as_deref(),Some("succeeded"));let found=search(&config,&namespace,"복구",10).unwrap();assert_eq!(found.len(),1);assert_eq!(found[0].path,"보고서.txt");let counts=status(&config,&namespace).unwrap();assert_eq!(counts["ready"],1);}
    #[cfg(unix)]
    #[tokio::test]
    async fn symlink_swap_never_publishes_external_text(){use std::os::unix::fs::symlink;let(dir,config,namespace)=fixture();let source=config.root.join("homes/u1/보고서.txt");let outside=dir.path().join("outside.txt");fs::write(&outside,"external disclosure needle").unwrap();fs::remove_file(&source).unwrap();symlink(&outside,&source).unwrap();let state=process_one(&config,"fulltext-test").await.unwrap().unwrap();assert_eq!(state,"queued");assert!(search(&config,&namespace,"disclosure",10).unwrap().is_empty());let counts=status(&config,&namespace).unwrap();assert_eq!(counts["failed"],1);}
}
