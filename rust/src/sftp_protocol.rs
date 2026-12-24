//! SFTP version 3, the version every client speaks: requests come in over one stream, answers go out over
//! another, and in between are the folders of one person.
//!
//! Requests are answered one after another, in the order they came. A name in a request is a text and
//! nothing more: it is taken apart here, and `nfs_tree.rs` opens it below the folder without following a
//! link. Links, devices and what the web page hides do not exist for a client.
//!
//! The protocol: https://datatracker.ietf.org/doc/html/draft-ietf-secsh-filexfer-02 and the PROTOCOL file
//! of OpenSSH for the names ending in `@openssh.com`.
#![forbid(unsafe_code)]
use crate::{
    names,
    nfs_tree::{self, Attr, Change, Moment, RECYCLE, Tree, look, status_of},
};
use chrono::{DateTime, Datelike, Utc};
use nfs3_types::nfs3::{nfsstat3 as Status, nfstime3};
use nix::{
    errno::Errno,
    fcntl::{OFlag, openat},
    sys::stat::Mode,
};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    os::{
        fd::{AsFd, AsRawFd, OwnedFd},
        unix::fs::FileExt,
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

const VERSION: u32 = 3;
/// The same limits as OpenSSH, so clients that count on them get full speed.
const PACKET: usize = 256 * 1024;
const PIECE: usize = PACKET - 1024;
const HANDLES: usize = 256;
const NAMES_AT_ONCE: usize = 100;
/// No limit on what may be written.
pub const NO_LIMIT: u64 = u64::MAX;
/// This much of a disk stays free for the NAS itself, or a twentieth of a small one.
const SPARE: u64 = 1 << 30;
pub fn spare(total: u64) -> u64 {
    SPARE.min(total / 20)
}
/// How much may be written before the disk is asked again how much is free.
const UNASKED: u64 = 64 << 20;

mod code {
    pub const OK: u32 = 0;
    pub const END: u32 = 1;
    pub const MISSING: u32 = 2;
    pub const DENIED: u32 = 3;
    pub const FAILED: u32 = 4;
    pub const MALFORMED: u32 = 5;
    pub const UNSUPPORTED: u32 = 8;
}
mod flag {
    pub const READ: u32 = 1;
    pub const WRITE: u32 = 2;
    pub const APPEND: u32 = 4;
    pub const CREATE: u32 = 8;
    pub const EMPTY: u32 = 16;
    pub const NEW: u32 = 32;
}

/// One folder as the person sees it below `/`.
pub struct Share {
    pub name: String,
    pub tree: Tree,
    pub write: bool,
    /// Bytes that may still be written. Somebody else keeps it up to date.
    pub room: Arc<AtomicU64>,
    /// Whether deleted files go to `#recycle`.
    pub keep_deleted: bool,
}

struct Refused(u32, String);
type Answer<T> = Result<T, Refused>;
fn refused<T>(code: u32, text: &str) -> Answer<T> {
    Err(Refused(code, text.into()))
}
impl From<Status> for Refused {
    fn from(status: Status) -> Self {
        let (code, text) = match status {
            Status::NFS3ERR_NOENT | Status::NFS3ERR_NOTDIR | Status::NFS3ERR_STALE => {
                (code::MISSING, "No such file or folder")
            }
            Status::NFS3ERR_ACCES | Status::NFS3ERR_PERM => (code::DENIED, "Not allowed"),
            Status::NFS3ERR_ROFS => (code::DENIED, "This folder can only be read"),
            Status::NFS3ERR_EXIST => (code::FAILED, "It exists already"),
            Status::NFS3ERR_ISDIR => (code::FAILED, "This is a folder"),
            Status::NFS3ERR_NOTEMPTY => (code::FAILED, "The folder is not empty"),
            Status::NFS3ERR_NAMETOOLONG => (code::FAILED, "The name is too long"),
            Status::NFS3ERR_INVAL => (code::FAILED, "The name or value is not valid"),
            Status::NFS3ERR_FBIG => (code::FAILED, "The file is too large"),
            Status::NFS3ERR_NOSPC | Status::NFS3ERR_DQUOT => (code::FAILED, "The disk is full"),
            _ => (code::FAILED, "The disk did not do it"),
        };
        Self(code, text.into())
    }
}
/// A link is nothing a client can see.
fn unseen(error: Errno) -> Refused {
    if error == Errno::ELOOP { Status::NFS3ERR_NOENT } else { status_of(error) }.into()
}
fn failed(error: io::Error) -> Refused {
    status_of(Errno::from_raw(error.raw_os_error().unwrap_or(nix::libc::EIO))).into()
}

/// What is left of a request.
struct Request<'a>(&'a [u8]);
impl<'a> Request<'a> {
    fn take(&mut self, length: usize) -> Answer<&'a [u8]> {
        let Some((taken, rest)) = self.0.split_at_checked(length) else {
            return refused(code::MALFORMED, "The request is too short");
        };
        self.0 = rest;
        Ok(taken)
    }
    fn number(&mut self) -> Answer<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().expect("four bytes")))
    }
    fn long(&mut self) -> Answer<u64> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().expect("eight bytes")))
    }
    fn text(&mut self) -> Answer<&'a [u8]> {
        let length = self.number()? as usize;
        self.take(length)
    }
    /// Owners are not looked at: all files belong to the NAS.
    fn attributes(&mut self) -> Answer<Change> {
        let flags = self.number()?;
        let mut change = Change::default();
        if flags & 1 != 0 {
            change.size = Some(self.long()?);
        }
        if flags & 2 != 0 {
            self.long()?;
        }
        if flags & 4 != 0 {
            change.executable = Some(self.number()? & 0o100 != 0);
        }
        if flags & 8 != 0 {
            let time = |seconds| Some(Moment::At(nfstime3 { seconds, nseconds: 0 }));
            (change.accessed, change.modified) = (time(self.number()?), time(self.number()?));
        }
        Ok(change)
    }
}

