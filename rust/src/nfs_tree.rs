//! The files of one folder shared over NFS, or opened over SFTP.
//!
//! SFTP names files by their paths (`open_at` and the functions that take an opened folder). NFS does not:
//! a client names a file by a handle it keeps for weeks, across restarts of this server. The handle
//! holds the inode number and the time the file was made, never a path. This module remembers where
//! those files are and opens them from the shared folder downwards, following no link and checking
//! afterwards that it is still the same file. A handle made up by a client therefore reaches
//! nothing outside the folder, and nothing in it that the web page hides.
//!
//! Every function here may wait for the disk and belongs on a blocking thread.
use crate::paths;
use bytes::Bytes;
use nfs3_types::nfs3::{nfsstat3 as Status, nfstime3};
use nix::{
    errno::Errno,
    fcntl::{OFlag, OpenHow, ResolveFlag, openat, openat2, renameat},
    sys::stat::{Mode, futimens, mkdirat},
    sys::time::TimeSpec,
    unistd::{UnlinkatFlags, unlinkat},
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::{CString, OsStr, OsString},
    fs::File,
    hash::{Hash, Hasher},
    io,
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::DirEntryExt, fs::FileExt},
    },
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub type Answer<T> = Result<T, Status>;

/// Where deleted files go, the same place as those deleted over SMB.
pub const RECYCLE: &str = "#recycle";
const DEEPEST: usize = 256;
/// Remembered files before the ones not used lately are forgotten. They are found again on disk.
const REMEMBERED: usize = 200_000;
const OPEN_FILES: usize = 128;
const KEEP_OPEN: Duration = Duration::from_secs(3);
/// An open file is looked for again under its name after this. Somebody may have replaced it.
const TRUSTED: Duration = Duration::from_secs(1);
const LISTINGS: usize = 8;
/// A folder that changed this recently may change again without another time to tell.
const SETTLED: Duration = Duration::from_secs(2);
/// A file that was not found is not searched for again before this.
const GONE: Duration = Duration::from_secs(60);

/// Counts every time the disk refused what was already answered as written.
static FAILURES: AtomicU64 = AtomicU64::new(0);
pub fn failures() -> u64 {
    FAILURES.load(Ordering::SeqCst)
}
fn synced(result: io::Result<()>) -> Answer<()> {
    result.map_err(|error| {
        FAILURES.fetch_add(1, Ordering::SeqCst);
        failed(error)
    })
}
/// Names made, changed or deleted in a folder must be on the disk before the answer.
fn settle(folder: &OwnedFd) -> Answer<()> {
    nix::unistd::fsync(folder).map_err(status_of)
}

/// A file, whatever it is called and wherever it is in the folder. The time it was made tells it
/// apart from a later file that got the same inode number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileId {
    pub ino: u64,
    pub born: i64,
}

#[derive(Clone, Copy, Debug)]
pub struct Attr {
    pub id: FileId,
    pub directory: bool,
    pub file: bool,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub links: u32,
    pub size: u64,
    pub used: u64,
    pub accessed: nfstime3,
    pub modified: nfstime3,
    pub changed: nfstime3,
}

struct Place {
    parent: FileId,
    name: OsString,
}

#[derive(Default)]
struct Places {
    recent: HashMap<FileId, Place>,
    older: HashMap<FileId, Place>,
}
impl Places {
    fn put(&mut self, id: FileId, parent: FileId, name: &OsStr) {
        if self.recent.len() >= REMEMBERED {
            self.older = std::mem::take(&mut self.recent);
        }
        self.recent.insert(id, Place { parent, name: name.to_owned() });
    }
    fn get(&mut self, id: FileId) -> Option<(FileId, OsString)> {
        if let Some(place) = self.older.remove(&id)
            && !self.recent.contains_key(&id)
        {
            self.put(id, place.parent, &place.name);
        }
        self.recent.get(&id).map(|place| (place.parent, place.name.clone()))
    }
    fn forget(&mut self, id: FileId) {
        self.recent.remove(&id);
        self.older.remove(&id);
    }
}

/// Files with a handle from before a restart, or moved by somebody else, being looked for.
#[derive(Default)]
struct Lost {
    wanted: HashSet<FileId>,
    /// Not found once. Something may have moved past the search, so it is looked for once more.
    missed: HashSet<FileId>,
    gone: HashMap<FileId, Instant>,
    searching: bool,
    rest_until: Option<Instant>,
}

struct OpenFile {
    id: FileId,
    write: bool,
    file: Arc<File>,
    used: Instant,
    seen: Instant,
}

pub struct Entry {
    /// Where to go on after this entry. It depends on the name only, so it stays valid while others
    /// come and go.
    pub cookie: u64,
    pub name: OsString,
    pub ino: u64,
}
struct Listing {
    id: FileId,
    changed: (nfstime3, nfstime3),
    entries: Arc<Vec<Entry>>,
}

pub struct Tree {
    path: PathBuf,
    root: OwnedFd,
    top: FileId,
    device: (u32, u32),
    places: Mutex<Places>,
    lost: Mutex<Lost>,
    open: Mutex<Vec<OpenFile>>,
    listings: Mutex<VecDeque<Listing>>,
}

