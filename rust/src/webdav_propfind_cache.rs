use bytes::Bytes;
use dashmap::DashSet;
use once_cell::sync::Lazy;
use std::{
    collections::HashMap,
    ffi::CString,
    fs, io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc::{SyncSender, TrySendError, sync_channel},
    },
    thread,
    time::Duration,
};

pub type Key = (PathBuf, String, u8, Bytes);

static ENABLED: Lazy<bool> = Lazy::new(|| {
    std::env::var("NAS_DAV_PROPFIND_CACHE")
        .ok()
        .map(|value| !matches!(value.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no" | "off"))
        .unwrap_or(true)
});
static MAX_BYTES: Lazy<usize> = Lazy::new(|| {
    std::env::var("NAS_DAV_PROPFIND_CACHE_BYTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(64 * 1024 * 1024usize)
        .clamp(1024 * 1024, 512 * 1024 * 1024)
});
static MAX_ENTRIES: Lazy<usize> = Lazy::new(|| {
    std::env::var("NAS_DAV_PROPFIND_CACHE_ENTRIES").ok().and_then(|v| v.parse().ok()).unwrap_or(32usize).clamp(1, 64)
});
static MAX_WATCHES: Lazy<usize> = Lazy::new(|| {
    std::env::var("NAS_DAV_PROPFIND_CACHE_WATCHES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(32_768usize)
        .clamp(1024, 131_072)
});
static WATCHES: AtomicUsize = AtomicUsize::new(0);

const DIR_MASK: u32 = libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_MODIFY
    | libc::IN_CLOSE_WRITE
    | libc::IN_ATTRIB
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF
    | libc::IN_DONT_FOLLOW;
const FILE_MASK: u32 = libc::IN_MODIFY
    | libc::IN_CLOSE_WRITE
    | libc::IN_ATTRIB
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF
    | libc::IN_DONT_FOLLOW;
const STRUCTURAL_DIR_MASK: u32 = libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF
    | libc::IN_IGNORED
    | libc::IN_Q_OVERFLOW;
const STRUCTURAL_FILE_MASK: u32 = libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_IGNORED | libc::IN_Q_OVERFLOW;
const CONTENT_MASK: u32 = libc::IN_MODIFY | libc::IN_CLOSE_WRITE | libc::IN_ATTRIB;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WatchStatus {
    Clean,
    ContentDirty,
    StructuralDirty,
}

impl WatchStatus {
    fn merge(self, other: Self) -> Self {
        use WatchStatus::*;
        match (self, other) {
            (StructuralDirty, _) | (_, StructuralDirty) => StructuralDirty,
            (ContentDirty, _) | (_, ContentDirty) => ContentDirty,
            _ => Clean,
        }
    }
}

#[derive(Debug)]
struct FileStamp {
    path: PathBuf,
    dev: u64,
    ino: u64,
    len: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
    mode: u32,
}

impl FileStamp {
    fn new(path: PathBuf, metadata: &fs::Metadata) -> Self {
        Self {
            path,
            dev: metadata.dev(),
            ino: metadata.ino(),
            len: metadata.len(),
            mtime: metadata.mtime(),
            mtime_nsec: metadata.mtime_nsec(),
            ctime: metadata.ctime(),
            ctime_nsec: metadata.ctime_nsec(),
            mode: metadata.mode(),
        }
    }

    fn unchanged(&self) -> bool {
        let Ok(metadata) = fs::symlink_metadata(&self.path) else { return false };
        metadata.is_file()
            && !metadata.file_type().is_symlink()
            && metadata.nlink() == 1
            && metadata.dev() == self.dev
            && metadata.ino() == self.ino
            && metadata.len() == self.len
            && metadata.mtime() == self.mtime
            && metadata.mtime_nsec() == self.mtime_nsec
            && metadata.ctime() == self.ctime
            && metadata.ctime_nsec() == self.ctime_nsec
            && metadata.mode() == self.mode
    }
}

struct WatchSet {
    fd: OwnedFd,
    count: usize,
    dir_wd: i32,
}

impl Drop for WatchSet {
    fn drop(&mut self) {
        if self.count != 0 {
            WATCHES.fetch_sub(self.count, Ordering::AcqRel);
        }
    }
}

struct Entry {
    document: Bytes,
    watch: WatchSet,
    dirty: bool,
}

struct State {
    entries: HashMap<Key, Entry>,
    bytes: usize,
}

impl State {
    fn new() -> Self {
        Self { entries: HashMap::new(), bytes: 0 }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    fn remove(&mut self, key: &Key) -> Option<Entry> {
        let entry = self.entries.remove(key)?;
        self.bytes = self.bytes.saturating_sub(entry.document.len());
        Some(entry)
    }
}

static STATE: Lazy<Mutex<State>> = Lazy::new(|| Mutex::new(State::new()));
static ARMING: Lazy<DashSet<Key>> = Lazy::new(DashSet::new);

struct ArmingGuard(Key);
impl Drop for ArmingGuard {
    fn drop(&mut self) {
        ARMING.remove(&self.0);
    }
}

fn try_reserve_watch() -> bool {
    let mut current = WATCHES.load(Ordering::Relaxed);
    loop {
        if current >= *MAX_WATCHES {
            return false;
        }
        match WATCHES.compare_exchange_weak(current, current + 1, Ordering::AcqRel, Ordering::Relaxed) {
            Ok(_) => return true,
            Err(next) => current = next,
        }
    }
}

fn reserve_watch() -> bool {
    if try_reserve_watch() {
        return true;
    }
    // Stay within a process-local watch budget. Never block a request waiting for cache state.
    if let Ok(mut state) = STATE.try_lock() {
        state.clear();
    }
    try_reserve_watch()
}

impl WatchSet {
    fn new() -> Option<Self> {
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return None;
        }
        Some(Self { fd: unsafe { OwnedFd::from_raw_fd(raw) }, count: 0, dir_wd: -1 })
    }

    fn add(&mut self, path: &Path, mask: u32) -> Option<i32> {
        if !reserve_watch() {
            return None;
        }
        let Ok(raw) = CString::new(path.as_os_str().as_bytes()) else {
            WATCHES.fetch_sub(1, Ordering::AcqRel);
            return None;
        };
        let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), raw.as_ptr(), mask) };
        if wd < 0 {
            WATCHES.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        self.count = self.count.saturating_add(1);
        Some(wd)
    }

    fn add_directory(&mut self, path: &Path) -> bool {
        let Some(wd) = self.add(path, DIR_MASK) else { return false };
        self.dir_wd = wd;
        true
    }

    fn add_file(&mut self, path: &Path) -> bool {
        self.add(path, FILE_MASK).is_some()
    }

    fn status(&mut self) -> WatchStatus {
        let mut words = [0u64; 8192];
        let mut status = WatchStatus::Clean;
        loop {
            let rc =
                unsafe { libc::read(self.fd.as_raw_fd(), words.as_mut_ptr().cast(), std::mem::size_of_val(&words)) };
            if rc < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::WouldBlock {
                    return status;
                }
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return WatchStatus::StructuralDirty;
            }
            if rc == 0 {
                return WatchStatus::StructuralDirty;
            }
            let bytes = unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), rc as usize) };
            let mut offset = 0usize;
            while offset + std::mem::size_of::<libc::inotify_event>() <= bytes.len() {
                let event =
                    unsafe { std::ptr::read_unaligned(bytes.as_ptr().add(offset).cast::<libc::inotify_event>()) };
                let total = std::mem::size_of::<libc::inotify_event>().saturating_add(event.len as usize);
                if total == 0 || offset.saturating_add(total) > bytes.len() {
                    return WatchStatus::StructuralDirty;
                }
                let event_status = if event.mask & libc::IN_Q_OVERFLOW != 0 {
                    WatchStatus::StructuralDirty
                } else if event.wd == self.dir_wd {
                    if event.mask & STRUCTURAL_DIR_MASK != 0 {
                        WatchStatus::StructuralDirty
                    } else if event.mask & CONTENT_MASK != 0 {
                        WatchStatus::ContentDirty
                    } else {
                        WatchStatus::StructuralDirty
                    }
                } else if event.mask & STRUCTURAL_FILE_MASK != 0 {
                    WatchStatus::StructuralDirty
                } else if event.mask & CONTENT_MASK != 0 {
                    WatchStatus::ContentDirty
                } else {
                    WatchStatus::StructuralDirty
                };
                status = status.merge(event_status);
                offset += total;
            }
        }
    }
}

