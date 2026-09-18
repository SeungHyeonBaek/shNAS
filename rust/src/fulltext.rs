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
const PLAIN_SUFFIXES:&[&str]=&["txt","md","log","csv","tsv","json","yml","yaml","xml","ini","conf","toml","sql","js","mjs","ts","py","java","c","cc","cpp","h","hpp","go","rs","rb","php","sh","bash","css","html","htm","tex"];
fn plain_suffix(value:&str)->bool{PLAIN_SUFFIXES.contains(&value.to_ascii_lowercase().as_str())}
const DOCUMENT_SUFFIXES:&[&str]=&["pdf","doc","docx","odt","rtf","dot","dotx","wps","pages","xls","xlsx","ods","xlsm","numbers","ppt","pptx","odp","pps","ppsx","key"];
fn document_suffix(value:&str)->bool{DOCUMENT_SUFFIXES.contains(&value.to_ascii_lowercase().as_str())}
fn supported(path:&str)->bool{let ext=suffix(path);plain_suffix(ext)||document_suffix(ext)}
fn ns_time(sec:i64,nsec:i64)->i64{sec.saturating_mul(1_000_000_000).saturating_add(nsec)}
fn same(row:&CatalogRow,meta:&fs::Metadata)->bool{
    meta.is_file()&&!meta.file_type().is_symlink()&&i64::try_from(meta.len()).ok()==Some(row.size)&&i64::try_from(meta.dev()).ok()==Some(row.device)&&i64::try_from(meta.ino()).ok()==Some(row.inode)&&ns_time(meta.mtime(),meta.mtime_nsec())==row.modified_ns&&ns_time(meta.ctime(),meta.ctime_nsec())==row.ctime_ns
}
fn catalog_row(config:&Config,namespace:&str,path:&str)->Result<Option<CatalogRow>>{let conn=db::open_readonly(&config.db)?;Ok(conn.query_row("SELECT namespace,path,name,size,modified_ns,ctime_ns,device,inode,mime FROM file_catalog WHERE namespace=? AND path=? AND deleted=0 AND directory=0",params![namespace,path],|r|Ok(CatalogRow{namespace:r.get(0)?,path:r.get(1)?,name:r.get(2)?,size:r.get(3)?,modified_ns:r.get(4)?,ctime_ns:r.get(5)?,device:r.get(6)?,inode:r.get(7)?,mime:r.get(8)?})).optional()?)}

fn clean_text(raw:&[u8],max:usize)->(String,bool){let decoded=String::from_utf8_lossy(raw);let mut out=String::with_capacity(decoded.len().min(max));let mut truncated=raw.len()>max;for c in decoded.chars(){let mapped=match c{'\r'=>'\n','\n'|'\t'=>c,c if c.is_control()=>' ',_=>c};if out.len().saturating_add(mapped.len_utf8())>max{truncated=true;break}out.push(mapped)}(out,truncated)}
fn plain_text(mut file:File)->Result<(String,bool)>{let max=result_max();let mut raw=Vec::with_capacity(max.saturating_add(1));file.by_ref().take(max.saturating_add(1) as u64).read_to_end(&mut raw)?;Ok(clean_text(&raw,max))}