/// What a client asks to change. Owners are not among it: all files belong to the NAS.
#[derive(Clone, Copy, Debug, Default)]
pub struct Change {
    pub executable: Option<bool>,
    pub size: Option<u64>,
    pub accessed: Option<Moment>,
    pub modified: Option<Moment>,
}
impl Change {
    fn is_something(&self) -> bool {
        self.executable.is_some() || self.size.is_some() || self.accessed.is_some() || self.modified.is_some()
    }
}
#[derive(Clone, Copy, Debug)]
pub enum Moment {
    Now,
    At(nfstime3),
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn status_of(error: Errno) -> Status {
    match error {
        Errno::ENOENT => Status::NFS3ERR_NOENT,
        Errno::EACCES | Errno::ELOOP => Status::NFS3ERR_ACCES,
        Errno::EPERM => Status::NFS3ERR_PERM,
        Errno::EEXIST => Status::NFS3ERR_EXIST,
        Errno::EXDEV => Status::NFS3ERR_XDEV,
        Errno::ENOTDIR => Status::NFS3ERR_NOTDIR,
        Errno::EISDIR => Status::NFS3ERR_ISDIR,
        Errno::EINVAL => Status::NFS3ERR_INVAL,
        Errno::EFBIG => Status::NFS3ERR_FBIG,
        Errno::ENOSPC => Status::NFS3ERR_NOSPC,
        Errno::EDQUOT => Status::NFS3ERR_DQUOT,
        Errno::EROFS => Status::NFS3ERR_ROFS,
        Errno::ENAMETOOLONG => Status::NFS3ERR_NAMETOOLONG,
        Errno::ENOTEMPTY => Status::NFS3ERR_NOTEMPTY,
        Errno::ESTALE => Status::NFS3ERR_STALE,
        // Out of descriptors or memory for the moment: the client asks again by itself.
        Errno::EMFILE | Errno::ENFILE | Errno::ENOMEM | Errno::EAGAIN => Status::NFS3ERR_JUKEBOX,
        _ => Status::NFS3ERR_IO,
    }
}
fn failed(error: io::Error) -> Status {
    status_of(Errno::from_raw(error.raw_os_error().unwrap_or(libc::EIO)))
}

fn time_of(value: &libc::statx_timestamp) -> nfstime3 {
    nfstime3 { seconds: u32::try_from(value.tv_sec).unwrap_or(0), nseconds: value.tv_nsec }
}

/// The attributes of `name` in a folder, or of the folder itself for an empty name.
pub(crate) fn look(folder: BorrowedFd<'_>, name: &OsStr) -> nix::Result<(Attr, (u32, u32))> {
    let name = CString::new(name.as_bytes()).map_err(|_| Errno::EINVAL)?;
    let mut found = std::mem::MaybeUninit::<libc::statx>::zeroed();
    // SAFETY: the name ends with a zero byte and the kernel fills the whole structure or fails.
    let result = unsafe {
        libc::statx(
            folder.as_raw_fd(),
            name.as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW | libc::AT_EMPTY_PATH | libc::AT_NO_AUTOMOUNT,
            libc::STATX_BASIC_STATS | libc::STATX_BTIME,
            found.as_mut_ptr(),
        )
    };
    Errno::result(result)?;
    // SAFETY: zeroed is a valid value and the call succeeded.
    let found = unsafe { found.assume_init() };
    let kind = u32::from(found.stx_mode) & libc::S_IFMT;
    let born = if found.stx_mask & libc::STATX_BTIME != 0 {
        found.stx_btime.tv_sec.wrapping_mul(1_000_000_000).wrapping_add(i64::from(found.stx_btime.tv_nsec))
    } else {
        0
    };
    Ok((
        Attr {
            id: FileId { ino: found.stx_ino, born },
            directory: kind == libc::S_IFDIR,
            file: kind == libc::S_IFREG,
            mode: u32::from(found.stx_mode) & 0o777,
            uid: found.stx_uid,
            gid: found.stx_gid,
            links: found.stx_nlink,
            size: found.stx_size,
            used: found.stx_blocks.saturating_mul(512),
            accessed: time_of(&found.stx_atime),
            modified: time_of(&found.stx_mtime),
            changed: time_of(&found.stx_ctime),
        },
        (found.stx_dev_major, found.stx_dev_minor),
    ))
}

/// Renames without replacing anything.
fn rename_new(from: BorrowedFd<'_>, name: &OsStr, to: BorrowedFd<'_>, new: &OsStr) -> nix::Result<()> {
    let text = |name: &OsStr| CString::new(name.as_bytes()).map_err(|_| Errno::EINVAL);
    let (name, new) = (text(name)?, text(new)?);
    // SAFETY: both names end with a zero byte and live until the call returns.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            from.as_raw_fd(),
            name.as_ptr(),
            to.as_raw_fd(),
            new.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    Errno::result(result).map(drop)
}

/// Whether the web page would not show this path either.
pub(crate) fn hidden(path: &Path) -> bool {
    paths::reserved_scope_path(path)
        || path
            .components()
            .next()
            .is_some_and(|first| first.as_os_str().as_bytes().starts_with(b".shnas.db") || first.as_os_str() == ".zfs")
        || path.to_str().is_none()
}

/// Whether a client may give this name to something in this folder.
pub(crate) fn new_name(folder: &Path, name: &OsStr) -> Answer<()> {
    let text = name.to_str().ok_or(Status::NFS3ERR_INVAL)?;
    paths::valid_name(text).map_err(|_| Status::NFS3ERR_INVAL)?;
    if text.len() > 255 {
        Err(Status::NFS3ERR_NAMETOOLONG)
    } else if hidden(&folder.join(name)) {
        Err(Status::NFS3ERR_ACCES)
    } else {
        Ok(())
    }
}

/// Files programs throw away by the thousand. The same as for SMB, and what NFS itself leaves behind.
fn worthless(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    name.ends_with(".tmp")
        || name.starts_with("~$")
        || name.starts_with("._")
        || name.starts_with(".nfs")
        || name == ".DS_Store"
}

/// What a deleted file is called when others of its name were deleted before. The same as for SMB,
/// but a long name gets shorter instead of making the file impossible to delete.
fn recycled_name(name: &OsStr, number: u32) -> OsString {
    if number == 0 {
        return name.to_owned();
    }
    let (start, name) = (format!("Copy #{number} of "), name.to_string_lossy());
    let (stem, end) = match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= 20 => name.split_at(dot),
        _ => (&*name, ""),
    };
    let mut room = stem.len().min(255 - start.len() - end.len());
    while !stem.is_char_boundary(room) {
        room -= 1;
    }
    format!("{start}{}{end}", &stem[..room]).into()
}