/// An answer being written. Its length is filled in at the end.
struct Reply(Vec<u8>);
impl Reply {
    fn new(kind: u8, id: u32) -> Self {
        let mut reply = Self(vec![0, 0, 0, 0, kind]);
        reply.number(id);
        reply
    }
    fn number(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_be_bytes());
    }
    fn long(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_be_bytes());
    }
    fn text(&mut self, value: &[u8]) {
        self.number(value.len() as u32);
        self.0.extend_from_slice(value);
    }
    fn status(id: u32, code: u32, text: &str) -> Self {
        let mut reply = Self::new(101, id);
        reply.number(code);
        reply.text(text.as_bytes());
        reply.text(b"en");
        reply
    }
    fn attributes(&mut self, shown: &Shown) {
        self.number(1 | 2 | 4 | 8);
        self.long(shown.size);
        self.number(1000);
        self.number(1000);
        self.number(shown.mode);
        self.number(shown.accessed);
        self.number(shown.modified);
    }
    /// One name, as `ls -l` would print it. Some clients read that line instead of the numbers.
    fn entry(&mut self, name: &str, shown: &Shown, now: DateTime<Utc>) {
        self.text(name.as_bytes());
        let letters = "rwxrwxrwx".char_indices();
        let mode = letters.map(|(at, c)| if shown.mode & (0o400 >> at) != 0 { c } else { '-' }).collect::<String>();
        let kind = if shown.mode & 0o040000 != 0 { 'd' } else { '-' };
        let time = DateTime::<Utc>::from_timestamp(shown.modified.into(), 0).unwrap_or_default();
        let age = (now - time).num_days();
        let time = if (0..180).contains(&age) {
            time.format("%b %e %H:%M").to_string()
        } else {
            format!("{}  {}", time.format("%b %e"), time.year())
        };
        self.text(format!("{kind}{mode}    1 nas      nas      {:>8} {time} {name}", shown.size).as_bytes());
        self.attributes(shown);
    }
    fn finish(mut self) -> Vec<u8> {
        let length = self.0.len() as u32 - 4;
        self.0[..4].copy_from_slice(&length.to_be_bytes());
        self.0
    }
}

