use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

const WRITERS: [&str; 7] = ["web", "webdav", "samba", "worker", "media-worker", "archive-dedup-worker", "catalog-worker"];
const TTL: i64 = 300;

fn now() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64 }
fn run(c: &mut Command) -> Result<Output> { c.output().map_err(|_| anyhow::anyhow!("maintenance-orchestrator-unavailable")) }
fn fsync_dir(p: &Path) -> Result<()> { File::open(p)?.sync_all()?; Ok(()) }
fn valid_project(v: &str) -> bool {
    let mut it=v.chars();
    match it.next(){Some(c) if c.is_ascii_lowercase()||c.is_ascii_digit()=>{},_=>return false}
    it.all(|c|c.is_ascii_lowercase()||c.is_ascii_digit()||c as u32==95||c as u32==45)
}

struct ComposeAdapter { project: String, ids: Option<BTreeMap<String,String>> }
impl ComposeAdapter {
    fn new() -> Result<Self> {
        let project=std::env::var("COMPOSE_PROJECT_NAME").context("compose-project-required")?;
        if !valid_project(&project){bail!("compose-project-required")}
        Ok(Self{project,ids:None})
    }
    fn control(&self,action:&str,ids:&[String])->Result<Output>{let mut c=Command::new("docker");c.arg(action).args(ids);run(&mut c)}
    fn ordered_ids(ids:&BTreeMap<String,String>)->Result<Vec<String>>{WRITERS.iter().map(|service|ids.get(*service).cloned().context("maintenance-writer-inventory:changed")).collect()}
    fn containers(&self,filters:&[String])->Result<Vec<String>>{
        let mut c=Command::new("docker"); c.args(["ps","--all","--quiet"]);
        for f in filters { c.arg("--filter").arg(format!("label={f}")); }
        let out=run(&mut c)?; if !out.status.success(){bail!("maintenance-inventory-failed")}
        Ok(String::from_utf8_lossy(&out.stdout).lines().map(str::trim).filter(|v|!v.is_empty()).map(ToOwned::to_owned).collect())
    }
    fn inventory(&self)->Result<BTreeMap<String,String>>{
        let project=format!("com.docker.compose.project={}",self.project); let mut ids=BTreeMap::new();
        for service in WRITERS {
            let rows=self.containers(&[project.clone(),format!("com.docker.compose.service={service}"),"com.shnas.writer=true".into()])?;
            if rows.len()!=1 { bail!("maintenance-writer-inventory:{service}") }
            ids.insert(service.into(),rows[0].clone());
        }
        let labelled=self.containers(&[project,"com.shnas.writer=true".into()])?;
        let expected=ids.values().cloned().collect::<BTreeSet<_>>(); let actual=labelled.into_iter().collect::<BTreeSet<_>>();
        if actual!=expected { bail!("maintenance-writer-inventory:unexpected") }
        Ok(ids)
    }
    fn running(&self,id:&str)->Result<bool>{
        let out=run(Command::new("docker").args(["inspect","--format","{{.State.Running}}",id]))?;
        if !out.status.success(){bail!("maintenance-probe-failed")}
        match String::from_utf8_lossy(&out.stdout).trim(){"true"=>Ok(true),"false"=>Ok(false),_=>bail!("maintenance-probe-failed")}
    }
    fn start(&mut self)->Result<()> {
        let Some(saved)=self.ids.clone() else{return Ok(())};
        if self.inventory()?!=saved { bail!("maintenance-writer-inventory:changed") }
        let ordered=Self::ordered_ids(&saved)?;
        if !self.control("start",&ordered)?.status.success(){bail!("maintenance-start-failed")}
        let current=self.inventory()?; if current!=saved { bail!("maintenance-writer-inventory:changed") }
        for(service,id) in current { if !self.running(&id)? { bail!("maintenance-writer-not-running:{service}") } }
        self.ids=None; Ok(())
    }
    fn stop(&mut self)->Result<()> {
        let ids=self.inventory()?; self.ids=Some(ids.clone()); let ordered=Self::ordered_ids(&ids)?;
        let result=(||->Result<()>{
            if !self.control("stop",&ordered)?.status.success(){bail!("maintenance-stop-failed")}
            let current=self.inventory()?; if current!=ids { bail!("maintenance-writer-inventory:changed") }
            for(service,id) in &current { if self.running(id)? { bail!("maintenance-writer-live:{service}") } }
            Ok(())
        })();
        if result.is_err(){let _=self.start();} result
    }
    fn assert_quiescent(&self)->Result<()> {
        let saved=self.ids.as_ref().context("maintenance-proof-required")?; let current=self.inventory()?;
        if &current!=saved { bail!("maintenance-writer-inventory:changed") }
        for(service,id) in current { if self.running(&id)? { bail!("maintenance-writer-live:{service}") } }
        Ok(())
    }
}

