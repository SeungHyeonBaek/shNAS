//! Private public-preview cache. One short cross-process allocator lock protects
//! admission; per-fill locks survive SIGSTOP and are released by process death.
//! Readers lock the retained artifact FD, so GC never frees an active download's
//! bytes early. The budget covers published derivatives and admitted outputs;
//! converter input/workspace storage has a separate lifecycle and is not RSS.
use crate::config::Config;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    v: u8,
    bytes: u64,
    entries: u64,
    ttl_seconds: i64,
}
impl Policy {
    fn configured() -> Self {
        let number = |name: &str, default: u64, min, max| {
            std::env::var(name).ok().and_then(|value| value.parse::<u64>().ok()).unwrap_or(default).clamp(min, max)
        };
        Self {
            v: 1,
            bytes: number(
                "NAS_PUBLIC_CACHE_BYTES",
                8 * 1024 * 1024 * 1024,
                64 * 1024 * 1024,
                1024 * 1024 * 1024 * 1024,
            ),
            entries: number("NAS_PUBLIC_CACHE_ENTRIES", 20_000, 16, 100_000),
            ttl_seconds: number("NAS_PUBLIC_CACHE_TTL_SECONDS", 7 * 86400, 600, 30 * 86400) as i64,
        }
    }
    fn valid(&self) -> bool {
        self.v == 1
            && self.bytes > 0
            && self.bytes <= 1024 * 1024 * 1024 * 1024
            && self.entries > 0
            && self.entries <= 100_000
            && self.ttl_seconds > 0
            && self.ttl_seconds <= 30 * 86400
    }
}