/// What a client is told about a file or folder.
struct Shown {
    size: u64,
    mode: u32,
    accessed: u32,
    modified: u32,
}
fn shown(attr: &Attr, write: bool) -> Shown {
    let mode = if attr.directory { 0o040770 } else { 0o100660 | if attr.mode & 0o100 != 0 { 0o110 } else { 0 } };
    Shown {
        size: attr.size,
        mode: if write { mode } else { mode & !0o222 },
        accessed: attr.accessed.seconds,
        modified: attr.modified.seconds,
    }
}

enum Open {
    File {
        file: File,
        share: usize,
        read: bool,
        write: bool,
        append: bool,
    },
    Folder {
        opened: OwnedFd,
        share: usize,
        path: PathBuf,
        names: std::vec::IntoIter<OsString>,
    },
    /// `/`, with the number of the next folder in it.
    Top(usize),
}

/// What a path means: `/`, or something in one of the folders.
enum Spot {
    Top,
    In(usize, PathBuf),
}

pub struct Session {
    shares: Vec<Share>,
    open: HashMap<u32, Open>,
    next: u32,
    written: u64,
}

/// A path taken apart, starting in the folder people land in.
fn parts<'a>(raw: &'a [u8], start: Option<&'a str>) -> Answer<Vec<&'a str>> {
    let Ok(text) = std::str::from_utf8(raw) else {
        return refused(code::FAILED, "Names must be UTF-8");
    };
    if text.len() > 16 * 1024 || text.contains('\0') {
        return Err(Status::NFS3ERR_INVAL.into());
    }
    let mut parts = if text.starts_with('/') { Vec::new() } else { Vec::from_iter(start) };
    for part in text.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    Ok(parts)
}

impl Session {
    pub fn new(shares: Vec<Share>) -> Self {
        Self { shares, open: HashMap::new(), next: 1, written: UNASKED }
    }
    fn home(&self) -> Option<&str> {
        self.shares.iter().find(|share| share.name == "home").map(|share| share.name.as_str())
    }
    fn spot(&self, raw: &[u8]) -> Answer<Spot> {
        let parts = parts(raw, self.home())?;
        let Some((first, rest)) = parts.split_first() else { return Ok(Spot::Top) };
        let first = names::composed(first);
        let Some(share) = self.shares.iter().position(|share| share.name == first) else {
            return Err(Status::NFS3ERR_NOENT.into());
        };
        // What is there keeps its name, and what is new gets the usual form of it.
        Ok(Spot::In(share, names::settled(self.shares[share].tree.path(), &rest.join("/")).into()))
    }
    /// The opened folder something is in, the path of that folder and the name in it.
    fn place(&self, raw: &[u8]) -> Answer<(usize, OwnedFd, PathBuf, OsString)> {
        if let Spot::In(share, path) = self.spot(raw)?
            && let (Some(above), Some(name)) = (path.parent(), path.file_name())
        {
            let opened = self.folder(share, above)?;
            return Ok((share, opened, above.to_owned(), name.to_owned()));
        }
        let names = self.shares.iter().map(|share| format!("/{}", share.name)).collect::<Vec<_>>().join(", ");
        refused(code::DENIED, &format!("Choose one of the folders: {names}"))
    }
    fn folder(&self, share: usize, path: &Path) -> Answer<OwnedFd> {
        self.opened(share, path, OFlag::O_RDONLY | OFlag::O_DIRECTORY)
    }
    fn opened(&self, share: usize, path: &Path, flags: OFlag) -> Answer<OwnedFd> {
        if nfs_tree::hidden(path) {
            return Err(Status::NFS3ERR_NOENT.into());
        }
        self.shares[share].tree.open_at(path, flags).map_err(unseen)
    }
    fn writable(&self, share: usize) -> Answer<&Share> {
        let share = &self.shares[share];
        if share.write { Ok(share) } else { Err(Status::NFS3ERR_ROFS.into()) }
    }
    /// Takes the space a file is about to grow by. The disk also counts what is written into a file that
    /// has its size already: it may be empty inside, or have a snapshot.
    fn grow(&mut self, share: usize, bytes: u64, written: u64) -> Answer<()> {
        let share = &self.shares[share];
        self.written = self.written.saturating_add(written);
        if self.written >= UNASKED {
            let [total, _, free, ..] = share.tree.space()?;
            if free < spare(total).saturating_add(written) {
                return refused(code::FAILED, "The disk is almost full");
            }
            self.written = 0;
        }
        let less = |room: u64| if room == NO_LIMIT { Some(room) } else { room.checked_sub(bytes) };
        match share.room.try_update(Ordering::Relaxed, Ordering::Relaxed, less) {
            Ok(_) => Ok(()),
            Err(_) => refused(code::FAILED, "This folder is full"),
        }
    }