// The caller may combine document state and job publication in one write transaction.
fn store_in(conn:&rusqlite::Connection,row:&CatalogRow,status:&str,body:&str,truncated:bool,error:Option<&str>,now:i64)->Result<()> {
    let current=conn.query_row("SELECT size,modified_ns,ctime_ns,device,inode FROM file_catalog WHERE namespace=? AND path=? AND deleted=0 AND directory=0",params![row.namespace,row.path],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?))).optional()?;
    if current!=Some((row.size,row.modified_ns,row.ctime_ns,row.device,row.inode)){bail!("fulltext-source-changed")}
    conn.execute("INSERT INTO fulltext_documents(namespace,path,name,size,modified_ns,ctime_ns,device,inode,mime,status,body,truncated,error_code,updated) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(namespace,path) DO UPDATE SET name=excluded.name,size=excluded.size,modified_ns=excluded.modified_ns,ctime_ns=excluded.ctime_ns,device=excluded.device,inode=excluded.inode,mime=excluded.mime,status=excluded.status,body=excluded.body,truncated=excluded.truncated,error_code=excluded.error_code,updated=excluded.updated",params![row.namespace,row.path,row.name,row.size,row.modified_ns,row.ctime_ns,row.device,row.inode,row.mime,status,body,i64::from(truncated),error.map(|v|v.chars().take(64).collect::<String>()),now])?;
    Ok(())
}
fn store(config:&Config,row:&CatalogRow,status:&str,body:&str,truncated:bool,error:Option<&str>)->Result<()> {
    let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    store_in(&tx,row,status,body,truncated,error,auth::now())?;tx.commit()?;Ok(())
}
fn store_for_job(config:&Config,row:&CatalogRow,status:&str,body:&str,truncated:bool,error:Option<&str>,job:&jobs::Job,owner:&str)->Result<()> {
    let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let now=auth::now();
    let owns:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM core_jobs WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?)",params![job.id,owner,job.fence,now],|r|r.get(0))?;
    if !owns {bail!("fulltext-job-lease-lost")}
    store_in(&tx,row,status,body,truncated,error,now)?;tx.commit()?;Ok(())
}

fn remove(config:&Config,namespace:&str,path:&str)->Result<()>{let conn=db::open(&config.db)?;conn.execute("DELETE FROM fulltext_documents WHERE namespace=? AND path=?",params![namespace,path])?;Ok(())}

pub fn schedule_namespace(config:&Config,namespace:&str)->Result<usize>{
    // Filter unsupported suffixes before LIMIT; otherwise a leading batch of
    // binary files can hide all text documents on every subsequent scan.
    let supported_sql=PLAIN_SUFFIXES.iter().chain(DOCUMENT_SUFFIXES.iter())
        .map(|ext|format!("LOWER(f.path) GLOB '*.{}'",ext)).collect::<Vec<_>>().join(" OR ");
    let mut conn=db::open(&config.db)?;
    let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute("DELETE FROM fulltext_documents WHERE namespace=? AND NOT EXISTS(SELECT 1 FROM file_catalog f WHERE f.namespace=fulltext_documents.namespace AND f.path=fulltext_documents.path AND f.deleted=0 AND f.directory=0)",params![namespace])?;
    let sql=format!("SELECT f.namespace,f.path,f.name,f.size,f.modified_ns,f.ctime_ns,f.device,f.inode,f.mime FROM file_catalog f LEFT JOIN fulltext_documents d ON d.namespace=f.namespace AND d.path=f.path WHERE f.namespace=? AND f.deleted=0 AND f.directory=0 AND ({supported_sql}) AND (d.id IS NULL OR d.size<>f.size OR d.modified_ns<>f.modified_ns OR d.ctime_ns<>f.ctime_ns OR d.device<>f.device OR d.inode<>f.inode OR (d.status IN ('queued','failed') AND NOT EXISTS(SELECT 1 FROM core_jobs j WHERE j.kind='fulltext.extract' AND (j.state IN ('queued','running') OR (d.status='failed' AND j.state='failed')) AND json_valid(j.payload) AND json_extract(CASE WHEN json_valid(j.payload) THEN j.payload ELSE '{{}}' END,'$.namespace')=f.namespace AND json_extract(CASE WHEN json_valid(j.payload) THEN j.payload ELSE '{{}}' END,'$.path')=f.path))) ORDER BY (d.id IS NOT NULL),f.path LIMIT ?");
    let rows={let mut statement=tx.prepare(&sql)?;statement.query_map(params![namespace,i64::try_from(queue_batch())?],|r|Ok(CatalogRow{namespace:r.get(0)?,path:r.get(1)?,name:r.get(2)?,size:r.get(3)?,modified_ns:r.get(4)?,ctime_ns:r.get(5)?,device:r.get(6)?,inode:r.get(7)?,mime:r.get(8)?}))?.collect::<rusqlite::Result<Vec<_>>>()?};
    let now=auth::now();let mut queued=0usize;
    for row in rows {
        if !supported(&row.path){continue}
        if row.size<0||u64::try_from(row.size).unwrap_or(u64::MAX)>source_max(){store_in(&tx,&row,"too_large","",false,Some("source-too-large"),now)?;continue}
        let key=format!("{}:{}",row.namespace,hex::encode(crate::security::sha256(row.path.as_bytes())));
        store_in(&tx,&row,"queued","",false,None,now)?;
        if jobs::enqueue_in(&tx,"fulltext.extract",Some(&key),&json!({"v":1,"namespace":row.namespace,"path":row.path}),6)?{queued+=1}
    }
    // Workers cannot observe a queued job without its document state, and cannot
    // publish a ready result between enqueue and an unrelated status commit.
    tx.commit()?;for _ in 0..queued{crate::perf::job_enqueued();}Ok(queued)
}