const ASYNC_ARM_THRESHOLD: usize = 512;

pub struct Builder {
    watch: Option<WatchSet>,
    reuse: bool,
    files: Vec<FileStamp>,
    deferred: bool,
}

impl Builder {
    pub fn prepare_files(&mut self, count: usize) {
        if !self.reuse {
            self.deferred = count >= ASYNC_ARM_THRESHOLD;
        }
    }

    pub fn watch_file_path(&mut self, path: &Path) -> bool {
        if self.reuse || self.deferred {
            return true;
        }
        self.watch.as_mut().is_some_and(|watch| watch.add_file(path))
    }

    pub fn record_file(&mut self, path: PathBuf, metadata: &fs::Metadata) -> bool {
        if self.reuse || !self.deferred {
            return true;
        }
        if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.nlink() != 1 {
            return false;
        }
        self.files.push(FileStamp::new(path, metadata));
        true
    }

    fn finish(mut self) -> Option<WatchSet> {
        let mut watch = self.watch.take()?;
        if self.deferred {
            for file in self.files {
                // Add the inode watch before the second metadata read. If an external hardlink
                // appears before this point, the metadata comparison catches it; if it appears
                // after the watch is armed, IN_ATTRIB catches it. The final status drain closes
                // the remaining race before cache publication.
                if !watch.add_file(&file.path) || !file.unchanged() {
                    return None;
                }
            }
        }
        if watch.status() == WatchStatus::Clean { Some(watch) } else { None }
    }
}