/// Names to try in `#recycle`, one after another. After a few it is the time instead of a count: a file
/// that is deleted every minute would need more tries every time.
fn other_names(name: &OsStr) -> impl Iterator<Item = OsString> {
    let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |now| now.as_millis() as u32);
    (0..20).chain((1..200).map(move |step| now.wrapping_add(step))).map(move |number| recycled_name(name, number))
}

fn cookie_of(name: &OsStr) -> u64 {
    let mut hash = std::hash::DefaultHasher::new();
    name.as_bytes().hash(&mut hash);
    // Some clients read this as a signed number, and the first few mean something else.
    (hash.finish() >> 2).max(16)
}

impl Tree {
    pub fn open(path: &Path) -> io::Result<Self> {
        let root: OwnedFd = nix::fcntl::open(
            path,
            OFlag::O_PATH | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )?;
        let (attr, device) = look(root.as_fd(), OsStr::new(""))?;
        Ok(Self {
            path: path.to_owned(),
            root,
            top: attr.id,
            device,
            places: Mutex::default(),
            lost: Mutex::default(),
            open: Mutex::default(),
            listings: Mutex::default(),
        })
    }
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    pub fn top(&self) -> FileId {
        self.top
    }
    /// Whether the folder is still the one that was opened. A folder moved to another disk is not.
    pub fn current(&self) -> bool {
        look(self.root.as_fd(), self.path.as_os_str())
            .is_ok_and(|(now, device)| now.id == self.top && device == self.device)
    }
    /// Whether a new file can be told from a deleted one that had the same number. Without that a
    /// client could write into a file it never opened.
    pub fn tells_files_apart(&self) -> bool {
        self.top.born != 0
    }

    /// Opens something below the folder, and follows no link on the way.
    pub(crate) fn open_at(&self, path: &Path, flags: OFlag) -> nix::Result<OwnedFd> {
        let path = if path.as_os_str().is_empty() { Path::new(".") } else { path };
        let how = OpenHow::new().flags(flags | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW).resolve(
            ResolveFlag::RESOLVE_BENEATH
                | ResolveFlag::RESOLVE_NO_SYMLINKS
                | ResolveFlag::RESOLVE_NO_MAGICLINKS
                | ResolveFlag::RESOLVE_NO_XDEV,
        );
        openat2(self.root.as_fd(), path, how)
    }

    /// Where a file is as far as this server knows. Asks for a search when it does not.
    fn path_of(&self, id: FileId) -> Answer<PathBuf> {
        if id == self.top {
            return Ok(PathBuf::new());
        }
        let mut names = Vec::new();
        {
            let mut places = locked(&self.places);
            let mut at = id;
            while at != self.top {
                let Some((parent, name)) = places.get(at).filter(|_| names.len() < DEEPEST) else {
                    drop(places);
                    return Err(self.lose(id));
                };
                names.push(name);
                at = parent;
            }
        }
        let path = names.iter().rev().collect::<PathBuf>();
        if hidden(&path) { Err(Status::NFS3ERR_STALE) } else { Ok(path) }
    }