fn payload(value:&Value)->Result<(&str,&str)>{let object=value.as_object().context("invalid-fulltext-job")?;if object.len()!=3||object.get("v").and_then(Value::as_i64)!=Some(1)||object.keys().any(|k|!matches!(k.as_str(),"v"|"namespace"|"path")){bail!("invalid-fulltext-job")};let namespace=object.get("namespace").and_then(Value::as_str).filter(|v|!v.is_empty()).context("invalid-fulltext-job")?;let path=object.get("path").and_then(Value::as_str).filter(|v|!v.is_empty()).context("invalid-fulltext-job")?;Ok((namespace,path))}
fn stable_error(error:&anyhow::Error)->&'static str{let text=error.to_string();if text.contains("timeout"){"extract-timeout"}else if text.contains("unavailable"){"extractor-unavailable"}else if text.contains("unsupported"){"unsupported"}else if text.contains("changed"){"source-changed"}else if text.contains("unsafe")||text.contains("symlink"){"unsafe-source"}else{"extract-failed"}}

async fn extract(config:&Config,job:&jobs::Job,owner:&str)->Result<Value>{
    let(namespace,path)=payload(&job.payload)?;let Some(row)=catalog_row(config,namespace,path)? else{remove(config,namespace,path)?;return Ok(json!({"state":"removed"}))};if !supported(&row.path){remove(config,namespace,path)?;return Ok(json!({"state":"unsupported"}))}if row.size<0||u64::try_from(row.size).unwrap_or(u64::MAX)>source_max(){store(config,&row,"too_large","",false,Some("source-too-large"))?;return Ok(json!({"state":"too_large"}))}
    let root=catalog::namespace_root(config,namespace)?;let source=paths::safe_path(&root,path)?;let mut options=OpenOptions::new();options.read(true).custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC);let retained=options.open(&source).map_err(|_|anyhow::anyhow!("fulltext-unsafe-source"))?;let before=retained.metadata()?;if !same(&row,&before){bail!("fulltext-source-changed")}
    let ext=suffix(&row.path).to_ascii_lowercase();let(text,truncated)=if plain_suffix(&ext){let clone=retained.try_clone()?;tokio::task::spawn_blocking(move||plain_text(clone)).await??}else{documents::extract_text_from_open_file(retained.try_clone()?,&ext,u64::try_from(row.size)?).await?};
    if !jobs::heartbeat(config,job,owner,300)?{bail!("fulltext-job-lease-lost")};let after=retained.metadata()?;let visible=fs::symlink_metadata(&source).map_err(|_|anyhow::anyhow!("fulltext-source-changed"))?;if !same(&row,&after)||!same(&row,&visible){bail!("fulltext-source-changed")};store_for_job(config,&row,"ready",&text,truncated,None,job,owner)?;Ok(json!({"state":"ready","bytes":text.len(),"truncated":truncated}))
}

pub async fn process_one(config:&Config,owner:&str)->Result<Option<String>>{
    let _=jobs::recover(config)?;let Some(job)=jobs::claim(config,"fulltext.extract",owner,300)? else{return Ok(None)};let original=payload(&job.payload).ok().and_then(|(ns,path)|catalog_row(config,ns,path).ok().flatten());let result=extract(config,&job,owner).await;match result{Ok(value)=>Ok(Some(if jobs::succeed_with_result(config,&job,owner,Some(&value))?{"succeeded"}else{"lost"}.into())),Err(error)=>{if let Some(row)=original.as_ref(){let code=stable_error(&error);let _=store_for_job(config,row,"failed","",false,Some(code),&job,owner);}let terminal=json!({"state":"failed","error":stable_error(&error)});Ok(Some(jobs::fail_with_result(config,&job,owner,&error.to_string(),Some(&terminal))?))}}
}