    /// Gives back what a file took.
    fn give(&self, share: usize, bytes: u64) {
        let more = |room: u64| (room != NO_LIMIT).then(|| room.saturating_add(bytes).min(NO_LIMIT - 1));
        let _ = self.shares[share].room.try_update(Ordering::Relaxed, Ordering::Relaxed, more);
    }
    fn full(&self) -> bool {
        self.open.len() >= HANDLES || self.open.contains_key(&self.next)
    }

    fn stat(&self, raw: &[u8]) -> Answer<Shown> {
        let Spot::In(share, path) = self.spot(raw)? else { return Ok(top()) };
        let found = self.opened(share, &path, OFlag::O_PATH)?;
        let (attr, _) = look(found.as_fd(), OsStr::new("")).map_err(unseen)?;
        if !attr.directory && !attr.file {
            return Err(Status::NFS3ERR_NOENT.into());
        }
        Ok(shown(&attr, self.shares[share].write))
    }
    fn keep(&mut self, open: Open) -> Answer<u32> {
        if self.full() {
            return refused(code::FAILED, "Too many files are open");
        }
        let id = self.next;
        self.next = self.next.wrapping_add(1);
        self.open.insert(id, open);
        Ok(id)
    }
    fn handle(&mut self, raw: &[u8]) -> Answer<&mut Open> {
        let id = raw.try_into().map(u32::from_be_bytes).ok();
        match id.and_then(|id| self.open.get_mut(&id)) {
            Some(open) => Ok(open),
            None => refused(code::FAILED, "This is not open"),
        }
    }