    /// Opens a file and makes sure it is the one the handle means.
    fn open_id(&self, id: FileId, flags: OFlag) -> Answer<(OwnedFd, Attr, PathBuf)> {
        let path = self.path_of(id)?;
        let opened = match self.open_at(&path, flags) {
            Ok(opened) => opened,
            Err(Errno::ENOTDIR) if self.is_file(id, &path) => return Err(Status::NFS3ERR_NOTDIR),
            Err(Errno::ENOENT | Errno::ENOTDIR | Errno::ELOOP) => {
                locked(&self.places).forget(id);
                return Err(self.lose(id));
            }
            Err(error) => return Err(status_of(error)),
        };
        let (attr, _) = look(opened.as_fd(), OsStr::new("")).map_err(status_of)?;
        if attr.id != id {
            locked(&self.places).forget(id);
            return Err(self.lose(id));
        }
        Ok((opened, attr, path))
    }
    fn folder(&self, id: FileId) -> Answer<(OwnedFd, Attr, PathBuf)> {
        self.open_id(id, OFlag::O_RDONLY | OFlag::O_DIRECTORY)
    }
    /// Opened as a folder a file looks lost, but it is only no folder.
    fn is_file(&self, id: FileId, path: &Path) -> bool {
        self.open_at(path, OFlag::O_PATH)
            .and_then(|opened| look(opened.as_fd(), OsStr::new("")))
            .is_ok_and(|(attr, _)| attr.id == id && !attr.directory)
    }
    pub fn attributes(&self, id: FileId) -> Answer<Attr> {
        Ok(self.open_id(id, OFlag::O_PATH)?.1)
    }

    /// Remembers that a file is looked for. The client is told to ask again in a moment.
    fn lose(&self, id: FileId) -> Status {
        let mut lost = locked(&self.lost);
        lost.gone.retain(|_, since| since.elapsed() < GONE);
        if lost.gone.contains_key(&id) {
            return Status::NFS3ERR_STALE;
        }
        // Made-up handles must not make this grow without end.
        if lost.wanted.len() < 4096 {
            lost.wanted.insert(id);
        }
        Status::NFS3ERR_JUKEBOX
    }
    /// Whether somebody has to call `search`.
    pub fn should_search(&self) -> bool {
        let mut lost = locked(&self.lost);
        let now = Instant::now();
        let start = !lost.searching && !lost.wanted.is_empty() && lost.rest_until.is_none_or(|until| until <= now);
        lost.searching |= start;
        start
    }
    /// Walks the folder once for every file that is looked for. Rests ten times as long afterwards.
    pub fn search(&self) {
        let began = Instant::now();
        let wanted = locked(&self.lost).wanted.clone();
        let numbers = wanted.iter().map(|id| id.ino).collect::<HashSet<_>>();
        let mut found = HashSet::new();
        let mut folders = vec![PathBuf::new()];
        while let Some(path) = folders.pop() {
            if found.len() == wanted.len() {
                break;
            }
            if path.components().count() >= DEEPEST {
                continue;
            }
            let Ok(folder) = self.open_at(&path, OFlag::O_RDONLY | OFlag::O_DIRECTORY) else { continue };
            let Ok(entries) = std::fs::read_dir(format!("/proc/self/fd/{}", folder.as_raw_fd())) else { continue };
            for entry in entries.flatten() {
                let directory = entry.file_type().is_ok_and(|kind| kind.is_dir());
                if !directory && !numbers.contains(&entry.ino()) {
                    continue;
                }
                let name = entry.file_name();
                let below = path.join(&name);
                if hidden(&below) {
                    continue;
                }
                let Ok((attr, device)) = look(folder.as_fd(), &name) else { continue };
                if device != self.device {
                    continue;
                }
                if wanted.contains(&attr.id) {
                    self.remember_path(&below);
                    found.insert(attr.id);
                }
                if attr.directory {
                    folders.push(below);
                }
            }
        }
        let mut lost = locked(&self.lost);
        for id in wanted {
            if found.contains(&id) {
                lost.missed.remove(&id);
            } else if lost.missed.remove(&id) {
                lost.gone.insert(id, Instant::now());
            } else {
                lost.missed.insert(id);
                continue;
            }
            lost.wanted.remove(&id);
        }
        lost.searching = false;
        lost.rest_until = Some(Instant::now() + began.elapsed() * 10);
    }
    /// Remembers a file and every folder above it.
    fn remember_path(&self, path: &Path) {
        let (mut parent, mut at) = (self.top, PathBuf::new());
        for part in path.components() {
            at.push(part);
            let Ok(opened) = self.open_at(&at, OFlag::O_PATH) else { return };
            let Ok((attr, _)) = look(opened.as_fd(), OsStr::new("")) else { return };
            locked(&self.places).put(attr.id, parent, part.as_os_str());
            parent = attr.id;
        }
    }