fn match_query(query:&str)->Option<String>{let tokens=query.split(|c:char|!c.is_alphanumeric()).filter(|v|!v.is_empty()).take(16).map(|v|format!("\"{}\"*",v.to_lowercase().replace('"',"\"\""))).collect::<Vec<_>>();(!tokens.is_empty()).then(||tokens.join(" AND "))}
fn safe_snippet(value:&str)->String{value.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(320).collect()}
pub fn search(config:&Config,namespace:&str,query:&str,limit:usize)->Result<Vec<Hit>>{let Some(expression)=match_query(query)else{return Ok(Vec::new())};let conn=db::open_readonly(&config.db)?;let mut statement=conn.prepare("SELECT d.path,snippet(fulltext_fts,2,'','',' … ',28),bm25(fulltext_fts,2.0,1.0,5.0) FROM fulltext_fts JOIN fulltext_documents d ON d.id=fulltext_fts.rowid JOIN file_catalog f ON f.namespace=d.namespace AND f.path=d.path WHERE fulltext_fts MATCH ? AND d.namespace=? AND d.status='ready' AND f.deleted=0 AND f.directory=0 AND d.size=f.size AND d.modified_ns=f.modified_ns AND d.ctime_ns=f.ctime_ns AND d.device=f.device AND d.inode=f.inode ORDER BY bm25(fulltext_fts,2.0,1.0,5.0),d.name,d.path LIMIT ?")?;Ok(statement.query_map(params![expression,namespace,i64::try_from(limit.clamp(1,100))?],|r|Ok(Hit{path:r.get(0)?,snippet:safe_snippet(&r.get::<_,String>(1)?),score:r.get(2)?}))?.collect::<rusqlite::Result<Vec<_>>>()?)}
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

#[cfg(test)]
mod qa6_tests {
    use super::*;
    fn fixture()->(tempfile::TempDir,Config,String) {
        let dir=tempfile::tempdir().unwrap();let config=Config::test(dir.path());db::initialize(&config).unwrap();
        let namespace="home:qa6-user".to_owned();let root=config.root.join("homes/qa6-user");
        fs::create_dir_all(&root).unwrap();fs::write(root.join("z-report.txt"),"current searchable content").unwrap();
        catalog::reconcile_namespace(&config,&namespace,&root).unwrap();
        let conn=db::open(&config.db).unwrap();conn.execute("DELETE FROM core_jobs WHERE kind='fulltext.extract'",[]).unwrap();
        conn.execute("DELETE FROM fulltext_documents",[]).unwrap();(dir,config,namespace)
    }
    #[test]
    fn stale_revision_text_is_not_returned_from_search() {
        let(_dir,config,ns)=fixture();let row=catalog_row(&config,&ns,"z-report.txt").unwrap().unwrap();
        store(&config,&row,"ready","old confidential needle",false,None).unwrap();
        assert_eq!(search(&config,&ns,"needle",10).unwrap().len(),1);
        let conn=db::open(&config.db).unwrap();conn.execute("UPDATE file_catalog SET modified_ns=modified_ns+1 WHERE namespace=?",params![ns]).unwrap();
        assert!(search(&config,&ns,"needle",10).unwrap().is_empty(),"an old extracted body must not describe a newer catalog revision");
    }
    #[test]
    fn unsupported_prefix_cannot_starve_supported_files() {
        let(_dir,config,ns)=fixture();let mut conn=db::open(&config.db).unwrap();let tx=conn.transaction().unwrap();
        for n in 0..queue_batch()+8 {
            let name=format!("a-{n:05}.bin");
            tx.execute("INSERT INTO file_catalog(namespace,path,parent,name,name_fold,directory,size,modified_ns,ctime_ns,device,inode,mime,search_text,deleted,updated) VALUES(?,? ,'.',?,?,0,1,0,0,0,0,'application/octet-stream','',0,0)",params![ns,name,name,name]).unwrap();
        }
        tx.commit().unwrap();drop(conn);
        for _ in 0..3 {schedule_namespace(&config,&ns).unwrap();}
        let conn=db::open_readonly(&config.db).unwrap();
        let count:i64=conn.query_row("SELECT count(*) FROM fulltext_documents WHERE namespace=? AND path='z-report.txt' AND status='queued'",params![ns],|r|r.get(0)).unwrap();
        assert_eq!(count,1,"unsupported files before LIMIT must not permanently hide a supported document");
    }
    #[test]
    fn queued_job_and_document_are_published_together() {
        let(_dir,config,ns)=fixture();let conn=db::open(&config.db).unwrap();
        conn.execute_batch("CREATE TRIGGER qa6_job_publication_guard BEFORE INSERT ON core_jobs WHEN new.kind='fulltext.extract' BEGIN SELECT CASE WHEN NOT EXISTS(SELECT 1 FROM fulltext_documents d WHERE d.namespace=json_extract(new.payload,'$.namespace') AND d.path=json_extract(new.payload,'$.path') AND d.status='queued') THEN RAISE(ABORT,'document-not-queued-with-job') END; END;").unwrap();drop(conn);
        assert_eq!(schedule_namespace(&config,&ns).unwrap(),1);
    }
    #[test]
    fn ready_current_document_is_not_reset_by_scheduler() {
        let(_dir,config,ns)=fixture();let row=catalog_row(&config,&ns,"z-report.txt").unwrap().unwrap();
        store(&config,&row,"ready","valid needle",false,None).unwrap();
        assert_eq!(schedule_namespace(&config,&ns).unwrap(),0);
        assert_eq!(search(&config,&ns,"needle",10).unwrap().len(),1);
    }