pub fn lookup(key: &Key) -> Option<Bytes> {
    if !*ENABLED || key.2 != 1 {
        return None;
    }
    let Ok(mut state) = STATE.try_lock() else { return None };
    let status = {
        let entry = state.entries.get_mut(key)?;
        if entry.dirty {
            return None;
        }
        let status = entry.watch.status();
        if status == WatchStatus::Clean {
            return Some(entry.document.clone());
        }
        status
    };
    match status {
        WatchStatus::Clean => unreachable!(),
        WatchStatus::ContentDirty => {
            if let Some(entry) = state.entries.get_mut(key) {
                entry.dirty = true;
            }
        }
        WatchStatus::StructuralDirty => {
            state.remove(key);
        }
    }
    None
}

fn fresh_builder(path: &Path, depth: u8) -> Option<Builder> {
    if !*ENABLED || depth != 1 {
        return None;
    }
    let mut watch = WatchSet::new()?;
    if !watch.add_directory(path) {
        return None;
    }
    Some(Builder { watch: Some(watch), reuse: false, files: Vec::new(), deferred: false })
}

#[cfg(test)]
pub fn begin(path: &Path, depth: u8) -> Option<Builder> {
    fresh_builder(path, depth)
}

pub fn begin_for_key(key: &Key, path: &Path, depth: u8) -> Option<Builder> {
    if !*ENABLED || depth != 1 {
        return None;
    }

    // A file-only mutation keeps the exact directory membership and already-armed inode watches.
    // Reuse them; a structural event always discards the cache entry and rebuilds the watch set.
    if let Ok(mut state) = STATE.try_lock() {
        let reusable = state.entries.get(key).is_some_and(|entry| entry.dirty);
        if reusable {
            if let Some(mut entry) = state.remove(key) {
                if entry.watch.status() != WatchStatus::StructuralDirty {
                    return Some(Builder { watch: Some(entry.watch), reuse: true, files: Vec::new(), deferred: false });
                }
            }
        }
    }
    fresh_builder(path, depth)
}

const ARM_QUEUE_DEPTH: usize = 4;
static ARM_DELAY: Lazy<Duration> = Lazy::new(|| {
    let milliseconds = std::env::var("NAS_DAV_PROPFIND_ARM_DELAY_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(100)
        .min(5_000);
    Duration::from_millis(milliseconds)
});

struct ArmJob {
    key: Key,
    builder: Builder,
    value: Bytes,
}

fn finish_store(key: Key, builder: Builder, value: Bytes, background: bool) {
    // Background jobs own their marker until every exit path has finished. Keeping marker
    // cleanup independent from STATE prevents a full/disconnected queue or poisoned cache
    // mutex from leaving a key permanently stuck in the "arming" state.
    let _arming_guard = background.then(|| ArmingGuard(key.clone()));
    let Some(mut watch) = builder.finish() else { return };
    let state_lock = if background { STATE.lock().ok() } else { STATE.try_lock().ok() };
    let Some(mut state) = state_lock else { return };
    // Recheck after acquiring state. Any mutation racing watch installation or publication
    // prevents a stale document from becoming visible.
    if watch.status() != WatchStatus::Clean {
        return;
    }
    state.remove(&key);
    if state.entries.len() >= *MAX_ENTRIES || state.bytes.saturating_add(value.len()) > *MAX_BYTES {
        state.clear();
    }
    state.bytes = state.bytes.saturating_add(value.len());
    state.entries.insert(key, Entry { document: value, watch, dirty: false });
}

fn try_send_arm(sender: &SyncSender<ArmJob>, job: ArmJob) {
    let key = job.key.clone();
    match sender.try_send(job) {
        Ok(()) => {}
        Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
            // The job was not accepted, so no background guard can own cleanup.
            ARMING.remove(&key);
        }
    }
}