pub fn set_ungated_read_only(enabled:bool)->Result<Value>{
    let adapter=ComposeAdapter::new()?;let ids=adapter.inventory()?;let samba=ids.get("samba").context("maintenance-writer-inventory:samba")?;
    let before=adapter.running(samba)?;
    if enabled&&before{if !adapter.control("stop",&[samba.clone()])?.status.success(){bail!("maintenance-samba-stop-failed")}}
    if !enabled&&!before{if !adapter.control("start",&[samba.clone()])?.status.success(){bail!("maintenance-samba-start-failed")}}
    let current=adapter.inventory()?;if current!=ids{bail!("maintenance-writer-inventory:changed")}
    let after=adapter.running(samba)?;if enabled&&after{bail!("maintenance-samba-live")}if !enabled&&!after{bail!("maintenance-samba-not-running")}
    Ok(json!({"v":1,"service":"samba","read_only":enabled,"was_running":before,"running":after}))
}

pub struct Guard { adapter:Option<ComposeAdapter>, file:File, path:PathBuf, proof:Value, ttl:i64, released:bool }
impl Guard {
    pub fn acquire(root:&Path,owner:&str)->Result<Self>{
        if owner.is_empty()||owner.len()>128 { bail!("invalid-maintenance-fence") }
        let mut adapter=ComposeAdapter::new()?; adapter.stop()?;
        let setup=(||->Result<(File,PathBuf,Value)>{
            let path=std::env::var("NAS_MAINTENANCE_AUTHORITY").map(|p|PathBuf::from(p).join("proof.lock")).unwrap_or_else(|_|root.parent().unwrap_or_else(||Path::new(".")).join(".shnas-maintenance.lock"));
            if let Some(parent)=path.parent(){fs::create_dir_all(parent)?}
            let mut file=OpenOptions::new().read(true).write(true).create(true).mode(0o600).open(&path)?;
            if unsafe{libc::flock(file.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)}!=0 { bail!("maintenance-in-progress") }
            let n=now(); let proof=json!({"version":1,"nonce":uuid::Uuid::new_v4().simple().to_string(),"owner":owner,"pid":std::process::id(),"acquired":n,"expires":n+TTL});
            file.set_len(0)?; file.seek(SeekFrom::Start(0))?; file.write_all(&serde_json::to_vec(&proof)?)?; file.sync_all()?;
            if let Some(parent)=path.parent(){fsync_dir(parent)?} adapter.assert_quiescent()?; Ok((file,path,proof))
        })();
        match setup { Ok((file,path,proof))=>Ok(Self{adapter:Some(adapter),file,path,proof,ttl:TTL,released:false}), Err(e)=>{let _=adapter.start();Err(e)} }
    }
    fn write_proof(&mut self)->Result<()> { self.file.set_len(0)?;self.file.seek(SeekFrom::Start(0))?;self.file.write_all(&serde_json::to_vec(&self.proof)?)?;self.file.sync_all()?;if let Some(parent)=self.path.parent(){fsync_dir(parent)?}Ok(()) }
    fn assert_proof(&mut self)->Result<()> {
        if now()>=self.proof["expires"].as_i64().unwrap_or(0){bail!("maintenance-proof-stale")}
        self.file.seek(SeekFrom::Start(0))?;let mut raw=Vec::new();(&mut self.file).take(4096).read_to_end(&mut raw)?;
        if serde_json::from_slice::<Value>(&raw).ok().as_ref()!=Some(&self.proof)||self.proof["pid"].as_u64()!=Some(std::process::id() as u64){bail!("maintenance-proof-invalid")}
        if let Some(adapter)=self.adapter.as_ref(){adapter.assert_quiescent()?}Ok(())
    }
    pub fn renew(&mut self)->Result<()> { let n=now();let expires=self.proof["expires"].as_i64().unwrap_or(0);if self.ttl>10&&n<expires-self.ttl/3{return Ok(())}self.assert_proof()?;self.proof["expires"]=json!(n+self.ttl);self.write_proof() }
    pub fn leave_quiesced(mut self)->Result<Value>{self.assert_proof()?;let proof=self.proof.clone();self.adapter.take();let _=unsafe{libc::flock(self.file.as_raw_fd(),libc::LOCK_UN)};self.released=true;Ok(proof)}
    pub fn release(&mut self)->Result<()> { if self.released{return Ok(())}let _=unsafe{libc::flock(self.file.as_raw_fd(),libc::LOCK_UN)};self.released=true;if let Some(adapter)=self.adapter.as_mut(){adapter.start()?}Ok(()) }
}
impl Drop for Guard { fn drop(&mut self){let _=self.release();} }