    pub fn lookup(&self, folder: FileId, name: &OsStr) -> Answer<(Attr, Attr)> {
        let (opened, above, path) = self.folder(folder)?;
        if name == "." {
            return Ok((above, above));
        }
        if name == ".." {
            let parent = if folder == self.top {
                self.top
            } else {
                locked(&self.places).get(folder).map_or(self.top, |(parent, _)| parent)
            };
            return Ok((self.attributes(parent)?, above));
        }
        let found = self.entry(opened.as_fd(), &path, name)?;
        locked(&self.places).put(found.id, folder, name);
        Ok((found, above))
    }
    /// The attributes of a name in an opened folder, unless it is something this server does not show.
    pub(crate) fn entry(&self, folder: BorrowedFd<'_>, path: &Path, name: &OsStr) -> Answer<Attr> {
        if name.is_empty() || name.as_bytes().contains(&b'/') || hidden(&path.join(name)) {
            return Err(Status::NFS3ERR_NOENT);
        }
        let (attr, device) = look(folder, name).map_err(status_of)?;
        if !(attr.directory || attr.file) || device != self.device {
            return Err(Status::NFS3ERR_NOENT);
        }
        Ok(attr)
    }
    /// The same for a page of a listing. What vanished meanwhile is None.
    pub fn entries(&self, folder: FileId, names: &[&OsStr]) -> Answer<Vec<Option<Attr>>> {
        let (opened, _, path) = self.folder(folder)?;
        let found =
            names.iter().map(|name| self.entry(opened.as_fd(), &path, name).ok()).collect::<Vec<Option<Attr>>>();
        let mut places = locked(&self.places);
        for (name, attr) in names.iter().zip(&found) {
            if let Some(attr) = attr {
                places.put(attr.id, folder, name);
            }
        }
        Ok(found)
    }