static ARM_QUEUE: Lazy<SyncSender<ArmJob>> = Lazy::new(|| {
    let (sender, receiver) = sync_channel::<ArmJob>(ARM_QUEUE_DEPTH);
    let _ = thread::Builder::new().name("shnas-dav-cache-arm".into()).spawn(move || {
        while let Ok(job) = receiver.recv() {
            if !ARM_DELAY.is_zero() {
                thread::sleep(*ARM_DELAY);
            }
            finish_store(job.key, job.builder, job.value, true);
        }
    });
    sender
});

pub fn store_if_unchanged(key: Key, builder: Builder, value: Bytes, cacheable: bool) {
    if !*ENABLED || !cacheable || key.2 != 1 || value.len() > *MAX_BYTES {
        return;
    }
    // Small directories and content-only rebuilds stay synchronous. Large first populations
    // return the response immediately and arm expensive per-file watches on one bounded worker.
    let background = !builder.reuse && builder.deferred;
    if !background {
        finish_store(key, builder, value, false);
        return;
    }
    {
        let Ok(state) = STATE.try_lock() else { return };
        if state.entries.contains_key(&key) || !ARMING.insert(key.clone()) {
            return;
        }
    }
    let job = ArmJob { key, builder, value };
    try_send_arm(&ARM_QUEUE, job);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, thread, time::Duration};

    fn eventually_status(watch: &mut WatchSet, expected: WatchStatus) -> bool {
        for _ in 0..100 {
            let status = watch.status();
            if status == expected || status == WatchStatus::StructuralDirty {
                return status == expected;
            }
            thread::sleep(Duration::from_millis(2));
        }
        false
    }

    fn watched_file(root: &Path) -> (WatchSet, PathBuf) {
        let path = root.join("a.txt");
        fs::write(&path, b"a").unwrap();
        let mut watch = WatchSet::new().unwrap();
        assert!(watch.add_directory(root));
        assert!(watch.add_file(&path));
        (watch, path)
    }

    #[test]
    fn full_arm_queue_releases_marker_without_cache_state_lock() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let key: Key = (root.to_path_buf(), "home".into(), 1, Bytes::new());
        let builder = begin(root, 1).unwrap();
        let (sender, _receiver) = sync_channel::<ArmJob>(0);
        assert!(ARMING.insert(key.clone()));
        try_send_arm(&sender, ArmJob { key: key.clone(), builder, value: Bytes::from_static(b"x") });
        assert!(!ARMING.contains(&key));
    }

    #[test]
    fn disconnected_arm_queue_releases_marker() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let key: Key = (root.to_path_buf(), "home".into(), 1, Bytes::new());
        let builder = begin(root, 1).unwrap();
        let (sender, receiver) = sync_channel::<ArmJob>(1);
        drop(receiver);
        assert!(ARMING.insert(key.clone()));
        try_send_arm(&sender, ArmJob { key: key.clone(), builder, value: Bytes::from_static(b"x") });
        assert!(!ARMING.contains(&key));
    }

    #[test]
    fn background_finish_success_releases_marker() {
        if let Ok(mut state) = STATE.try_lock() {
            state.clear();
        }
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let path = root.join("a.txt");
        fs::write(&path, b"a").unwrap();
        let metadata = fs::symlink_metadata(&path).unwrap();
        let key: Key = (root.to_path_buf(), "home".into(), 1, Bytes::new());
        let mut builder = begin(root, 1).unwrap();
        builder.prepare_files(ASYNC_ARM_THRESHOLD);
        assert!(builder.watch_file_path(&path));
        assert!(builder.record_file(path, &metadata));
        assert!(ARMING.insert(key.clone()));
        finish_store(key.clone(), builder, Bytes::from_static(b"ok"), true);
        assert!(!ARMING.contains(&key));
        assert_eq!(lookup(&key), Some(Bytes::from_static(b"ok")));
    }

    #[test]
    fn background_finish_failure_releases_marker() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let path = root.join("a.txt");
        fs::write(&path, b"a").unwrap();
        let metadata = fs::symlink_metadata(&path).unwrap();
        let key: Key = (root.to_path_buf(), "home".into(), 1, Bytes::new());
        let mut builder = begin(root, 1).unwrap();
        builder.prepare_files(ASYNC_ARM_THRESHOLD);
        assert!(builder.watch_file_path(&path));
        assert!(builder.record_file(path.clone(), &metadata));
        fs::write(&path, b"changed-before-arm").unwrap();
        assert!(ARMING.insert(key.clone()));
        finish_store(key.clone(), builder, Bytes::from_static(b"stale"), true);
        assert!(!ARMING.contains(&key));
        assert_eq!(lookup(&key), None);
    }

    #[test]
    fn directory_watch_captures_existing_child_write_without_inode_watch() {
        use std::io::Write;
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let path = root.join("a.txt");
        fs::write(&path, b"a").unwrap();
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        let mut watch = WatchSet::new().unwrap();
        assert!(watch.add_directory(root));
        file.write_all(b"changed").unwrap();
        file.sync_all().unwrap();
        assert!(eventually_status(&mut watch, WatchStatus::ContentDirty));
    }

    #[test]
    fn delayed_inode_arm_rejects_external_hardlink_modify_and_remove_race() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("source");
        let other = temporary.path().join("other");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&other).unwrap();
        let path = root.join("a.txt");
        fs::write(&path, b"a").unwrap();
        let metadata = fs::symlink_metadata(&path).unwrap();
        let mut builder = begin(&root, 1).unwrap();
        builder.prepare_files(ASYNC_ARM_THRESHOLD);
        assert!(builder.watch_file_path(&path));
        assert!(builder.record_file(path.clone(), &metadata));
        let link = other.join("link.txt");
        fs::hard_link(&path, &link).unwrap();
        fs::write(&link, b"changed-through-external-link").unwrap();
        fs::remove_file(&link).unwrap();
        assert!(builder.finish().is_none(), "metadata recheck must reject pre-arm external alias mutations");
    }

    #[test]
    fn directory_create_is_structural() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let (mut watch, _) = watched_file(root);
        fs::write(root.join("new.txt"), b"new").unwrap();
        assert!(eventually_status(&mut watch, WatchStatus::StructuralDirty));
    }

    #[test]
    fn file_modify_is_content_dirty() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let (mut watch, path) = watched_file(root);
        fs::write(&path, b"changed").unwrap();
        assert!(eventually_status(&mut watch, WatchStatus::ContentDirty));
    }

    #[test]
    fn external_hardlink_is_content_dirty() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("source");
        let other = temporary.path().join("other");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&other).unwrap();
        let (mut watch, path) = watched_file(&source);
        fs::hard_link(&path, other.join("link.txt")).unwrap();
        assert!(eventually_status(&mut watch, WatchStatus::ContentDirty));
    }

    #[test]
    fn content_dirty_entry_reuses_watch_set() {
        if let Ok(mut state) = STATE.try_lock() {
            state.clear();
        }
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let path = root.join("a.txt");
        fs::write(&path, b"a").unwrap();
        let key: Key = (root.to_path_buf(), "home".into(), 1, Bytes::new());
        let mut builder = begin_for_key(&key, root, 1).unwrap();
        assert!(!builder.reuse);
        assert!(builder.watch_file_path(&path));
        store_if_unchanged(key.clone(), builder, Bytes::from_static(b"old"), true);
        assert_eq!(lookup(&key), Some(Bytes::from_static(b"old")));
        fs::write(&path, b"changed").unwrap();
        for _ in 0..100 {
            if lookup(&key).is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        let builder = begin_for_key(&key, root, 1).unwrap();
        assert!(builder.reuse, "file-only invalidation should retain the inode watch set");
    }

    #[test]
    fn structural_dirty_entry_rebuilds_watch_set() {
        if let Ok(mut state) = STATE.try_lock() {
            state.clear();
        }
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let path = root.join("a.txt");
        fs::write(&path, b"a").unwrap();
        let key: Key = (root.to_path_buf(), "home".into(), 1, Bytes::new());
        let mut builder = begin_for_key(&key, root, 1).unwrap();
        assert!(builder.watch_file_path(&path));
        store_if_unchanged(key.clone(), builder, Bytes::from_static(b"old"), true);
        fs::write(root.join("new.txt"), b"new").unwrap();
        for _ in 0..100 {
            if lookup(&key).is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        let builder = begin_for_key(&key, root, 1).unwrap();
        assert!(!builder.reuse, "directory membership changes require a new watch set");
    }
}