    fn open_file(&mut self, raw: &[u8], flags: u32, change: Change) -> Answer<u32> {
        let read = flags & flag::READ != 0;
        let write = flags & (flag::WRITE | flag::APPEND | flag::CREATE | flag::EMPTY) != 0;
        let (share, folder, above, name) = self.place(raw)?;
        if write {
            self.writable(share)?;
        }
        if self.full() {
            // Before anything is made or emptied.
            return refused(code::FAILED, "Too many files are open");
        }
        let append = flags & flag::APPEND != 0;
        let access = match (write, append) {
            // The kernel finds the end, also when others append at the same moment.
            (true, true) => OFlag::O_RDWR | OFlag::O_APPEND,
            (true, false) => OFlag::O_RDWR,
            _ => OFlag::O_RDONLY,
        };
        let made = if flags & flag::CREATE == 0 {
            None
        } else {
            nfs_tree::new_name(&above, &name)?;
            let how = access | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
            match openat(folder.as_fd(), name.as_os_str(), how, Mode::from_bits_truncate(0o660)) {
                Ok(made) => Some(made),
                Err(Errno::EEXIST) if flags & flag::NEW == 0 => None,
                Err(error) => return Err(status_of(error).into()),
            }
        };
        let new = made.is_some();
        let file = match made {
            Some(made) => made,
            // Never wait for the other end of a pipe or for a lease.
            None => self.opened(share, &above.join(&name), access | OFlag::O_NONBLOCK)?,
        };
        let file = File::from(file);
        let (attr, _) = look(file.as_fd(), OsStr::new("")).map_err(status_of)?;
        if !attr.file {
            let what = if attr.directory { Status::NFS3ERR_ISDIR } else { Status::NFS3ERR_NOENT };
            return Err(what.into());
        }
        if new {
            // The rest of what is sent along is only a wish, and nobody waits for it.
            nfs_tree::apply(&file, &attr, Change { executable: change.executable, ..Change::default() })?;
        } else if flags & flag::EMPTY != 0 && attr.size > 0 {
            let [total, _, free, ..] = self.shares[share].tree.space()?;
            if free.saturating_add(attr.size) < spare(total) {
                // The old content is worth more than an empty file.
                return refused(code::FAILED, "The disk is almost full");
            }
            file.set_len(0).map_err(failed)?;
            self.give(share, attr.size);
        }
        self.keep(Open::File { file, share, read, write, append })
    }
    fn is_folder(&self, share: usize, path: &Path) -> bool {
        self.opened(share, path, OFlag::O_PATH | OFlag::O_DIRECTORY).is_ok()
    }
    fn open_folder(&mut self, raw: &[u8]) -> Answer<u32> {
        let Spot::In(share, path) = self.spot(raw)? else { return self.keep(Open::Top(0)) };
        let opened = self.folder(share, &path)?;
        let mut names = Vec::new();
        for entry in std::fs::read_dir(format!("/proc/self/fd/{}", opened.as_raw_fd())).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let name = entry.file_name();
            let seen = entry.file_type().is_ok_and(|kind| kind.is_dir() || kind.is_file());
            // A program that makes two folders the same would empty the recycle bin otherwise. It opens
            // when somebody types its name.
            let recycle = path.as_os_str().is_empty() && name == RECYCLE;
            if seen && !recycle && !nfs_tree::hidden(&path.join(&name)) {
                names.push(name);
            }
        }
        self.keep(Open::Folder { opened, share, path, names: names.into_iter() })
    }
    fn next_names(&mut self, id: u32, raw: &[u8]) -> Answer<Reply> {
        let Self { shares, open, .. } = self;
        let open = raw.try_into().ok().and_then(|raw| open.get_mut(&u32::from_be_bytes(raw)));
        let (mut reply, mut found, now) = (Reply::new(104, id), 0u32, Utc::now());
        reply.number(0);
        match open {
            Some(Open::Top(next)) => {
                for share in &shares[std::mem::replace(next, shares.len())..] {
                    let top = share.tree.open_at(Path::new(""), OFlag::O_PATH);
                    let attr = top.and_then(|open| look(open.as_fd(), OsStr::new("")));
                    let folder = attr.map_or_else(|_| self::top(), |(attr, _)| shown(&attr, share.write));
                    reply.entry(&share.name, &folder, now);
                    found += 1;
                }
            }
            Some(Open::Folder { opened, share, path, names }) => {
                let share = &shares[*share];
                // Whatever vanished meanwhile, or is a link, is left out.
                let there = names.filter_map(|name| {
                    let attr = share.tree.entry(opened.as_fd(), path, &name).ok()?;
                    Some((name.into_string().ok()?, attr))
                });
                for (name, attr) in there.take(NAMES_AT_ONCE) {
                    reply.entry(&name, &shown(&attr, share.write), now);
                    found += 1;
                }
            }
            _ => return refused(code::FAILED, "This is not an open folder"),
        }
        if found == 0 {
            return refused(code::END, "End of the list");
        }
        reply.0[9..13].copy_from_slice(&found.to_be_bytes());
        Ok(reply)
    }
    fn read(&mut self, id: u32, request: &mut Request) -> Answer<Reply> {
        let (raw, offset, length) = (request.text()?, request.long()?, request.number()?);
        let Open::File { file, read: true, .. } = self.handle(raw)? else {
            return refused(code::DENIED, "This was not opened to read");
        };
        let mut reply = Reply::new(103, id);
        let start = reply.0.len() + 4;
        reply.0.resize(start + (length as usize).min(PIECE), 0);
        let mut filled = start;
        while filled < reply.0.len() {
            let Some(at) = offset.checked_add((filled - start) as u64).filter(|at| i64::try_from(*at).is_ok()) else {
                break;
            };
            match file.read_at(&mut reply.0[filled..], at) {
                Ok(0) => break,
                Ok(read) => filled += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(failed(error)),
            }
        }
        if filled == start && length > 0 {
            return refused(code::END, "End of the file");
        }
        reply.0.truncate(filled);
        reply.0[start - 4..start].copy_from_slice(&((filled - start) as u32).to_be_bytes());
        Ok(reply)
    }
    fn write(&mut self, request: &mut Request) -> Answer<()> {
        let (raw, offset, data) = (request.text()?, request.long()?, request.text()?);
        let Open::File { file, share, write: true, append, .. } = self.handle(raw)? else {
            return refused(code::DENIED, "This was not opened to write");
        };
        let share = *share;
        let size = look(file.as_fd(), OsStr::new("")).map_err(status_of)?.0.size;
        let offset = if *append { size } else { offset };
        let Some(end) = offset.checked_add(data.len() as u64).filter(|end| i64::try_from(*end).is_ok()) else {
            return Err(Status::NFS3ERR_FBIG.into());
        };
        self.grow(share, end.saturating_sub(size), data.len() as u64)?;
        match self.handle(raw)? {
            Open::File { file, .. } => file.write_all_at(data, offset).map_err(failed),
            _ => Err(Status::NFS3ERR_INVAL.into()),
        }
    }
    fn change(&mut self, share: usize, file: &File, change: Change) -> Answer<()> {
        self.writable(share)?;
        let (attr, _) = look(file.as_fd(), OsStr::new("")).map_err(status_of)?;
        if let Some(size) = change.size {
            if attr.directory {
                return Err(Status::NFS3ERR_ISDIR.into());
            }
            if let Some(more) = size.checked_sub(attr.size).filter(|more| *more > 0) {
                self.grow(share, more, more)?;
            }
        }
        nfs_tree::apply(file, &attr, change)?;
        // What has no name left was given back when it was deleted.
        if let Some(size) = change.size.filter(|_| attr.links > 0) {
            self.give(share, attr.size.saturating_sub(size));
        }
        Ok(())
    }
    fn change_path(&mut self, raw: &[u8], change: Change) -> Answer<()> {
        let Spot::In(share, path) = self.spot(raw)? else { return Err(Status::NFS3ERR_ACCES.into()) };
        self.writable(share)?;
        let opened = if self.is_folder(share, &path) {
            self.folder(share, &path)?
        } else {
            self.opened(share, &path, OFlag::O_RDWR | OFlag::O_NONBLOCK)?
        };
        let file = File::from(opened);
        let (attr, _) = look(file.as_fd(), OsStr::new("")).map_err(status_of)?;
        if !attr.directory && !attr.file {
            return Err(Status::NFS3ERR_NOENT.into());
        }
        self.change(share, &file, change)
    }
    fn change_open(&mut self, raw: &[u8], change: Change) -> Answer<()> {
        let (share, file) = match self.handle(raw)? {
            Open::File { file, share, write: true, .. } => (*share, file.try_clone().map_err(failed)?),
            Open::Folder { opened, share, .. } => (*share, opened.try_clone().map_err(failed)?.into()),
            _ => return refused(code::DENIED, "This was not opened to write"),
        };
        self.change(share, &file, change)
    }
    fn stat_open(&mut self, raw: &[u8]) -> Answer<Shown> {
        let (attr, share) = match self.handle(raw)? {
            Open::Top(_) => return Ok(top()),
            Open::File { file, share, .. } => (look(file.as_fd(), OsStr::new("")), *share),
            Open::Folder { opened, share, .. } => (look(opened.as_fd(), OsStr::new("")), *share),
        };
        Ok(shown(&attr.map_err(status_of)?.0, self.shares[share].write))
    }

    fn remove(&mut self, raw: &[u8]) -> Answer<()> {
        let (number, folder, above, name) = self.place(raw)?;
        let share = self.writable(number)?;
        if let (gone, None) = share.tree.remove_in(folder.as_fd(), &above, &name, share.keep_deleted)?
            && gone.links == 1
        {
            self.give(number, gone.size);
        }
        Ok(())
    }
    fn remove_folder(&mut self, raw: &[u8]) -> Answer<()> {
        let (share, folder, above, name) = self.place(raw)?;
        self.writable(share)?.tree.remove_folder_in(folder.as_fd(), &above, &name)?;
        Ok(())
    }
    fn make_folder(&mut self, raw: &[u8]) -> Answer<()> {
        if self.stat(raw).is_ok() {
            return Err(Status::NFS3ERR_EXIST.into());
        }
        let (share, folder, above, name) = self.place(raw)?;
        self.writable(share)?;
        Ok(nfs_tree::make_folder_in(folder.as_fd(), &above, &name)?)
    }
    fn rename(&mut self, from: &[u8], to: &[u8], replace: bool) -> Answer<()> {
        let (share, source, source_path, name) = self.place(from)?;
        let (other, target, target_path, new) = self.place(to)?;
        self.writable(other)?;
        let tree = &self.writable(share)?.tree;
        if share != other {
            return refused(code::FAILED, "Different folders: copy it, then delete it here");
        }
        let (from, to) = ((source.as_fd(), &*source_path, &*name), (target.as_fd(), &*target_path, &*new));
        if let (moved, Some(gone)) = tree.rename_in(from, to, replace)?
            && gone.file
            && gone.links == 1
            && gone.id != moved.id
        {
            self.give(share, gone.size);
        }
        Ok(())
    }

    /// How much is free, in the order of `statvfs`.
    fn space(&self, share: Option<usize>, id: u32) -> Answer<Reply> {
        let share = share.or_else(|| self.shares.iter().position(|share| share.name == "home")).unwrap_or(0);
        let Some(share) = self.shares.get(share) else { return Err(Status::NFS3ERR_NOENT.into()) };
        const UNIT: u64 = 4096;
        let [total, free, available, files, files_free, files_available] = share.tree.space()?;
        let room = share.room.load(Ordering::Relaxed);
        let (free, available) = (free.min(room), available.min(room));
        let mut reply = Reply::new(201, id);
        for value in [UNIT, UNIT, total / UNIT, free / UNIT, available / UNIT, files, files_free, files_available, 1] {
            reply.long(value);
        }
        reply.long(if share.write { 2 } else { 3 }); // no programs with other rights; only to read
        reply.long(255);
        Ok(reply)
    }
    fn real_path(&self, raw: &[u8], id: u32) -> Answer<Reply> {
        let path = format!("/{}", parts(raw, self.home())?.join("/"));
        let mut reply = Reply::new(104, id);
        reply.number(1);
        reply.text(path.as_bytes());
        reply.text(path.as_bytes());
        reply.number(0);
        Ok(reply)
    }
    fn extended(&mut self, request: &mut Request, id: u32) -> Answer<Reply> {
        let done = |()| Reply::status(id, code::OK, "");
        match request.text()? {
            b"posix-rename@openssh.com" => {
                let (from, to) = (request.text()?, request.text()?);
                self.rename(from, to, true).map(done)
            }
            b"statvfs@openssh.com" => {
                let share = match self.spot(request.text()?)? {
                    Spot::Top => None,
                    Spot::In(share, _) => Some(share),
                };
                self.space(share, id)
            }
            b"fstatvfs@openssh.com" => {
                let share = match self.handle(request.text()?)? {
                    Open::Top(_) => None,
                    Open::File { share, .. } | Open::Folder { share, .. } => Some(*share),
                };
                self.space(share, id)
            }
            b"fsync@openssh.com" => match self.handle(request.text()?)? {
                Open::File { file, .. } => file.sync_all().map_err(failed).map(done),
                _ => refused(code::FAILED, "This is not a file"),
            },
            b"lsetstat@openssh.com" => {
                let (path, change) = (request.text()?, request.attributes()?);
                self.change_path(path, change).map(done)
            }
            b"limits@openssh.com" => {
                let mut reply = Reply::new(201, id);
                for value in [PACKET, PIECE, PIECE, HANDLES] {
                    reply.long(value as u64);
                }
                Ok(reply)
            }
            b"expand-path@openssh.com" => {
                let path = request.text()?;
                // `~` is the folder people land in; other people's are not told apart from missing ones.
                match path.strip_prefix(b"~") {
                    Some(rest) if rest.is_empty() || rest[0] == b'/' => {
                        self.real_path(rest.strip_prefix(b"/").unwrap_or(rest), id)
                    }
                    Some(_) => Err(Status::NFS3ERR_NOENT.into()),
                    None => self.real_path(path, id),
                }
            }
            _ => refused(code::UNSUPPORTED, "This server does not know that"),
        }
    }

    fn answer(&mut self, kind: u8, id: u32, request: &mut Request) -> Answer<Reply> {
        let done = |()| Reply::status(id, code::OK, "");
        let handle = |number: u32| {
            let mut reply = Reply::new(102, id);
            reply.text(&number.to_be_bytes());
            reply
        };
        let attributes = |shown: Shown| {
            let mut reply = Reply::new(105, id);
            reply.attributes(&shown);
            reply
        };
        match kind {
            3 => {
                let (path, flags, change) = (request.text()?, request.number()?, request.attributes()?);
                self.open_file(path, flags, change).map(handle)
            }
            4 => {
                let raw = request.text()?;
                self.handle(raw)?;
                self.open.retain(|id, _| id.to_be_bytes() != raw);
                Ok(done(()))
            }
            5 => self.read(id, request),
            6 => self.write(request).map(done),
            7 | 17 => self.stat(request.text()?).map(attributes),
            8 => self.stat_open(request.text()?).map(attributes),
            9 => {
                let (path, change) = (request.text()?, request.attributes()?);
                self.change_path(path, change).map(done)
            }
            10 => {
                let (raw, change) = (request.text()?, request.attributes()?);
                self.change_open(raw, change).map(done)
            }
            11 => self.open_folder(request.text()?).map(handle),
            12 => self.next_names(id, request.text()?),
            13 => self.remove(request.text()?).map(done),
            14 => self.make_folder(request.text()?).map(done),
            15 => self.remove_folder(request.text()?).map(done),
            16 => self.real_path(request.text()?, id),
            18 => {
                let (from, to) = (request.text()?, request.text()?);
                self.rename(from, to, false).map(done)
            }
            200 => self.extended(request, id),
            _ => refused(code::UNSUPPORTED, "This server does not do that"),
        }
    }

    /// Answers requests until the client is done. An error means that what it sent was no SFTP.
    pub fn serve(&mut self, input: impl Read, mut output: impl Write) -> io::Result<()> {
        let mut input = BufReader::with_capacity(PACKET + 4, input);
        let (mut packet, mut answers) = (Vec::new(), Vec::new());
        let mut greeted = false;
        loop {
            // Answers wait for each other only while the next request is here in full.
            let here = input.buffer();
            let whole =
                here.first_chunk::<4>().is_some_and(|size| here.len() >= 4 + u32::from_be_bytes(*size) as usize);
            if !whole || answers.len() >= PACKET {
                output.write_all(&answers)?;
                output.flush()?;
                answers.clear();
            }
            if input.fill_buf()?.is_empty() {
                return Ok(());
            }
            let mut size = [0; 4];
            input.read_exact(&mut size)?;
            let size = u32::from_be_bytes(size) as usize;
            if !(1..=PACKET).contains(&size) {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "a request of a wrong size"));
            }
            packet.resize(size, 0);
            input.read_exact(&mut packet)?;
            let kind = packet[0];
            let mut request = Request(&packet[1..]);
            let Ok(id) = request.number() else {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "a request without a number"));
            };
            if !greeted {
                if kind != 1 {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "not SFTP"));
                }
                greeted = true;
                answers.extend(greeting());
                continue;
            }
            let reply = self.answer(kind, id, &mut request);
            answers.extend(reply.unwrap_or_else(|Refused(code, text)| Reply::status(id, code, &text)).finish());
        }
    }
}

/// `/` itself.
fn top() -> Shown {
    let now = u32::try_from(Utc::now().timestamp()).unwrap_or(0);
    Shown { size: 0, mode: 0o040550, accessed: now, modified: now }
}

fn greeting() -> Vec<u8> {
    let mut reply = Reply::new(2, VERSION);
    for (name, version) in [
        ("posix-rename", "1"),
        ("statvfs", "2"),
        ("fstatvfs", "2"),
        ("fsync", "1"),
        ("lsetstat", "1"),
        ("limits", "1"),
        ("expand-path", "1"),
    ] {
        reply.text(format!("{name}@openssh.com").as_bytes());
        reply.text(version.as_bytes());
    }
    reply.finish()
}

#[cfg(test)]
#[path = "sftp_protocol_tests.rs"]
mod tests;
