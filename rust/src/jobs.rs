use crate::{auth, config::Config, db, perf, security};
use anyhow::{Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

#[derive(Clone, Debug)]
pub struct Job {
    pub id:String,
    pub kind:String,
    pub payload:Value,
    pub fence:i64,
}

/// Queue a job inside a transaction the caller already owns.
///
/// Callers that are already writing rows for the same logical change can fold
/// the job row into that write instead of paying a second commit, which under
/// WAL is a second fsync. Returns whether a new row was actually inserted so
/// the caller can keep the enqueue counter accurate after it commits.
pub fn enqueue_in(tx:&rusqlite::Transaction<'_>,kind:&str,dedupe_key:Option<&str>,payload:&Value,max_attempts:i64)->Result<bool>{
    let now=auth::now();
    if let Some(key)=dedupe_key {
        if tx.query_row(
            "SELECT id FROM core_jobs WHERE kind=? AND dedupe_key=? AND state IN ('queued','running') ORDER BY created LIMIT 1",
            params![kind,key],|r|r.get::<_,String>(0),
        ).optional()?.is_some() { return Ok(false); }
    }
    let id=security::random_token(20);
    tx.execute(
        "INSERT INTO core_jobs(id,kind,dedupe_key,submitter_id,payload,result,state,owner,lease_expires,lease_fence,attempts,max_attempts,retry_at,last_error,created,updated)
         VALUES(?,?,?,NULL,?,NULL,'queued',NULL,0,0,0,?,0,NULL,?,?)",
        params![id,kind,dedupe_key,serde_json::to_string(payload)?,max_attempts.clamp(1,32),now,now],
    )?;
    Ok(true)
}

pub fn enqueue(config:&Config,kind:&str,dedupe_key:Option<&str>,payload:&Value,max_attempts:i64)->Result<String>{
    let now=auth::now();
    let mut conn=db::open(&config.db)?;
    let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if let Some(key)=dedupe_key {
        if let Some(existing)=tx.query_row(
            "SELECT id FROM core_jobs WHERE kind=? AND dedupe_key=? AND state IN ('queued','running') ORDER BY created LIMIT 1",
            params![kind,key],|r|r.get::<_,String>(0),
        ).optional()? { tx.commit()?; return Ok(existing); }
    }
    let id=security::random_token(20);
    tx.execute(
        "INSERT INTO core_jobs(id,kind,dedupe_key,submitter_id,payload,result,state,owner,lease_expires,lease_fence,attempts,max_attempts,retry_at,last_error,created,updated)
         VALUES(?,?,?,NULL,?,NULL,'queued',NULL,0,0,0,?,0,NULL,?,?)",
        params![id,kind,dedupe_key,serde_json::to_string(payload)?,max_attempts.clamp(1,32),now,now],
    )?;
    tx.commit()?;
    perf::job_enqueued();
    Ok(id)
}

pub fn recover(config:&Config)->Result<usize>{
    let now=auth::now();let conn=db::open(&config.db)?;
    let changed=conn.execute(
        "UPDATE core_jobs SET state=CASE WHEN attempts>=max_attempts THEN 'failed' ELSE 'queued' END,
         owner=NULL,lease_expires=0,retry_at=CASE WHEN attempts>=max_attempts THEN 0 ELSE ? END,
         last_error=CASE WHEN attempts>=max_attempts THEN COALESCE(last_error,'lease-expired') ELSE last_error END,updated=?
         WHERE state='running' AND lease_expires<=?",
        params![now+5,now,now],
    )?;
    if changed>0{perf::job_recovered(changed as u64)}
    Ok(changed)
}

pub fn claim(config:&Config,kind:&str,owner:&str,lease_seconds:i64)->Result<Option<Job>>{
    let now=auth::now();let mut conn=db::open(&config.db)?;let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let row=tx.query_row(
        "SELECT id,payload,lease_fence FROM core_jobs WHERE kind=? AND state='queued' AND retry_at<=? AND attempts<max_attempts ORDER BY created,id LIMIT 1",
        params![kind,now],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?)),
    ).optional()?;
    let Some((id,payload,fence0))=row else{tx.commit()?;return Ok(None)};
    let fence=fence0.saturating_add(1);
    let changed=tx.execute(
        "UPDATE core_jobs SET state='running',owner=?,lease_expires=?,lease_fence=?,attempts=attempts+1,updated=?
         WHERE id=? AND state='queued' AND lease_fence=?",
        params![owner,now+lease_seconds.clamp(10,86_400),fence,now,id,fence0],
    )?;
    tx.commit()?;
    if changed!=1{return Ok(None)}
    perf::job_claimed();
    Ok(Some(Job{id,kind:kind.to_owned(),payload:serde_json::from_str(&payload).context("invalid-core-job-payload")?,fence}))
}

