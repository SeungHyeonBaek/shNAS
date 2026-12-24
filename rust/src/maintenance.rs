use crate::docker_helper::{self, WRITERS, Writer};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const TTL: i64 = 300;

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}
fn fsync_dir(p: &Path) -> Result<()> {
    File::open(p)?.sync_all()?;
    Ok(())
}
/// The services that write files, seen through the Docker helper. `ids` remembers which
/// containers were stopped, so that nothing else is taken for them later.
struct Writers {
    ids: Option<BTreeMap<String, String>>,
}
impl Writers {
    fn ids(found: &BTreeMap<String, Writer>) -> BTreeMap<String, String> {
        found.iter().map(|(service, writer)| (service.clone(), writer.id.clone())).collect()
    }
    fn unchanged(saved: &BTreeMap<String, String>) -> Result<BTreeMap<String, Writer>> {
        let found = docker_helper::writers()?;
        if &Self::ids(&found) != saved {
            bail!("maintenance-writer-inventory:changed")
        }
        Ok(found)
    }
    fn all_stopped(found: &BTreeMap<String, Writer>) -> Result<()> {
        if let Some((service, _)) = found.iter().find(|(_, writer)| writer.running) {
            bail!("maintenance-writer-live:{service}")
        }
        Ok(())
    }
    fn start(&mut self) -> Result<()> {
        let Some(saved) = self.ids.clone() else { return Ok(()) };
        Self::unchanged(&saved)?;
        docker_helper::switch(&WRITERS, true).context("maintenance-start-failed")?;
        if let Some((service, _)) = Self::unchanged(&saved)?.iter().find(|(_, writer)| !writer.running) {
            bail!("maintenance-writer-not-running:{service}")
        }
        self.ids = None;
        Ok(())
    }
    fn stop(&mut self) -> Result<()> {
        let saved = Self::ids(&docker_helper::writers()?);
        self.ids = Some(saved.clone());
        let result = docker_helper::switch(&WRITERS, false)
            .context("maintenance-stop-failed")
            .and_then(|()| Self::all_stopped(&Self::unchanged(&saved)?));
        if result.is_err() {
            let _ = self.start();
        }
        result
    }
    fn assert_quiescent(&self) -> Result<()> {
        Self::all_stopped(&Self::unchanged(self.ids.as_ref().context("maintenance-proof-required")?)?)
    }
}

/// Services that write files without asking the database first. Read-only mode stops them.
const UNGATED: [&str; 2] = ["samba", "nfs"];

pub fn set_ungated_read_only(enabled: bool) -> Result<Value> {
    let found = docker_helper::writers()?;
    let before = UNGATED.iter().any(|service| found[*service].running);
    let wrong = UNGATED.into_iter().filter(|service| found[*service].running == enabled).collect::<Vec<_>>();
    if !wrong.is_empty() {
        docker_helper::switch(&wrong, !enabled).context(if enabled {
            "maintenance-samba-stop-failed"
        } else {
            "maintenance-samba-start-failed"
        })?
    }
    let now = Writers::unchanged(&Writers::ids(&found))?;
    if enabled && UNGATED.iter().any(|service| now[*service].running) {
        bail!("maintenance-samba-live")
    }
    if !enabled && !UNGATED.iter().all(|service| now[*service].running) {
        bail!("maintenance-samba-not-running")
    }
    Ok(json!({"v":1,"services":UNGATED,"read_only":enabled,"was_running":before,"running":!enabled}))
}

pub struct Guard {
    adapter: Option<Writers>,
    file: File,
    path: PathBuf,
    proof: Value,
    ttl: i64,
    released: bool,
}
impl Guard {
    pub fn acquire(root: &Path, owner: &str) -> Result<Self> {
        if owner.is_empty() || owner.len() > 128 {
            bail!("invalid-maintenance-fence")
        }
        let mut adapter = Writers { ids: None };
        adapter.stop()?;
        let setup = (|| -> Result<(File, PathBuf, Value)> {
            let path = std::env::var("NAS_MAINTENANCE_AUTHORITY")
                .map(|p| PathBuf::from(p).join("proof.lock"))
                .unwrap_or_else(|_| root.parent().unwrap_or_else(|| Path::new(".")).join(".shnas-maintenance.lock"));
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?
            }
            let mut file = OpenOptions::new().read(true).write(true).create(true).mode(0o600).open(&path)?;
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                bail!("maintenance-in-progress")
            }
            let n = now();
            let proof = json!({"version":1,"nonce":uuid::Uuid::new_v4().simple().to_string(),"owner":owner,"pid":std::process::id(),"acquired":n,"expires":n+TTL});
            file.set_len(0)?;
            file.seek(SeekFrom::Start(0))?;
            file.write_all(&serde_json::to_vec(&proof)?)?;
            file.sync_all()?;
            if let Some(parent) = path.parent() {
                fsync_dir(parent)?
            }
            adapter.assert_quiescent()?;
            Ok((file, path, proof))
        })();
        match setup {
            Ok((file, path, proof)) => {
                Ok(Self { adapter: Some(adapter), file, path, proof, ttl: TTL, released: false })
            }
            Err(e) => {
                let _ = adapter.start();
                Err(e)
            }
        }
    }
    fn write_proof(&mut self) -> Result<()> {
        self.file.set_len(0)?;
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&serde_json::to_vec(&self.proof)?)?;
        self.file.sync_all()?;
        if let Some(parent) = self.path.parent() {
            fsync_dir(parent)?
        }
        Ok(())
    }
    fn assert_proof(&mut self) -> Result<()> {
        if now() >= self.proof["expires"].as_i64().unwrap_or(0) {
            bail!("maintenance-proof-stale")
        }
        self.file.seek(SeekFrom::Start(0))?;
        let mut raw = Vec::new();
        (&mut self.file).take(4096).read_to_end(&mut raw)?;
        if serde_json::from_slice::<Value>(&raw).ok().as_ref() != Some(&self.proof)
            || self.proof["pid"].as_u64() != Some(std::process::id() as u64)
        {
            bail!("maintenance-proof-invalid")
        }
        if let Some(adapter) = self.adapter.as_ref() {
            adapter.assert_quiescent()?
        }
        Ok(())
    }
    pub fn renew(&mut self) -> Result<()> {
        let n = now();
        let expires = self.proof["expires"].as_i64().unwrap_or(0);
        if self.ttl > 10 && n < expires - self.ttl / 3 {
            return Ok(());
        }
        self.assert_proof()?;
        self.proof["expires"] = json!(n + self.ttl);
        self.write_proof()
    }
    pub fn leave_quiesced(mut self) -> Result<Value> {
        self.assert_proof()?;
        let proof = self.proof.clone();
        self.adapter.take();
        let _ = unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
        self.released = true;
        Ok(proof)
    }
    pub fn release(&mut self) -> Result<()> {
        if self.released {
            return Ok(());
        }
        let _ = unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
        self.released = true;
        if let Some(adapter) = self.adapter.as_mut() {
            adapter.start()?
        }
        Ok(())
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.release();
    }
}