    /// Everything in a folder, in the order of the cookies.
    pub fn list(&self, id: FileId) -> Answer<(Attr, Arc<Vec<Entry>>)> {
        let (opened, attr, path) = self.folder(id)?;
        let changed = (attr.modified, attr.changed);
        if let Some(listing) = locked(&self.listings).iter().find(|one| one.id == id && one.changed == changed) {
            return Ok((attr, listing.entries.clone()));
        }
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(format!("/proc/self/fd/{}", opened.as_raw_fd())).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let name = entry.file_name();
            let shown = entry.file_type().is_ok_and(|kind| kind.is_dir() || kind.is_file());
            if shown && !hidden(&path.join(&name)) {
                entries.push(Entry { cookie: cookie_of(&name), ino: entry.ino(), name });
            }
        }
        entries.sort_unstable_by(|a, b| (a.cookie, &a.name).cmp(&(b.cookie, &b.name)));
        for index in 1..entries.len() {
            if entries[index].cookie <= entries[index - 1].cookie {
                entries[index].cookie = entries[index - 1].cookie + 1;
            }
        }
        let entries = Arc::new(entries);
        let mut listings = locked(&self.listings);
        listings.retain(|one| one.id != id);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        if now.as_secs().abs_diff(u64::from(attr.changed.seconds)) <= SETTLED.as_secs() {
            return Ok((attr, entries));
        }
        listings.push_front(Listing { id, changed, entries: entries.clone() });
        listings.truncate(LISTINGS);
        Ok((attr, entries))
    }
    pub fn parent(&self, folder: FileId) -> FileId {
        if folder == self.top {
            return self.top;
        }
        locked(&self.places).get(folder).map_or(self.top, |(parent, _)| parent)
    }

    /// Reading a large file asks a thousand times for the next piece, so it stays open for a moment.
    fn file(&self, id: FileId, write: bool) -> Answer<Arc<File>> {
        let now = Instant::now();
        let known = locked(&self.open).iter_mut().find(|open| open.id == id && (open.write || !write)).map(|open| {
            open.used = now;
            (open.file.clone(), open.seen)
        });
        if let Some((file, seen)) = known {
            if now.duration_since(seen) < TRUSTED {
                return Ok(file);
            }
            // Deleted, replaced or moved on the web page meanwhile: what is written into the old
            // file now would be lost without a word.
            if let Err(error) = self.attributes(id) {
                self.close(id);
                return Err(error);
            }
            locked(&self.open).iter_mut().filter(|open| open.id == id).for_each(|open| open.seen = now);
            return Ok(file);
        }
        let access = if write { OFlag::O_RDWR } else { OFlag::O_RDONLY };
        // Never wait for the other end of a pipe or for a lease.
        let (opened, attr, _) = self.open_id(id, access | OFlag::O_NONBLOCK)?;
        if !attr.file {
            return Err(if attr.directory { Status::NFS3ERR_ISDIR } else { Status::NFS3ERR_INVAL });
        }
        let file = Arc::new(File::from(opened));
        let mut open = locked(&self.open);
        if open.len() >= OPEN_FILES
            && let Some(oldest) = (0..open.len()).min_by_key(|index| open[*index].used)
        {
            open.swap_remove(oldest);
        }
        open.push(OpenFile { id, write, file: file.clone(), used: now, seen: now });
        Ok(file)
    }
    /// Closes files nobody used for a moment.
    pub fn close_unused(&self) {
        let unused = {
            let mut open = locked(&self.open);
            let (keep, unused) = std::mem::take(&mut *open).into_iter().partition(|one| one.used.elapsed() < KEEP_OPEN);
            *open = keep;
            unused
        };
        drop::<Vec<_>>(unused);
    }
    fn close(&self, id: FileId) {
        locked(&self.open).retain(|open| open.id != id);
    }

    pub fn read(&self, id: FileId, offset: u64, count: usize) -> Answer<(Bytes, bool, Attr)> {
        let file = self.file(id, false)?;
        let (attr, _) = look(file.as_fd(), OsStr::new("")).map_err(status_of)?;
        let there = usize::try_from(attr.size.saturating_sub(offset)).unwrap_or(usize::MAX);
        let mut data = vec![0u8; count.min(there)];
        let mut filled = 0;
        while filled < data.len() {
            match file.read_at(&mut data[filled..], offset + filled as u64) {
                Ok(0) => break,
                Ok(read) => filled += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(failed(error)),
            }
        }
        let end = filled < data.len() || filled == there;
        data.truncate(filled);
        Ok((data.into(), end, attr))
    }
    pub fn write(&self, id: FileId, offset: u64, data: &[u8], now: Option<bool>) -> Answer<(Attr, Attr)> {
        offset.checked_add(data.len() as u64).filter(|end| i64::try_from(*end).is_ok()).ok_or(Status::NFS3ERR_FBIG)?;
        let file = self.file(id, true)?;
        let before = look(file.as_fd(), OsStr::new("")).map_err(status_of)?.0;
        file.write_all_at(data, offset).map_err(failed)?;
        match now {
            Some(true) => synced(file.sync_all())?,
            Some(false) => synced(file.sync_data())?,
            None => {}
        }
        Ok((before, look(file.as_fd(), OsStr::new("")).map_err(status_of)?.0))
    }
    /// Puts everything written so far on the disk.
    pub fn commit(&self, id: FileId) -> Answer<Attr> {
        let file = self.file(id, false)?;
        synced(file.sync_all())?;
        Ok(look(file.as_fd(), OsStr::new("")).map_err(status_of)?.0)
    }

    pub fn change(&self, id: FileId, change: Change, only_if: Option<nfstime3>) -> Answer<(Attr, Attr)> {
        let before = self.attributes(id)?;
        if only_if.is_some_and(|changed| changed != before.changed) {
            return Err(Status::NFS3ERR_NOT_SYNC);
        }
        let opened: Arc<File> = if before.directory {
            if change.size.is_some() {
                return Err(Status::NFS3ERR_ISDIR);
            }
            Arc::new(self.folder(id)?.0.into())
        } else {
            self.file(id, true)?
        };
        apply(&opened, &before, change)?;
        if change.is_something() {
            synced(opened.sync_all())?;
        }
        Ok((before, look(opened.as_fd(), OsStr::new("")).map_err(status_of)?.0))
    }

    /// Makes a file. `verifier` marks it, so that a client that asks twice gets the same file.
    pub fn create(
        &self,
        folder: FileId,
        name: &OsStr,
        change: Change,
        keep: bool,
        verifier: Option<[u8; 8]>,
    ) -> Answer<Made> {
        let (opened, before, path) = self.folder(folder)?;
        new_name(&path, name)?;
        let flags = OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
        let mark = verifier.map(|value| {
            // Positive and small enough for every file system.
            let half = |at: usize| nfstime3 {
                seconds: u32::from_be_bytes([value[at], value[at + 1], value[at + 2], value[at + 3]]) & 0x7fff_ffff,
                nseconds: 0,
            };
            (half(0), half(4))
        });
        match openat(opened.as_fd(), name, flags, Mode::from_bits_truncate(0o660)) {
            Ok(file) => {
                let file = File::from(file);
                let attr = look(file.as_fd(), OsStr::new("")).map_err(status_of)?.0;
                let change = match mark {
                    Some((modified, accessed)) => {
                        Change { modified: Some(Moment::At(modified)), accessed: Some(Moment::At(accessed)), ..change }
                    }
                    None => change,
                };
                apply(&file, &attr, change)?;
                if change.is_something() {
                    synced(file.sync_all())?;
                }
            }
            Err(Errno::EEXIST) => {
                let there = self.entry(opened.as_fd(), &path, name).map_err(|_| Status::NFS3ERR_EXIST)?;
                let same = mark.is_some_and(|(modified, accessed)| {
                    there.modified.seconds == modified.seconds && there.accessed.seconds == accessed.seconds
                });
                if !there.file || keep && !same {
                    return Err(Status::NFS3ERR_EXIST);
                }
                if mark.is_none() {
                    locked(&self.places).put(there.id, folder, name);
                    self.change(there.id, change, None)?;
                }
            }
            Err(error) => return Err(status_of(error)),
        }
        self.made(folder, &opened, before, &path, name)
    }
    fn made(&self, folder: FileId, opened: &OwnedFd, before: Attr, path: &Path, name: &OsStr) -> Answer<Made> {
        settle(opened)?;
        let attr = self.entry(opened.as_fd(), path, name)?;
        locked(&self.places).put(attr.id, folder, name);
        let after = look(opened.as_fd(), OsStr::new("")).map_err(status_of)?.0;
        Ok(Made { attr, before, after })
    }
    pub fn make_folder(&self, folder: FileId, name: &OsStr) -> Answer<Made> {
        let (opened, before, path) = self.folder(folder)?;
        make_folder_in(opened.as_fd(), &path, name)?;
        self.made(folder, &opened, before, &path, name)
    }

    /// Deletes a file. It goes to `#recycle` first, as one deleted over SMB does.
    pub fn remove(&self, folder: FileId, name: &OsStr) -> Answer<(Attr, Attr)> {
        let (opened, before, path) = self.folder(folder)?;
        let (Attr { id, .. }, recycled) = self.remove_in(opened.as_fd(), &path, name, true)?;
        if let Some(recycled) = recycled {
            // First where it is now. A file in both places is better than one in none.
            settle(&recycled)?;
        }
        settle(&opened)?;
        self.close(id);
        locked(&self.places).forget(id);
        Ok((before, look(opened.as_fd(), OsStr::new("")).map_err(status_of)?.0))
    }
    /// The same in an opened folder. Returns what it was and the folder where it is now; without `keep`
    /// it is gone.
    pub(crate) fn remove_in(
        &self,
        opened: BorrowedFd<'_>,
        path: &Path,
        name: &OsStr,
        keep: bool,
    ) -> Answer<(Attr, Option<OwnedFd>)> {
        let attr = self.entry(opened, path, name)?;
        if attr.directory {
            return Err(Status::NFS3ERR_ISDIR);
        }
        let recycled = path.components().next() == Some(Component::Normal(RECYCLE.as_ref()));
        if !keep || recycled || worthless(name) || attr.size == 0 {
            unlinkat(opened, name, UnlinkatFlags::NoRemoveDir).map_err(status_of)?;
            return Ok((attr, None));
        }
        // "No such file" would tell a program that it is deleted, and it is not.
        let kept = self.recycle(opened, path, name).map_err(|error| match status_of(error) {
            Status::NFS3ERR_NOENT | Status::NFS3ERR_NOTDIR | Status::NFS3ERR_EXIST => Status::NFS3ERR_IO,
            other => other,
        })?;
        Ok((attr, Some(kept)))
    }
    fn recycle(&self, folder: BorrowedFd<'_>, path: &Path, name: &OsStr) -> nix::Result<OwnedFd> {
        let mut at = PathBuf::from(RECYCLE);
        let mut into = self.recycle_folder(Path::new(""), RECYCLE.as_ref(), &at)?;
        for part in path.components() {
            // A file of this name may have been deleted before the folder was made.
            (at, into) = other_names(part.as_os_str())
                .map(|name| {
                    let path = at.join(&name);
                    self.recycle_folder(&at, &name, &path).map(|folder| (path, folder))
                })
                .find(|made| !matches!(made, Err(Errno::ENOTDIR | Errno::ELOOP)))
                .unwrap_or(Err(Errno::EEXIST))?;
        }
        // How long it stays counts from now, not from when it was last read.
        let now = TimeSpec::new(0, libc::UTIME_NOW);
        let keep = TimeSpec::new(0, libc::UTIME_OMIT);
        let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
        futimens(openat(folder, name, flags, Mode::empty())?, &now, &keep)?;
        other_names(name)
            .map(|new| rename_new(folder, name, into.as_fd(), &new))
            .find(|done| *done != Err(Errno::EEXIST))
            .unwrap_or(Err(Errno::EEXIST))
            .map(|()| into)
    }
    fn recycle_folder(&self, above: &Path, name: &OsStr, path: &Path) -> nix::Result<OwnedFd> {
        let folder = OFlag::O_RDONLY | OFlag::O_DIRECTORY;
        match self.open_at(path, folder) {
            Err(Errno::ENOENT) => {
                let above = self.open_at(above, folder)?;
                match mkdirat(above.as_fd(), name, Mode::from_bits_truncate(0o770)) {
                    Ok(()) => {
                        nix::unistd::fsync(&above)?;
                        self.open_at(path, folder)
                    }
                    Err(Errno::EEXIST) => self.open_at(path, folder),
                    Err(error) => Err(error),
                }
            }
            other => other,
        }
    }
    pub fn remove_folder(&self, folder: FileId, name: &OsStr) -> Answer<(Attr, Attr)> {
        let (opened, before, path) = self.folder(folder)?;
        let id = self.remove_folder_in(opened.as_fd(), &path, name)?;
        settle(&opened)?;
        locked(&self.places).forget(id);
        Ok((before, look(opened.as_fd(), OsStr::new("")).map_err(status_of)?.0))
    }
    pub(crate) fn remove_folder_in(&self, opened: BorrowedFd<'_>, path: &Path, name: &OsStr) -> Answer<FileId> {
        let attr = self.entry(opened, path, name)?;
        if !attr.directory {
            return Err(Status::NFS3ERR_NOTDIR);
        }
        unlinkat(opened, name, UnlinkatFlags::RemoveDir).map_err(status_of)?;
        Ok(attr.id)
    }
    pub fn rename(&self, from: FileId, name: &OsStr, to: FileId, new: &OsStr) -> Answer<[(Attr, Attr); 2]> {
        let (source, source_before, source_path) = self.folder(from)?;
        let (target, target_before, target_path) = self.folder(to)?;
        let (attr, replaced) =
            self.rename_in((source.as_fd(), &source_path, name), (target.as_fd(), &target_path, new), true)?;
        let mut places = locked(&self.places);
        if let Some(replaced) = replaced.filter(|replaced| replaced.id != attr.id) {
            places.forget(replaced.id);
        }
        places.put(attr.id, to, new);
        drop(places);
        settle(&target)?;
        if from != to {
            settle(&source)?;
        }
        let after = |folder: &OwnedFd| look(folder.as_fd(), OsStr::new("")).map(|found| found.0).map_err(status_of);
        Ok([(source_before, after(&source)?), (target_before, after(&target)?)])
    }

    /// The same in opened folders. Returns what was moved and what it replaced.
    pub(crate) fn rename_in(
        &self,
        (source, source_path, name): (BorrowedFd<'_>, &Path, &OsStr),
        (target, target_path, new): (BorrowedFd<'_>, &Path, &OsStr),
        replace: bool,
    ) -> Answer<(Attr, Option<Attr>)> {
        new_name(target_path, new)?;
        let attr = self.entry(source, source_path, name)?;
        let replaced = self.entry(target, target_path, new).ok();
        if replace {
            renameat(source, name, target, new).map_err(status_of)?;
        } else {
            rename_new(source, name, target, new).map_err(status_of)?;
        }
        Ok((attr, replaced))
    }

    /// Total, free and available bytes, then the same for files.
    pub fn space(&self) -> Answer<[u64; 6]> {
        let found = nix::sys::statvfs::fstatvfs(&self.root).map_err(status_of)?;
        let unit = found.fragment_size() as u64;
        let bytes = |blocks: u64| blocks.saturating_mul(unit);
        Ok([
            bytes(found.blocks() as u64),
            bytes(found.blocks_free() as u64),
            bytes(found.blocks_available() as u64),
            found.files() as u64,
            found.files_free() as u64,
            found.files_available() as u64,
        ])
    }

    /// Removes for good what was deleted more than `days` ago.
    pub fn empty_recycle(&self, days: u64) -> usize {
        let oldest = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |now| now.as_secs().saturating_sub(days * 86_400));
        self.empty(Path::new(RECYCLE), oldest, 0)
    }
    fn empty(&self, path: &Path, oldest: u64, depth: usize) -> usize {
        let Ok(folder) = self.open_at(path, OFlag::O_RDONLY | OFlag::O_DIRECTORY) else { return 0 };
        let Ok(entries) = std::fs::read_dir(format!("/proc/self/fd/{}", folder.as_raw_fd())) else { return 0 };
        let mut removed = 0;
        for name in entries.flatten().map(|entry| entry.file_name()).collect::<Vec<_>>() {
            let Ok((attr, _)) = look(folder.as_fd(), &name) else { continue };
            if attr.directory {
                if depth < DEEPEST {
                    removed += self.empty(&path.join(&name), oldest, depth + 1);
                }
                if u64::from(attr.modified.seconds) < oldest {
                    // Only when it is empty.
                    let _ = unlinkat(folder.as_fd(), name.as_os_str(), UnlinkatFlags::RemoveDir);
                }
            } else if u64::from(attr.accessed.seconds) < oldest
                && unlinkat(folder.as_fd(), name.as_os_str(), UnlinkatFlags::NoRemoveDir).is_ok()
            {
                removed += 1;
            }
        }
        removed
    }
}