pub fn heartbeat(config:&Config,job:&Job,owner:&str,lease_seconds:i64)->Result<bool>{
    let now=auth::now();let conn=db::open(&config.db)?;
    Ok(conn.execute("UPDATE core_jobs SET lease_expires=?,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![now+lease_seconds.clamp(10,86_400),now,job.id,owner,job.fence,now])?==1)
}

pub fn succeed_with_result(config:&Config,job:&Job,owner:&str,result:Option<&Value>)->Result<bool>{
    let now=auth::now();let conn=db::open(&config.db)?;let text=result.map(serde_json::to_string).transpose()?;
    let changed=conn.execute("UPDATE core_jobs SET state='succeeded',result=?,owner=NULL,lease_expires=0,retry_at=0,last_error=NULL,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![text,now,job.id,owner,job.fence,now])?==1;
    if changed{perf::job_succeeded()}Ok(changed)
}
pub fn succeed(config:&Config,job:&Job,owner:&str)->Result<bool>{succeed_with_result(config,job,owner,None)}

pub fn fail_with_result(config:&Config,job:&Job,owner:&str,error:&str,terminal_result:Option<&Value>)->Result<String>{
    let now=auth::now();let conn=db::open(&config.db)?;
    let row=conn.query_row("SELECT attempts,max_attempts FROM core_jobs WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![job.id,owner,job.fence,now],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional()?;
    let Some((attempts,max_attempts))=row else{return Ok("lost".into())};
    let exhausted=attempts>=max_attempts;let state=if exhausted{"failed"}else{"queued"};let shift=((attempts-1).max(0) as u32).min(10);let delay=(5i64.saturating_mul(1i64<<shift)).min(3600);let safe=error.chars().take(256).collect::<String>();let result=if exhausted{terminal_result.map(serde_json::to_string).transpose()?}else{None};
    let changed=conn.execute("UPDATE core_jobs SET state=?,result=?,owner=NULL,lease_expires=0,retry_at=?,last_error=?,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![state,result,if exhausted{0}else{now+delay},safe,now,job.id,owner,job.fence,now])?;
    if changed!=0{perf::job_failed(exhausted)}
    Ok(if changed==0{"lost".into()}else{state.into()})
}
pub fn fail(config:&Config,job:&Job,owner:&str,error:&str)->Result<String>{fail_with_result(config,job,owner,error,None)}

pub fn prune(config:&Config)->Result<usize>{
    let conn=db::open(&config.db)?;let cutoff=auth::now()-7*86_400;
    Ok(conn.execute("DELETE FROM core_jobs WHERE state IN ('succeeded','cancelled') AND updated<?",params![cutoff])?)
}

pub fn snapshot(config:&Config)->Result<Value>{
    let conn=db::open_readonly(&config.db)?;let mut statement=conn.prepare("SELECT kind,state,count(*) FROM core_jobs GROUP BY kind,state ORDER BY kind,state")?;let rows=statement.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut map=serde_json::Map::new();for(kind,state,count)in rows{let entry=map.entry(kind).or_insert_with(||json!({}));entry.as_object_mut().unwrap().insert(state,json!(count));}Ok(Value::Object(map))
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn dedupe_lease_retry_and_terminal_state_are_durable(){
        let dir=tempfile::tempdir().unwrap();let config=Config::test(dir.path());db::initialize(&config).unwrap();
        let first=enqueue(&config,"catalog.reconcile",Some("home:u1"),&json!({"namespace":"home:u1"}),2).unwrap();let second=enqueue(&config,"catalog.reconcile",Some("home:u1"),&json!({"namespace":"home:u1"}),2).unwrap();assert_eq!(first,second);
        let job=claim(&config,"catalog.reconcile","w1",60).unwrap().unwrap();assert_eq!(job.id,first);assert!(heartbeat(&config,&job,"w1",60).unwrap());assert_eq!(fail(&config,&job,"w1","transient").unwrap(),"queued");
        let conn=db::open(&config.db).unwrap();conn.execute("UPDATE core_jobs SET retry_at=0 WHERE id=?",params![first]).unwrap();drop(conn);let retry=claim(&config,"catalog.reconcile","w2",60).unwrap().unwrap();assert_eq!(retry.id,first);assert_eq!(fail(&config,&retry,"w2","again").unwrap(),"failed");
        assert!(claim(&config,"catalog.reconcile","w3",60).unwrap().is_none());
    }
}
