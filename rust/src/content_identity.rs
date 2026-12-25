use crate::{auth, buffer_pool, config::Config, db, perf};
use anyhow::{Context, Result, bail};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path},
};

/// Walk from a retained root descriptor with O_NOFOLLOW at every component.
/// O_NONBLOCK prevents a raced FIFO from stalling before the regular-file check.
pub(crate) fn open_nofollow(path: &Path) -> Result<File> {
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        },
    };
    let relative = path.strip_prefix("/").context("absolute-file-path-required")?;
    let mut current =
        OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC).open("/")?;
    let parts = relative.components().filter(|c| !matches!(c, Component::CurDir)).collect::<Vec<_>>();
    if parts.is_empty() {
        bail!("regular-file-required")
    }
    for (index, component) in parts.iter().enumerate() {
        let Component::Normal(part) = component else { bail!("invalid-file-path") };
        let part = CString::new(part.as_bytes())?;
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | if index + 1 == parts.len() { libc::O_NONBLOCK } else { libc::O_DIRECTORY };
        // SAFETY: live parent FD and NUL-terminated component; ownership of each
        // successful descriptor is transferred exactly once to File.
        let fd = unsafe { libc::openat(current.as_raw_fd(), part.as_ptr(), flags) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        current = unsafe { File::from_raw_fd(fd) };
    }
    if !current.metadata()?.is_file() {
        bail!("regular-file-required")
    }
    Ok(current)
}
pub(crate) fn same_metadata(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    left.is_file() == right.is_file()
        && left.is_dir() == right.is_dir()
        && !right.file_type().is_symlink()
        && left.dev() == right.dev()
        && left.ino() == right.ino()
        && left.len() == right.len()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && left.ctime() == right.ctime()
        && left.ctime_nsec() == right.ctime_nsec()
}

const HASH_BUFFER_BYTES: usize = 1024 * 1024;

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
    metadata_identity(&meta)
}

fn metadata_identity(meta: &std::fs::Metadata) -> Result<FileIdentity> {
    if !meta.is_file() {
        bail!("regular-file-required");
    }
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
    let row = conn
        .query_row(
            "SELECT device,inode,size,mtime_ns,ctime_ns,sha256 FROM content_identities WHERE namespace=? AND path=?",
            params![namespace, path],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((device, inode, size, mtime_ns, ctime_ns, digest)) = row else {
        return Ok(None);
    };
    let same = u64::try_from(device).ok() == Some(id.device)
        && u64::try_from(inode).ok() == Some(id.inode)
        && u64::try_from(size).ok() == Some(id.size)
        && i128::from(mtime_ns) == id.mtime_ns
        && i128::from(ctime_ns) == id.ctime_ns
        && digest.len() == 64;
    Ok(same.then_some(digest))
}

fn store(config: &Config, namespace: &str, path: &str, id: FileIdentity, digest: &str) -> Result<()> {
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("invalid-content-digest");
    }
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
    if scope == "shared" {
        "shared".to_owned()
    } else if let Some(team) = scope.strip_prefix("team:") {
        format!("team:{team}")
    } else if scope == "home" {
        format!("home:{owner_id}")
    } else if let Some(owner) = scope.strip_prefix("home:") {
        format!("home:{owner}")
    } else {
        format!("scope:{scope}:{owner_id}")
    }
}

/// The digest of a file whose contents were read before and did not change since; it never reads them.
pub fn known(config: &Config, namespace: &str, path_key: &str, path: &Path) -> Result<Option<String>> {
    read_cached(config, namespace, path_key, file_identity(&open_nofollow(path)?)?)
}