pub fn root(config: &Config) -> Result<PathBuf> {
    let root = config.root.join(".public-derivatives");
    match fs::DirBuilder::new().mode(0o700).create(&root) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let meta = fs::symlink_metadata(&root)?;
    if !meta.is_dir()
        || meta.file_type().is_symlink()
        || meta.mode() & 0o077 != 0
        || meta.uid() != unsafe { libc::geteuid() }
        || fs::canonicalize(&root)? != root
    {
        bail!("preview-cache-unavailable")
    }
    Ok(root)
}
pub fn contains(config: &Config, path: &Path) -> bool {
    path.parent() == Some(config.root.join(".public-derivatives").as_path())
}
fn valid_name(name: &str) -> bool {
    let Some((digest, extension)) = name.split_once('.') else { return false };
    digest.len() == 64
        && digest.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        && matches!(extension, "jpg" | "pdf" | "bin")
}
fn checked_file(path: &Path, create: bool, write: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(write)
        .create(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } {
        bail!("preview-cache-unavailable")
    }
    Ok(file)
}
fn lock(file: &File, operation: i32) -> Result<bool> {
    if unsafe { libc::flock(file.as_raw_fd(), operation | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let error = std::io::Error::last_os_error();
    if error.kind() == std::io::ErrorKind::WouldBlock { Ok(false) } else { Err(error.into()) }
}
fn allocator(root: &Path) -> Result<File> {
    let file = checked_file(&root.join(".budget.lock"), true, true)?;
    if file.metadata()?.mode() & 0o077 != 0 || !lock(&file, libc::LOCK_EX)? {
        bail!("preview-cache-busy")
    }
    Ok(file)
}
fn policy(root: &Path) -> Result<Policy> {
    let path = root.join(".policy.json");
    if !path.exists() {
        let value = Policy::configured();
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        file.write_all(&serde_json::to_vec(&value)?)?;
        file.sync_all()?;
        File::open(root)?.sync_all()?;
    }
    let file = checked_file(&path, false, false)?;
    if file.metadata()?.len() > 512 || file.metadata()?.mode() & 0o077 != 0 {
        bail!("preview-cache-unavailable")
    }
    let value: Policy = serde_json::from_reader(file.take(513))?;
    if !value.valid() {
        bail!("preview-cache-unavailable")
    };
    Ok(value)
}

struct Entry {
    path: PathBuf,
    bytes: u64,
    accessed: i64,
}
fn inventory(root: &Path, policy: Policy) -> Result<(Vec<Entry>, u64, u64)> {
    let (mut entries, mut reserved, mut fills) = (Vec::new(), 0u64, 0u64);
    let mut temporary = Vec::new();
    let mut abandoned = Vec::new();
    let mut active = Vec::new();
    let now = crate::auth::now();
    let mut seen = 0usize;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        seen += 1;
        if seen > policy.entries as usize * 3 + 1024 {
            bail!("preview-cache-full")
        }
        let name = entry.file_name();
        let name = name.to_str().context("preview-cache-unavailable")?;
        if matches!(name, ".budget.lock" | ".policy.json") {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            bail!("preview-cache-unavailable")
        }
        if let Some(target) = name.strip_suffix(".reserve") {
            if !valid_name(target) {
                bail!("preview-cache-unavailable")
            }
            let mut file = checked_file(&path, false, false)?;
            if lock(&file, libc::LOCK_EX)? {
                fs::remove_file(&path)?;
                abandoned.push(root.join(target));
                continue;
            }
            if meta.len() > 32 {
                bail!("preview-cache-unavailable")
            }
            let mut text = String::new();
            file.read_to_string(&mut text)?;
            let amount = text.parse::<u64>().context("preview-cache-unavailable")?;
            reserved = reserved.checked_add(amount).context("preview-cache-full")?;
            fills += 1;
            active.push(root.join(target));
        } else if valid_name(name) {
            if !meta.is_file() || meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } {
                bail!("preview-cache-unavailable")
            }
            entries.push(Entry { path, bytes: meta.len(), accessed: meta.atime().max(meta.mtime()) });
        } else if name.starts_with('.') {
            // Interrupted NamedTempFile/media workspaces are private and are
            // reaped only with no live fills, after the maximum job deadline.
            if now.saturating_sub(meta.mtime()) > 660 {
                temporary.push((path, meta.is_dir()));
            }
        } else {
            bail!("preview-cache-unavailable")
        }
    }
    // A producer can have atomically renamed the output just before commit.
    // Its maximum is already reserved and it is not yet a GC/read candidate.
    entries.retain(|entry: &Entry| !active.contains(&entry.path));
    for path in abandoned {
        if !path.exists() {
            continue;
        }
        let file = checked_file(&path, false, false)?;
        if lock(&file, libc::LOCK_EX)? {
            fs::remove_file(&path)?;
            entries.retain(|entry: &Entry| entry.path != path);
        }
    }
    if fills == 0 {
        for (path, directory) in temporary {
            if directory { fs::remove_dir_all(path)? } else { fs::remove_file(path)? }
        }
    }
    entries.sort_by_key(|entry| entry.accessed);
    Ok((entries, reserved, fills))
}
fn make_room(root: &Path, policy: Policy, additional: u64, new_entries: u64) -> Result<()> {
    let (entries, reserved, fills) = inventory(root, policy)?;
    let mut bytes =
        entries.iter().try_fold(reserved, |sum, entry| sum.checked_add(entry.bytes).context("preview-cache-full"))?;
    let mut count = entries.len() as u64 + fills;
    let now = crate::auth::now();
    let mut changed = false;
    for entry in entries {
        let fits =
            bytes.saturating_add(additional) <= policy.bytes && count.saturating_add(new_entries) <= policy.entries;
        if fits && now.saturating_sub(entry.accessed) <= policy.ttl_seconds {
            continue;
        }
        let file = match checked_file(&entry.path, false, false) {
            Ok(file) => file,
            Err(error)
                if error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        if !lock(&file, libc::LOCK_EX)? {
            continue;
        }
        fs::remove_file(&entry.path)?;
        bytes = bytes.saturating_sub(entry.bytes);
        count = count.saturating_sub(1);
        changed = true;
    }
    if changed {
        File::open(root)?.sync_all()?
    }
    if bytes.saturating_add(additional) > policy.bytes || count.saturating_add(new_entries) > policy.entries {
        bail!("preview-cache-full")
    };
    Ok(())
}

pub struct Fill {
    root: PathBuf,
    target: PathBuf,
    reservation: Option<(PathBuf, File)>,
    maximum: u64,
    complete: bool,
    _cached: Option<File>,
}
impl Fill {
    pub fn cached(&self) -> bool {
        self._cached.is_some()
    }
    pub fn commit(mut self) -> Result<()> {
        if self.cached() {
            return Ok(());
        }
        let _allocator = allocator(&self.root)?;
        let file = checked_file(&self.target, false, false)?;
        if file.metadata()?.len() > self.maximum {
            bail!("preview-result-too-large")
        }
        file.sync_all()?;
        File::open(&self.root)?.sync_all()?;
        self.complete = true;
        if let Some((path, _file)) = self.reservation.take() {
            fs::remove_file(path)?
        }
        Ok(())
    }
}
impl Drop for Fill {
    fn drop(&mut self) {
        // Lock ownership prevents another generator from adopting this target
        // until cleanup is complete. A dropped response never leaves a lease
        // with an expiry that could free capacity while a fill is still alive.
        if let Some((path, file)) = self.reservation.take() {
            if !self.complete {
                let _ = fs::remove_file(&self.target);
            }
            let _ = fs::remove_file(path);
            drop(file);
            let _ = File::open(&self.root).and_then(|f| f.sync_all());
        }
    }
}
fn opened(root: &Path, path: &Path) -> Result<File> {
    if path.parent() != Some(root) || !valid_name(path.file_name().and_then(|s| s.to_str()).unwrap_or("")) {
        bail!("preview-cache-unavailable")
    }
    let reservation = path.with_file_name(format!("{}.reserve", path.file_name().unwrap().to_string_lossy()));
    if reservation.exists() {
        bail!("preview-cache-busy")
    }
    let file = checked_file(path, false, false)?;
    if !lock(&file, libc::LOCK_SH)? {
        bail!("preview-cache-busy")
    }
    let times = [
        libc::timespec { tv_sec: crate::auth::now(), tv_nsec: 0 },
        libc::timespec { tv_sec: 0, tv_nsec: libc::UTIME_OMIT },
    ];
    if unsafe { libc::futimens(file.as_raw_fd(), times.as_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    };
    Ok(file)
}
pub fn open(config: &Config, path: &Path) -> Result<File> {
    let root = root(config)?;
    let _allocator = allocator(&root)?;
    opened(&root, path)
}
pub fn reserve(config: &Config, target: &Path, maximum: u64) -> Result<Fill> {
    let root = root(config)?;
    let _allocator = allocator(&root)?;
    let policy = policy(&root)?;
    if target.parent() != Some(root.as_path())
        || !valid_name(target.file_name().and_then(|s| s.to_str()).unwrap_or(""))
        || maximum == 0
        || maximum > policy.bytes
    {
        bail!("preview-cache-full")
    }
    let reservation = target.with_file_name(format!("{}.reserve", target.file_name().unwrap().to_string_lossy()));
    if target.is_file() && !reservation.exists() {
        return Ok(Fill {
            _cached: Some(opened(&root, target)?),
            root,
            target: target.to_path_buf(),
            reservation: None,
            maximum,
            complete: true,
        });
    }
    make_room(&root, policy, maximum, 1)?;
    if reservation.exists() {
        bail!("preview-cache-busy")
    }
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&reservation)?;
    if !lock(&file, libc::LOCK_EX)? {
        bail!("preview-cache-busy")
    };
    write!(file, "{maximum}")?;
    file.sync_all()?;
    Ok(Fill {
        root,
        target: target.to_path_buf(),
        reservation: Some((reservation, file)),
        maximum,
        complete: false,
        _cached: None,
    })
}
pub fn cleanup(config: &Config) -> Result<()> {
    if !config.root.join(".public-derivatives").exists() {
        return Ok(());
    }
    let root = root(config)?;
    let _allocator = allocator(&root)?;
    make_room(&root, policy(&root)?, 0, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(bytes: u64, entries: u64) -> (tempfile::TempDir, Config, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        let root = root(&config).unwrap();
        let mut file =
            OpenOptions::new().write(true).create_new(true).mode(0o600).open(root.join(".policy.json")).unwrap();
        file.write_all(&serde_json::to_vec(&Policy { v: 1, bytes, entries, ttl_seconds: 600 }).unwrap()).unwrap();
        (temp, config, root)
    }
    fn target(root: &Path, number: u64) -> PathBuf {
        root.join(format!("{number:064x}.bin"))
    }
    #[test]
    fn active_fills_reserve_capacity_and_duplicate_generation_is_rejected() {
        let (_t, c, r) = fixture(8, 2);
        let a = reserve(&c, &target(&r, 1), 6).unwrap();
        assert!(reserve(&c, &target(&r, 2), 3).is_err());
        assert!(reserve(&c, &target(&r, 1), 1).is_err());
        drop(a);
        assert!(reserve(&c, &target(&r, 2), 8).is_ok());
    }
    #[test]
    fn a_reader_keeps_evicted_bytes_accounted_until_its_descriptor_closes() {
        let (_t, c, r) = fixture(8, 2);
        let p = target(&r, 1);
        let fill = reserve(&c, &p, 8).unwrap();
        fs::write(&p, b"12345678").unwrap();
        fill.commit().unwrap();
        let file = open(&c, &p).unwrap();
        assert!(reserve(&c, &target(&r, 2), 1).is_err());
        assert_eq!(file.metadata().unwrap().len(), 8);
        drop(file);
        let _next = reserve(&c, &target(&r, 2), 8).unwrap();
        assert!(!p.exists());
    }
    #[test]
    fn too_large_or_cancelled_fill_cannot_leave_a_published_cache_entry() {
        let (_t, c, r) = fixture(8, 2);
        let p = target(&r, 1);
        let fill = reserve(&c, &p, 2).unwrap();
        fs::write(&p, b"too large").unwrap();
        assert!(fill.commit().is_err());
        assert!(!p.exists());
        let fill = reserve(&c, &p, 2).unwrap();
        fs::write(&p, b"ok").unwrap();
        drop(fill);
        assert!(!p.exists());
    }
    #[test]
    fn ready_cache_lookup_needs_no_new_output_reservation() {
        let (_t, c, r) = fixture(8, 1);
        let p = target(&r, 1);
        let fill = reserve(&c, &p, 8).unwrap();
        fs::write(&p, b"12345678").unwrap();
        fill.commit().unwrap();
        assert!(reserve(&c, &p, 8).unwrap().cached());
    }
    #[test]
    fn a_renamed_output_is_not_readable_until_the_fill_commits() {
        let (_t, c, r) = fixture(8, 2);
        let p = target(&r, 1);
        let fill = reserve(&c, &p, 8).unwrap();
        fs::write(&p, b"12345678").unwrap();
        assert!(open(&c, &p).is_err());
        assert!(reserve(&c, &p, 8).is_err());
        fill.commit().unwrap();
        assert!(open(&c, &p).is_ok());
    }
    #[test]
    fn orphan_reservation_and_expired_derivative_are_reclaimed() {
        let (_t, c, r) = fixture(8, 2);
        let p = target(&r, 1);
        fs::write(p.with_file_name(format!("{}.reserve", p.file_name().unwrap().to_string_lossy())), b"8").unwrap();
        let fill = reserve(&c, &p, 8).unwrap();
        fs::write(&p, b"12345678").unwrap();
        fill.commit().unwrap();
        let file = File::open(&p).unwrap();
        let old = libc::timespec { tv_sec: crate::auth::now() - 1000, tv_nsec: 0 };
        assert_eq!(unsafe { libc::futimens(file.as_raw_fd(), [old, old].as_ptr()) }, 0);
        cleanup(&c).unwrap();
        assert!(!p.exists());
    }
    #[test]
    fn public_cache_cannot_be_redirected_to_a_user_folder() {
        let temp = tempfile::tempdir().unwrap();
        let c = Config::test(temp.path());
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), c.root.join(".public-derivatives")).unwrap();
        assert!(root(&c).is_err());
    }
}