pub(crate) fn apply(opened: &File, before: &Attr, change: Change) -> Answer<()> {
    if let Some(size) = change.size {
        i64::try_from(size).map_err(|_| Status::NFS3ERR_FBIG)?;
        opened.set_len(size).map_err(failed)?;
    }
    if let Some(executable) = change.executable.filter(|_| before.file) {
        // The NAS itself must always be able to read and change its files.
        let mode = if executable { before.mode | 0o110 } else { before.mode & !0o111 };
        if mode != before.mode {
            use std::os::unix::fs::PermissionsExt;
            opened.set_permissions(std::fs::Permissions::from_mode(mode)).map_err(failed)?;
        }
    }
    if change.accessed.is_some() || change.modified.is_some() {
        futimens(opened, &spec(change.accessed), &spec(change.modified)).map_err(status_of)?;
    }
    Ok(())
}

/// Makes a folder in an opened one.
pub(crate) fn make_folder_in(opened: BorrowedFd<'_>, path: &Path, name: &OsStr) -> Answer<()> {
    new_name(path, name)?;
    mkdirat(opened, name, Mode::from_bits_truncate(0o2770)).map_err(status_of)
}

pub struct Made {
    pub attr: Attr,
    pub before: Attr,
    pub after: Attr,
}

fn spec(moment: Option<Moment>) -> TimeSpec {
    match moment {
        None => TimeSpec::new(0, libc::UTIME_OMIT),
        Some(Moment::Now) => TimeSpec::new(0, libc::UTIME_NOW),
        Some(Moment::At(time)) => TimeSpec::new(i64::from(time.seconds), i64::from(time.nseconds.min(999_999_999))),
    }
}
