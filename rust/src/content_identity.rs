use crate::{auth, config::Config, db, perf};
use anyhow::{bail, Result};
use rusqlite::{params, OptionalExtension};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    fs::{File, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

const HASH_BUFFER_BYTES:usize=1024*1024;
thread_local!{static HASH_BUFFER:RefCell<Vec<u8>>=RefCell::new(vec![0u8;HASH_BUFFER_BYTES]);}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentIdentity {
    pub size: u64,
    pub sha256: String,
    pub cache_hit: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileIdentity {
    device: u64,
    inode: u64,
    size: u64,
    mtime_ns: i128,
    ctime_ns: i128,
}

fn ns_time(sec: i64, nsec: i64) -> i128 {
    i128::from(sec) * 1_000_000_000i128 + i128::from(nsec)
}

fn file_identity(file: &File) -> Result<FileIdentity> {
    let meta = file.metadata()?;
    if !meta.is_file() { bail!("regular-file-required"); }
    Ok(FileIdentity {
        device: meta.dev(),
        inode: meta.ino(),
        size: meta.len(),
        mtime_ns: ns_time(meta.mtime(), meta.mtime_nsec()),
        ctime_ns: ns_time(meta.ctime(), meta.ctime_nsec()),
    })
}

fn i64_checked(value: i128) -> Result<i64> {
    i64::try_from(value).map_err(|_| anyhow::anyhow!("file-time-out-of-range"))
}

fn read_cached(config: &Config, namespace: &str, path: &str, id: FileIdentity) -> Result<Option<String>> {
    let conn = db::open_readonly(&config.db)?;
    let row = conn.query_row(
        "SELECT device,inode,size,mtime_ns,ctime_ns,sha256 FROM content_identities WHERE namespace=? AND path=?",
        params![namespace, path],
        |r| Ok((r.get::<_,i64>(0)?, r.get::<_,i64>(1)?, r.get::<_,i64>(2)?, r.get::<_,i64>(3)?, r.get::<_,i64>(4)?, r.get::<_,String>(5)?)),
    ).optional()?;
    let Some((device,inode,size,mtime_ns,ctime_ns,digest)) = row else { return Ok(None); };
    let same = u64::try_from(device).ok() == Some(id.device)
        && u64::try_from(inode).ok() == Some(id.inode)
        && u64::try_from(size).ok() == Some(id.size)
        && i128::from(mtime_ns) == id.mtime_ns
        && i128::from(ctime_ns) == id.ctime_ns
        && digest.len() == 64;
    Ok(same.then_some(digest))
}

fn store(config: &Config, namespace: &str, path: &str, id: FileIdentity, digest: &str) -> Result<()> {
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) { bail!("invalid-content-digest"); }
    let conn = db::open(&config.db)?;
    conn.execute(
        "INSERT INTO content_identities(namespace,path,device,inode,size,mtime_ns,ctime_ns,sha256,updated)
         VALUES(?,?,?,?,?,?,?,?,?)
         ON CONFLICT(namespace,path) DO UPDATE SET
           device=excluded.device,inode=excluded.inode,size=excluded.size,
           mtime_ns=excluded.mtime_ns,ctime_ns=excluded.ctime_ns,
           sha256=excluded.sha256,updated=excluded.updated",
        params![
            namespace,
            path,
            i64::try_from(id.device)?,
            i64::try_from(id.inode)?,
            i64::try_from(id.size)?,
            i64_checked(id.mtime_ns)?,
            i64_checked(id.ctime_ns)?,
            digest.to_ascii_lowercase(),
            auth::now(),
        ],
    )?;
    Ok(())
}

pub fn namespace(owner_id: &str, scope: &str) -> String {
    if scope == "shared" { "shared".to_owned() }
    else if let Some(team) = scope.strip_prefix("team:") { format!("team:{team}") }
    else if scope == "home" { format!("home:{owner_id}") }
    else if let Some(owner) = scope.strip_prefix("home:") { format!("home:{owner}") }
    else { format!("scope:{scope}:{owner_id}") }
}

pub fn get_or_hash(config: &Config, namespace: &str, path_key: &str, path: &Path) -> Result<ContentIdentity> {
    let mut options = OpenOptions::new();
    options.read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let mut file = options.open(path)?;
    let before = file_identity(&file)?;
    if let Some(digest) = read_cached(config, namespace, path_key, before)? {
        perf::hash_hit();
        return Ok(ContentIdentity { size: before.size, sha256: digest, cache_hit: true });
    }
    let mut hash = Sha256::new();
    let total=HASH_BUFFER.with(|cell|->Result<u64>{let mut buffer=cell.borrow_mut();let mut total=0u64;loop{let read=file.read(&mut buffer)?;if read==0{break};total=total.checked_add(read as u64).ok_or_else(||anyhow::anyhow!("file-too-large"))?;hash.update(&buffer[..read]);}Ok(total)})?;
    let after = file_identity(&file)?;
    if before != after || total != before.size { bail!("file-changed-during-hash"); }
    let digest = hex::encode(hash.finalize());
    perf::hash_miss(total);
    store(config, namespace, path_key, before, &digest)?;
    Ok(ContentIdentity { size: total, sha256: digest, cache_hit: false })
}

pub fn seed(config: &Config, namespace: &str, path_key: &str, path: &Path, digest: &str) -> Result<()> {
    let mut options = OpenOptions::new();
    options.read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let file = options.open(path)?;
    store(config, namespace, path_key, file_identity(&file)?, digest)
}

pub fn invalidate(config: &Config, namespace: &str, path_key: &str) -> Result<()> {
    let conn = db::open(&config.db)?;
    conn.execute("DELETE FROM content_identities WHERE namespace=? AND path=?", params![namespace, path_key])?;
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn unchanged_file_hits_cache_and_changed_file_rehashes(){
        let dir=tempfile::tempdir().unwrap();let config=Config::test(dir.path());db::initialize(&config).unwrap();let path=dir.path().join("file.bin");std::fs::write(&path,b"first-content").unwrap();
        let first=get_or_hash(&config,"home:u1","file.bin",&path).unwrap();assert!(!first.cache_hit);
        let second=get_or_hash(&config,"home:u1","file.bin",&path).unwrap();assert!(second.cache_hit);assert_eq!(first.sha256,second.sha256);
        std::fs::write(&path,b"second-content-is-different").unwrap();let third=get_or_hash(&config,"home:u1","file.bin",&path).unwrap();assert!(!third.cache_hit);assert_ne!(first.sha256,third.sha256);
    }
    #[test]
    fn seeded_upload_digest_is_reused_without_rehash(){
        let dir=tempfile::tempdir().unwrap();let config=Config::test(dir.path());db::initialize(&config).unwrap();let path=dir.path().join("upload.bin");std::fs::write(&path,b"seed-me").unwrap();let digest=hex::encode(Sha256::digest(b"seed-me"));seed(&config,"home:u1","upload.bin",&path,&digest).unwrap();let got=get_or_hash(&config,"home:u1","upload.bin",&path).unwrap();assert!(got.cache_hit);assert_eq!(got.sha256,digest);
    }
}