    #[test]
    fn lost_worker_cannot_overwrite_a_new_ready_result() {
        let(_dir,config,ns)=fixture();schedule_namespace(&config,&ns).unwrap();
        let job=jobs::claim(&config,"fulltext.extract","old",300).unwrap().unwrap();
        let row=catalog_row(&config,&ns,"z-report.txt").unwrap().unwrap();
        store_for_job(&config,&row,"ready","valid needle",false,None,&job,"old").unwrap();
        let conn=db::open(&config.db).unwrap();conn.execute("UPDATE core_jobs SET lease_expires=0 WHERE id=?",params![job.id]).unwrap();
        assert!(store_for_job(&config,&row,"failed","",false,Some("old-error"),&job,"old").is_err());
        assert_eq!(search(&config,&ns,"needle",10).unwrap().len(),1);
    }
    #[test]
    fn publication_failure_rolls_back_document_and_job() {
        let(_dir,config,ns)=fixture();let conn=db::open(&config.db).unwrap();
        conn.execute_batch("CREATE TRIGGER qa6_fail_job BEFORE INSERT ON core_jobs WHEN new.kind='fulltext.extract' BEGIN SELECT RAISE(ABORT,'synthetic-queue-error'); END;").unwrap();drop(conn);
        assert!(schedule_namespace(&config,&ns).is_err());let conn=db::open_readonly(&config.db).unwrap();
        assert_eq!(conn.query_row("SELECT count(*) FROM fulltext_documents",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        assert_eq!(conn.query_row("SELECT count(*) FROM core_jobs WHERE kind='fulltext.extract'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
    #[test]
    fn orphan_queued_state_is_repaired_but_live_job_is_not_duplicated() {
        let(_dir,config,ns)=fixture();let row=catalog_row(&config,&ns,"z-report.txt").unwrap().unwrap();
        store(&config,&row,"queued","",false,None).unwrap();
        assert_eq!(schedule_namespace(&config,&ns).unwrap(),1);
        assert_eq!(schedule_namespace(&config,&ns).unwrap(),0);
    }
    #[test]
    fn exhausted_extraction_is_not_silently_restarted_without_a_source_change() {
        let(_dir,config,ns)=fixture();schedule_namespace(&config,&ns).unwrap();
        let row=catalog_row(&config,&ns,"z-report.txt").unwrap().unwrap();
        store(&config,&row,"failed","",false,Some("extractor-unavailable")).unwrap();
        let conn=db::open(&config.db).unwrap();conn.execute("UPDATE core_jobs SET state='failed',attempts=max_attempts WHERE kind='fulltext.extract'",[]).unwrap();drop(conn);
        assert_eq!(schedule_namespace(&config,&ns).unwrap(),0);
    }
}