pub fn get_or_hash(config: &Config, namespace: &str, path_key: &str, path: &Path) -> Result<ContentIdentity> {
    let mut file = open_nofollow(path)?;
    let before = file_identity(&file)?;
    if let Some(digest) = read_cached(config, namespace, path_key, before)? {
        if file_identity(&file)? != before || file_identity(&open_nofollow(path)?)? != before {
            bail!("file-changed-during-hash")
        }
        perf::hash_hit();
        return Ok(ContentIdentity { size: before.size, sha256: digest, cache_hit: true });
    }
    let mut hash = Sha256::new();
    let total = buffer_pool::with_zeroed(HASH_BUFFER_BYTES, |buffer| -> Result<u64> {
        let mut total = 0u64;
        loop {
            let read = file.read(buffer)?;
            if read == 0 {
                break;
            };
            total = total.checked_add(read as u64).ok_or_else(|| anyhow::anyhow!("file-too-large"))?;
            hash.update(&buffer[..read]);
        }
        Ok(total)
    })?;
    let after = file_identity(&file)?;
    if before != after || total != before.size || file_identity(&open_nofollow(path)?)? != before {
        bail!("file-changed-during-hash");
    }
    let digest = hex::encode(hash.finalize());
    perf::hash_miss(total);
    store(config, namespace, path_key, before, &digest)?;
    Ok(ContentIdentity { size: total, sha256: digest, cache_hit: false })
}

pub fn seed(config: &Config, namespace: &str, path_key: &str, path: &Path, digest: &str) -> Result<()> {
    let file = open_nofollow(path)?;
    store(config, namespace, path_key, file_identity(&file)?, digest)
}

/// Seed the already hashed/published descriptor, never a later occupant of the
/// pathname. A change after validation can only leave an obsolete cache key;
/// read_cached requires the exact inode and nanosecond version before a hit.
pub fn seed_open_file(
    config: &Config,
    namespace: &str,
    path_key: &str,
    file: &File,
    expected: &std::fs::Metadata,
    digest: &str,
) -> Result<()> {
    let identity = metadata_identity(expected)?;
    if file_identity(file)? != identity {
        bail!("file-changed-during-hash")
    }
    store(config, namespace, path_key, identity, digest)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unchanged_file_hits_cache_and_changed_file_rehashes() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        let path = dir.path().join("file.bin");
        std::fs::write(&path, b"first-content").unwrap();
        let first = get_or_hash(&config, "home:u1", "file.bin", &path).unwrap();
        assert!(!first.cache_hit);
        let second = get_or_hash(&config, "home:u1", "file.bin", &path).unwrap();
        assert!(second.cache_hit);
        assert_eq!(first.sha256, second.sha256);
        std::fs::write(&path, b"second-content-is-different").unwrap();
        let third = get_or_hash(&config, "home:u1", "file.bin", &path).unwrap();
        assert!(!third.cache_hit);
        assert_ne!(first.sha256, third.sha256);
    }
    #[test]
    fn seeded_upload_digest_is_reused_without_rehash() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        let path = dir.path().join("upload.bin");
        std::fs::write(&path, b"seed-me").unwrap();
        let digest = hex::encode(Sha256::digest(b"seed-me"));
        seed(&config, "home:u1", "upload.bin", &path, &digest).unwrap();
        let got = get_or_hash(&config, "home:u1", "upload.bin", &path).unwrap();
        assert!(got.cache_hit);
        assert_eq!(got.sha256, digest);
    }
    #[test]
    fn descriptor_seed_cannot_give_a_replaced_path_the_previous_upload_digest() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        let path = dir.path().join("upload.bin");
        std::fs::write(&path, b"1111").unwrap();
        let file = open_nofollow(&path).unwrap();
        let published = file.metadata().unwrap();
        let digest = hex::encode(Sha256::digest(b"1111"));
        seed_open_file(&config, "home:u1", "upload.bin", &file, &published, &digest).unwrap();
        assert!(get_or_hash(&config, "home:u1", "upload.bin", &path).unwrap().cache_hit);
        let next = dir.path().join("incoming");
        std::fs::write(&next, b"2222").unwrap();
        std::fs::rename(&next, &path).unwrap();
        let _ = seed_open_file(&config, "home:u1", "upload.bin", &file, &published, &digest);
        let current = get_or_hash(&config, "home:u1", "upload.bin", &path).unwrap();
        assert!(!current.cache_hit);
        assert_eq!(current.sha256, hex::encode(Sha256::digest(b"2222")));
    }
}
