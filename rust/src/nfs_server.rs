//! The NFS server (version 3, over TCP), a program of its own without the database or the keys.
//!
//! It knows only the file `nfs.json` that shNAS writes (`nfs.rs`): which folders are shared with
//! which addresses. Whether a computer may do something is looked up for every single request, so a
//! change of that file counts at once. Files are the business of `nfs_tree.rs`.
//!
//! NFS has no sign-in: a computer is trusted by its address, and everybody on it gets the same
//! rights. Only private addresses are answered at all.
use crate::{
    nfs::{self, Access},
    nfs_tree::{self, Answer, Attr, Change, FileId, Moment, Tree},
};
use anyhow::{Context, Result, bail};
use bytes::{Buf, Bytes};
use ipnet::IpNet;
use nfs3_types::{
    mount::{self, MOUNT_PROGRAM, dirpath, export_node, fhandle3, mountres3, mountres3_ok, mountstat3},
    nfs3::{self, nfsstat3 as Status, *},
    rpc::{
        RPC_VERSION_2, RecordBuf, accept_stat_data, accepted_reply, auth_flavor, auth_stat, msg_body, opaque_auth,
        rejected_reply, reply_body, rpc_msg,
    },
    xdr_codec::{BoundedOpaque, BoundedVec, Decoder, Encoder, List, Opaque, Pack, Unpack, Void},
};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::OsStr,
    net::{IpAddr, Ipv6Addr, SocketAddr},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Semaphore, mpsc},
    task::JoinSet,
};

pub const PORT: u16 = 2049;
/// The most data in one request or answer.
const PIECE: u32 = 1024 * 1024;
const RECORD: usize = PIECE as usize + 8192;
const CONNECTIONS: usize = 128;
/// Linux opens at most this many to one server.
const CONNECTIONS_EACH: usize = 16;
/// Requests of one connection, and of one computer, at work or with an answer not taken yet.
const AT_ONCE: usize = 16;
const AT_ONCE_EACH: usize = 64;
/// Answers remembered for one computer.
const ANSWERED: usize = 1024;
/// A shared folder that is not there, such as one on a disk that is not mounted, is tried again.
const AGAIN: Duration = Duration::from_secs(10);
const IDLE: Duration = Duration::from_secs(15 * 60);
/// How long a request may take to arrive, or an answer to be taken.
const PATIENCE: Duration = Duration::from_secs(60);
/// Ports only an administrator of a computer can use.
const RESERVED_PORTS: u16 = 1024;

/// A shared folder and who may use it.
struct Served {
    id: u64,
    name: String,
    path: PathBuf,
    clients: Vec<IpNet>,
    write: bool,
    any_port: bool,
    tree: Arc<Tree>,
}
impl Served {
    fn open_to(&self, peer: SocketAddr) -> bool {
        (self.any_port || peer.port() < RESERVED_PORTS) && self.clients.iter().any(|net| net.contains(&peer.ip()))
    }
}

type Told = (u32, [u8; 32]);
/// Answers to requests that must not be done twice when a client repeats them after a lost connection.
#[derive(Default)]
struct Answered {
    by: HashMap<Told, Option<Bytes>>,
    order: VecDeque<(Told, Instant)>,
}
impl Answered {
    fn tidy(&mut self) {
        let old = |at: &Instant| at.elapsed() > Duration::from_secs(120);
        while self.order.front().is_some_and(|(_, at)| old(at)) || self.order.len() > ANSWERED {
            let Some((key, _)) = self.order.pop_front() else { return };
            if matches!(self.by.get(&key), Some(None)) {
                self.order.push_back((key, Instant::now())); // still at work
            } else {
                self.by.remove(&key);
            }
        }
    }
}

/// Lines in the log that a computer can cause, at most twenty a minute.
fn note(text: std::fmt::Arguments<'_>) {
    static LINES: Mutex<Option<(Instant, u32)>> = Mutex::new(None);
    let mut lines = LINES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let (since, count) = lines.get_or_insert((Instant::now(), 0));
    if since.elapsed() > Duration::from_secs(60) {
        if *count > 20 {
            eprintln!("nfs: {} more messages left out", *count - 20);
        }
        (*since, *count) = (Instant::now(), 0);
    }
    *count += 1;
    if *count <= 20 {
        eprintln!("nfs: {text}");
    }
}

pub struct Server {
    served: RwLock<Arc<Vec<Arc<Served>>>>,
    /// Shared folders that cannot be opened now.
    absent: RwLock<HashSet<u64>>,
    answered: Mutex<HashMap<IpAddr, Answered>>,
    /// Changes with every start.
    started: u64,
}

struct Call {
    peer: SocketAddr,
    program: u32,
    version: u32,
    procedure: u32,
    known_user: bool,
}

/// What a request gets that this server does not even look at.
enum Refusal {
    Accepted(accept_stat_data),
    Denied(auth_stat),
}

fn time_order(attr: &Attr) -> wcc_attr {
    wcc_attr { size: attr.size, mtime: attr.modified, ctime: attr.changed }
}
fn around(before: Attr, after: fattr3) -> wcc_data {
    wcc_data { before: pre_op_attr::Some(time_order(&before)), after: post_op_attr::Some(after) }
}

impl Served {
    fn handle(&self, id: FileId) -> nfs_fh3 {
        let mut data = Vec::with_capacity(24);
        data.extend_from_slice(&self.id.to_be_bytes());
        data.extend_from_slice(&id.ino.to_be_bytes());
        data.extend_from_slice(&id.born.to_be_bytes());
        nfs_fh3 { data: BoundedOpaque::try_from_bytes(data.into()).expect("24 bytes fit into 64") }
    }
    /// Everybody on the computer has the same rights, so the shown ones are the same for everybody.
    fn shown(&self, attr: &Attr) -> fattr3 {
        let write = if self.write { 0o222 } else { 0 };
        let run = if attr.directory || attr.mode & 0o100 != 0 { 0o111 } else { 0 };
        fattr3 {
            type_: if attr.directory { ftype3::NF3DIR } else { ftype3::NF3REG },
            mode: 0o444 | write | run,
            nlink: attr.links,
            uid: attr.uid,
            gid: attr.gid,
            size: attr.size,
            used: attr.used,
            rdev: specdata3::default(),
            fsid: self.id,
            fileid: attr.id.ino,
            atime: attr.accessed,
            mtime: attr.modified,
            ctime: attr.changed,
        }
    }
    fn some(&self, attr: &Attr) -> post_op_attr {
        post_op_attr::Some(self.shown(attr))
    }
    fn writable(&self) -> Answer<()> {
        if self.write { Ok(()) } else { Err(Status::NFS3ERR_ROFS) }
    }
}

fn change_of(asked: &sattr3) -> Change {
    Change {
        executable: match asked.mode {
            set_mode3::Some(mode) => Some(mode & 0o100 != 0),
            set_mode3::None => None,
        },
        size: match asked.size {
            set_size3::Some(size) => Some(size),
            set_size3::None => None,
        },
        accessed: match asked.atime {
            set_atime::DONT_CHANGE => None,
            set_atime::SET_TO_SERVER_TIME => Some(Moment::Now),
            set_atime::SET_TO_CLIENT_TIME(time) => Some(Moment::At(time)),
        },
        modified: match asked.mtime {
            set_mtime::DONT_CHANGE => None,
            set_mtime::SET_TO_SERVER_TIME => Some(Moment::Now),
            set_mtime::SET_TO_CLIENT_TIME(time) => Some(Moment::At(time)),
        },
    }
}

fn message(xid: u32, body: reply_body<'static>, result: &impl Pack) -> Result<Bytes> {
    let head = rpc_msg { xid, body: msg_body::REPLY(body) };
    let mut out = Encoder::new(head.packed_size() + result.packed_size());
    let packed = head.pack(&mut out).and_then(|()| result.pack(&mut out));
    packed.map_err(|error| anyhow::anyhow!("nfs-answer-not-encoded:{error}"))?;
    let mut record = out.finish_record().map_err(|error| anyhow::anyhow!("nfs-answer-too-long:{error}"))?;
    Ok(record.copy_to_bytes(record.remaining()))
}
fn accepted(xid: u32, how: accept_stat_data, result: &impl Pack) -> Result<Bytes> {
    message(xid, reply_body::MSG_ACCEPTED(accepted_reply { verf: opaque_auth::default(), reply_data: how }), result)
}
fn asked<T: Unpack>(mut input: Decoder) -> std::result::Result<T, Refusal> {
    let value = T::unpack(&mut input).map_err(|_| Refusal::Accepted(accept_stat_data::GARBAGE_ARGS))?;
    if input.is_empty() { Ok(value) } else { Err(Refusal::Accepted(accept_stat_data::GARBAGE_ARGS)) }
}

impl Server {
    fn new() -> Self {
        let random = crate::security::random_token(32);
        let start = crate::security::sha256(random.as_bytes())[..8].try_into().expect("eight bytes");
        Self {
            served: RwLock::default(),
            absent: RwLock::default(),
            answered: Mutex::default(),
            started: u64::from_be_bytes(start),
        }
    }
    /// A change of this tells clients to send again what was not on the disk yet.
    fn verifier(&self) -> writeverf3 {
        writeverf3(self.started.wrapping_add(nfs_tree::failures()).to_be_bytes())
    }
    fn served(&self) -> Arc<Vec<Arc<Served>>> {
        self.served.read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }
    /// The folder and file a handle means, if this computer may use that folder now.
    fn find(&self, peer: SocketAddr, handle: &nfs_fh3) -> Answer<(Arc<Served>, FileId)> {
        let data: &[u8; 24] = handle.data.as_ref().try_into().map_err(|_| Status::NFS3ERR_BADHANDLE)?;
        let number = |at: usize| u64::from_be_bytes(data[at..at + 8].try_into().expect("eight bytes"));
        let served = self.served();
        let Some(folder) = served.iter().find(|one| one.id == number(0)) else {
            let absent = self.absent.read().unwrap_or_else(|poisoned| poisoned.into_inner());
            // Wait for it instead of giving up what was not written yet.
            return Err(if absent.contains(&number(0)) { Status::NFS3ERR_JUKEBOX } else { Status::NFS3ERR_STALE });
        };
        if !folder.open_to(peer) {
            return Err(Status::NFS3ERR_ACCES);
        }
        Ok((folder.clone(), FileId { ino: number(8), born: number(16) as i64 }))
    }
    fn change(&self, peer: SocketAddr, handle: &nfs_fh3) -> Answer<(Arc<Served>, FileId)> {
        let found = self.find(peer, handle)?;
        found.0.writable()?;
        Ok(found)
    }

    /// Answers one request. None: a repeated one whose first copy is still at work.
    fn answer(&self, peer: SocketAddr, mut record: Decoder) -> Result<Option<Bytes>> {
        let whole = record.clone().into_remaining();
        let head = rpc_msg::unpack(&mut record).map_err(|_| anyhow::anyhow!("not-a-request"))?;
        let msg_body::CALL(body) = head.body else { bail!("not-a-request") };
        let xid = head.xid;
        if body.rpcvers != RPC_VERSION_2 {
            let versions = rejected_reply::rpc_mismatch(RPC_VERSION_2, RPC_VERSION_2);
            return message(xid, reply_body::MSG_DENIED(versions), &Void).map(Some);
        }
        let call = Call {
            peer,
            program: body.prog,
            version: body.vers,
            procedure: body.proc,
            known_user: body.cred.flavor == auth_flavor::AUTH_UNIX,
        };
        // Making, deleting and renaming: done twice, the second answer would be a wrong error.
        let once = (call.program == nfs3::PROGRAM && matches!(call.procedure, 2 | 8 | 9 | 12 | 13 | 14))
            .then(|| (xid, crate::security::sha256(&whole)));
        drop(whole);
        if let Some(key) = &once {
            let mut all = self.answered.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let answered = all.entry(peer.ip()).or_default();
            answered.tidy();
            if let Some(answer) = answered.by.get(key) {
                return Ok(answer.clone());
            }
            answered.by.insert(*key, None);
            answered.order.push_back((*key, Instant::now()));
        }
        let answer = match self.dispatch(&call, xid, record) {
            Ok(answer) => answer,
            Err(Refusal::Accepted(how)) => accepted(xid, how, &Void),
            Err(Refusal::Denied(why)) => message(xid, reply_body::MSG_DENIED(rejected_reply::auth_error(why)), &Void),
        };
        if let Some(key) = once {
            let mut all = self.answered.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(answered) = all.get_mut(&peer.ip()) {
                match &answer {
                    Ok(answer) => drop(answered.by.insert(key, Some(answer.clone()))),
                    Err(_) => {
                        answered.by.remove(&key);
                        answered.order.retain(|(told, _)| *told != key);
                    }
                }
            }
        }
        answer.map(Some)
    }

    fn dispatch(&self, call: &Call, xid: u32, input: Decoder) -> std::result::Result<Result<Bytes>, Refusal> {
        let version = match call.program {
            nfs3::PROGRAM => nfs3::VERSION,
            mount::PROGRAM => mount::VERSION,
            _ => return Err(Refusal::Accepted(accept_stat_data::PROG_UNAVAIL)),
        };
        if call.version != version {
            return Err(Refusal::Accepted(accept_stat_data::PROG_MISMATCH { low: version, high: version }));
        }
        if call.procedure != 0 && call.program == nfs3::PROGRAM && !call.known_user {
            return Err(Refusal::Denied(auth_stat::AUTH_TOOWEAK));
        }
        let peer = call.peer;
        macro_rules! reply {
            ($handler:ident) => {{
                let args = asked(input)?;
                Ok(accepted(xid, accept_stat_data::SUCCESS, &self.$handler(peer, args)))
            }};
        }
        let missing = Err(Refusal::Accepted(accept_stat_data::PROC_UNAVAIL));
        if call.program == mount::PROGRAM {
            return match MOUNT_PROGRAM::try_from(call.procedure) {
                Ok(MOUNT_PROGRAM::MOUNTPROC3_NULL | MOUNT_PROGRAM::MOUNTPROC3_UMNTALL) => {
                    asked::<Void>(input)?;
                    Ok(accepted(xid, accept_stat_data::SUCCESS, &Void))
                }
                Ok(MOUNT_PROGRAM::MOUNTPROC3_UMNT) => {
                    asked::<dirpath<'_>>(input)?;
                    Ok(accepted(xid, accept_stat_data::SUCCESS, &Void))
                }
                Ok(MOUNT_PROGRAM::MOUNTPROC3_MNT) => reply!(mount),
                Ok(MOUNT_PROGRAM::MOUNTPROC3_EXPORT) => reply!(exports),
                _ => missing,
            };
        }
        match NFS_PROGRAM::try_from(call.procedure) {
            Ok(NFS_PROGRAM::NFSPROC3_NULL) => {
                asked::<Void>(input)?;
                Ok(accepted(xid, accept_stat_data::SUCCESS, &Void))
            }
            Ok(NFS_PROGRAM::NFSPROC3_GETATTR) => reply!(getattr),
            Ok(NFS_PROGRAM::NFSPROC3_SETATTR) => reply!(setattr),
            Ok(NFS_PROGRAM::NFSPROC3_LOOKUP) => reply!(lookup),
            Ok(NFS_PROGRAM::NFSPROC3_ACCESS) => reply!(access),
            Ok(NFS_PROGRAM::NFSPROC3_READLINK) => reply!(readlink),
            Ok(NFS_PROGRAM::NFSPROC3_READ) => reply!(read),
            Ok(NFS_PROGRAM::NFSPROC3_WRITE) => reply!(write),
            Ok(NFS_PROGRAM::NFSPROC3_CREATE) => reply!(create),
            Ok(NFS_PROGRAM::NFSPROC3_MKDIR) => reply!(mkdir),
            Ok(NFS_PROGRAM::NFSPROC3_SYMLINK) => reply!(symlink),
            Ok(NFS_PROGRAM::NFSPROC3_MKNOD) => reply!(mknod),
            Ok(NFS_PROGRAM::NFSPROC3_REMOVE) => reply!(remove),
            Ok(NFS_PROGRAM::NFSPROC3_RMDIR) => reply!(rmdir),
            Ok(NFS_PROGRAM::NFSPROC3_RENAME) => reply!(rename),
            Ok(NFS_PROGRAM::NFSPROC3_LINK) => reply!(link),
            Ok(NFS_PROGRAM::NFSPROC3_READDIR) => reply!(readdir),
            Ok(NFS_PROGRAM::NFSPROC3_READDIRPLUS) => reply!(readdirplus),
            Ok(NFS_PROGRAM::NFSPROC3_FSSTAT) => reply!(fsstat),
            Ok(NFS_PROGRAM::NFSPROC3_FSINFO) => reply!(fsinfo),
            Ok(NFS_PROGRAM::NFSPROC3_PATHCONF) => reply!(pathconf),
            Ok(NFS_PROGRAM::NFSPROC3_COMMIT) => reply!(commit),
            Err(_) => missing,
        }
    }

    fn mount(&self, peer: SocketAddr, path: dirpath<'static>) -> mountres3<'static> {
        let found = std::str::from_utf8(path.0.as_ref()).ok().and_then(|path| {
            let path = path.trim_matches('/');
            let served = self.served();
            // A folder below a shared one can be mounted as well.
            let folder = served.iter().find(|one| {
                path.strip_prefix(&one.name).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })?;
            Some((folder.clone(), path[folder.name.len()..].trim_matches('/').to_owned()))
        });
        // An address that is not allowed learns nothing about which folders there are.
        let Some((folder, below)) = found.filter(|(folder, _)| folder.open_to(peer)) else {
            return mountres3::Err(mountstat3::MNT3ERR_ACCES);
        };
        let mut id = folder.tree.top();
        for part in below.split('/').filter(|part| !part.is_empty()) {
            match folder.tree.lookup(id, OsStr::new(part)) {
                Ok((attr, _)) if attr.directory && part != ".." => id = attr.id,
                Ok(_) => return mountres3::Err(mountstat3::MNT3ERR_NOTDIR),
                Err(_) => return mountres3::Err(mountstat3::MNT3ERR_NOENT),
            }
        }
        mountres3::Ok(mountres3_ok {
            fhandle: fhandle3(folder.handle(id).data),
            auth_flavors: BoundedVec::from_array([auth_flavor::AUTH_UNIX as u32]),
        })
    }
    fn exports(&self, peer: SocketAddr, _: Void) -> List<export_node<'static, 'static>> {
        List(
            self.served()
                .iter()
                .filter(|folder| folder.open_to(peer))
                .filter_map(|folder| {
                    let path = BoundedOpaque::try_from_bytes(format!("/{}", folder.name).into()).ok()?;
                    let host = BoundedOpaque::try_from_bytes(peer.ip().to_string().into()).ok()?;
                    Some(export_node { ex_dir: dirpath(path), ex_groups: List(vec![mount::name(host)]) })
                })
                .collect(),
        )
    }

    fn getattr(&self, peer: SocketAddr, args: GETATTR3args) -> GETATTR3res {
        match self.find(peer, &args.object).and_then(|(folder, id)| Ok(folder.shown(&folder.tree.attributes(id)?))) {
            Ok(obj_attributes) => GETATTR3res::Ok(GETATTR3resok { obj_attributes }),
            Err(error) => GETATTR3res::Err((error, Void)),
        }
    }
    fn setattr(&self, peer: SocketAddr, args: SETATTR3args) -> SETATTR3res {
        let done = self.change(peer, &args.object).and_then(|(folder, id)| {
            let asked = &args.new_attributes;
            if asked.uid.is_some() || asked.gid.is_some() {
                let attr = folder.tree.attributes(id)?;
                let same = |asked: set_uid3, now: u32| match asked {
                    set_uid3::Some(asked) => asked == now,
                    set_uid3::None => true,
                };
                if !same(asked.uid, attr.uid) || !same(asked.gid, attr.gid) {
                    return Err(Status::NFS3ERR_PERM);
                }
            }
            let guard = match args.guard {
                sattrguard3::Some(time) => Some(time),
                sattrguard3::None => None,
            };
            let (before, after) = folder.tree.change(id, change_of(asked), guard)?;
            Ok(around(before, folder.shown(&after)))
        });
        match done {
            Ok(obj_wcc) => SETATTR3res::Ok(SETATTR3resok { obj_wcc }),
            Err(error) => SETATTR3res::Err((error, SETATTR3resfail::default())),
        }
    }
    fn lookup(&self, peer: SocketAddr, args: LOOKUP3args<'static>) -> LOOKUP3res {
        let found = self.find(peer, &args.what.dir).and_then(|(folder, id)| {
            let (attr, above) = folder.tree.lookup(id, OsStr::from_bytes(args.what.name.as_ref()))?;
            Ok(LOOKUP3resok {
                object: folder.handle(attr.id),
                obj_attributes: folder.some(&attr),
                dir_attributes: folder.some(&above),
            })
        });
        match found {
            Ok(found) => LOOKUP3res::Ok(found),
            Err(error) => LOOKUP3res::Err((error, LOOKUP3resfail::default())),
        }
    }
    fn access(&self, peer: SocketAddr, args: ACCESS3args) -> ACCESS3res {
        let found = self.find(peer, &args.object).and_then(|(folder, id)| {
            let attr = folder.tree.attributes(id)?;
            let mut may = ACCESS3_READ;
            if attr.directory {
                may |= ACCESS3_LOOKUP;
            } else if attr.mode & 0o100 != 0 {
                may |= ACCESS3_EXECUTE;
            }
            if folder.write {
                may |= ACCESS3_MODIFY | ACCESS3_EXTEND;
                if attr.directory {
                    may |= ACCESS3_DELETE;
                }
            }
            Ok(ACCESS3resok { obj_attributes: folder.some(&attr), access: args.access & may })
        });
        match found {
            Ok(found) => ACCESS3res::Ok(found),
            Err(error) => ACCESS3res::Err((error, ACCESS3resfail::default())),
        }
    }
    /// Links are never shown, so there is nothing to read.
    fn readlink(&self, peer: SocketAddr, args: READLINK3args) -> READLINK3res<'static> {
        let error = self.find(peer, &args.symlink).map_or_else(|error| error, |_| Status::NFS3ERR_INVAL);
        READLINK3res::Err((error, READLINK3resfail::default()))
    }
    fn read(&self, peer: SocketAddr, args: READ3args) -> READ3res<'static> {
        let found = self.find(peer, &args.file).and_then(|(folder, id)| {
            let (data, eof, attr) = folder.tree.read(id, args.offset, args.count.min(PIECE) as usize)?;
            Ok(READ3resok {
                file_attributes: folder.some(&attr),
                count: data.len() as u32,
                eof,
                data: Opaque::from_bytes(data),
            })
        });
        match found {
            Ok(found) => READ3res::Ok(found),
            Err(error) => READ3res::Err((error, READ3resfail::default())),
        }
    }
    fn write(&self, peer: SocketAddr, args: WRITE3args<'static>) -> WRITE3res {
        let done = self.change(peer, &args.file).and_then(|(folder, id)| {
            let data: &[u8] = args.data.as_ref();
            if data.len() != args.count as usize {
                return Err(Status::NFS3ERR_INVAL);
            }
            let now = match args.stable {
                stable_how::UNSTABLE => None,
                stable_how::DATA_SYNC => Some(false),
                stable_how::FILE_SYNC => Some(true),
            };
            // Asked before writing: a failure during it must show as a change.
            let verf = self.verifier();
            let (before, after) = folder.tree.write(id, args.offset, data, now)?;
            Ok(WRITE3resok {
                file_wcc: around(before, folder.shown(&after)),
                count: args.count,
                committed: args.stable,
                verf,
            })
        });
        match done {
            Ok(done) => WRITE3res::Ok(done),
            Err(error) => WRITE3res::Err((error, WRITE3resfail::default())),
        }
    }
    fn commit(&self, peer: SocketAddr, args: COMMIT3args) -> COMMIT3res {
        match self.change(peer, &args.file).and_then(|(folder, id)| Ok(folder.some(&folder.tree.commit(id)?))) {
            Ok(after) => COMMIT3res::Ok(COMMIT3resok {
                file_wcc: wcc_data { before: pre_op_attr::None, after },
                verf: self.verifier(),
            }),
            Err(error) => COMMIT3res::Err((error, COMMIT3resfail { file_wcc: wcc_data::default() })),
        }
    }
    fn create(&self, peer: SocketAddr, args: CREATE3args<'static>) -> CREATE3res {
        let done = self.change(peer, &args.where_.dir).and_then(|(folder, id)| {
            let (change, keep, verifier) = match &args.how {
                createhow3::UNCHECKED(asked) => (change_of(asked), false, None),
                createhow3::GUARDED(asked) => (change_of(asked), true, None),
                createhow3::EXCLUSIVE(verifier) => (Change::default(), true, Some(verifier.0)),
            };
            let name = OsStr::from_bytes(args.where_.name.as_ref());
            let made = folder.tree.create(id, name, change, keep, verifier)?;
            Ok(CREATE3resok {
                obj: post_op_fh3::Some(folder.handle(made.attr.id)),
                obj_attributes: folder.some(&made.attr),
                dir_wcc: around(made.before, folder.shown(&made.after)),
            })
        });
        match done {
            Ok(done) => CREATE3res::Ok(done),
            Err(error) => CREATE3res::Err((error, CREATE3resfail::default())),
        }
    }
    fn mkdir(&self, peer: SocketAddr, args: MKDIR3args<'static>) -> MKDIR3res {
        let done = self.change(peer, &args.where_.dir).and_then(|(folder, id)| {
            let made = folder.tree.make_folder(id, OsStr::from_bytes(args.where_.name.as_ref()))?;
            Ok(MKDIR3resok {
                obj: post_op_fh3::Some(folder.handle(made.attr.id)),
                obj_attributes: folder.some(&made.attr),
                dir_wcc: around(made.before, folder.shown(&made.after)),
            })
        });
        match done {
            Ok(done) => MKDIR3res::Ok(done),
            Err(error) => MKDIR3res::Err((error, MKDIR3resfail::default())),
        }
    }
    fn symlink(&self, peer: SocketAddr, args: SYMLINK3args<'static>) -> SYMLINK3res {
        let error = self.change(peer, &args.where_.dir).map_or_else(|error| error, |_| Status::NFS3ERR_NOTSUPP);
        SYMLINK3res::Err((error, SYMLINK3resfail::default()))
    }
    fn mknod(&self, peer: SocketAddr, args: MKNOD3args<'static>) -> MKNOD3res {
        let error = self.change(peer, &args.where_.dir).map_or_else(|error| error, |_| Status::NFS3ERR_NOTSUPP);
        MKNOD3res::Err((error, MKNOD3resfail { dir_wcc: wcc_data::default() }))
    }
    fn link(&self, peer: SocketAddr, args: LINK3args<'static>) -> LINK3res {
        let error = self.change(peer, &args.link.dir).map_or_else(|error| error, |_| Status::NFS3ERR_NOTSUPP);
        LINK3res::Err((error, LINK3resfail { file_attributes: post_op_attr::None, linkdir_wcc: wcc_data::default() }))
    }
    fn remove(&self, peer: SocketAddr, args: REMOVE3args<'static>) -> REMOVE3res {
        let done = self.change(peer, &args.object.dir).and_then(|(folder, id)| {
            let (before, after) = folder.tree.remove(id, OsStr::from_bytes(args.object.name.as_ref()))?;
            Ok(around(before, folder.shown(&after)))
        });
        match done {
            Ok(dir_wcc) => REMOVE3res::Ok(REMOVE3resok { dir_wcc }),
            Err(error) => REMOVE3res::Err((error, REMOVE3resfail::default())),
        }
    }
    fn rmdir(&self, peer: SocketAddr, args: RMDIR3args<'static>) -> RMDIR3res {
        let done = self.change(peer, &args.object.dir).and_then(|(folder, id)| {
            let (before, after) = folder.tree.remove_folder(id, OsStr::from_bytes(args.object.name.as_ref()))?;
            Ok(around(before, folder.shown(&after)))
        });
        match done {
            Ok(dir_wcc) => RMDIR3res::Ok(RMDIR3resok { dir_wcc }),
            Err(error) => RMDIR3res::Err((error, RMDIR3resfail { dir_wcc: wcc_data::default() })),
        }
    }
    fn rename(&self, peer: SocketAddr, args: RENAME3args<'static, 'static>) -> RENAME3res {
        let done = self.change(peer, &args.from.dir).and_then(|(folder, from)| {
            let (other, to) = self.change(peer, &args.to.dir)?;
            if other.id != folder.id {
                return Err(Status::NFS3ERR_XDEV);
            }
            let [source, target] = folder.tree.rename(
                from,
                OsStr::from_bytes(args.from.name.as_ref()),
                to,
                OsStr::from_bytes(args.to.name.as_ref()),
            )?;
            Ok(RENAME3resok {
                fromdir_wcc: around(source.0, folder.shown(&source.1)),
                todir_wcc: around(target.0, folder.shown(&target.1)),
            })
        });
        match done {
            Ok(done) => RENAME3res::Ok(done),
            Err(error) => RENAME3res::Err((error, RENAME3resfail::default())),
        }
    }

    fn readdir(&self, peer: SocketAddr, args: READDIR3args) -> READDIR3res<'static> {
        let found = self.find(peer, &args.dir).and_then(|(folder, id)| {
            let (attr, all) = folder.tree.list(id)?;
            // The fixed part of an answer is about 120 bytes.
            let mut room = (args.count.min(PIECE) as usize).saturating_sub(160);
            let mut entries = Vec::new();
            for (cookie, name) in [(1, "."), (2, "..")] {
                let ino = if cookie == 1 { id.ino } else { folder.tree.parent(id).ino };
                if args.cookie < cookie {
                    entries.push(entry3 { fileid: ino, name: name.as_bytes().into(), cookie });
                }
            }
            let start = all.partition_point(|entry| entry.cookie <= args.cookie);
            let mut eof = true;
            for entry in &all[start..] {
                let entry =
                    entry3 { fileid: entry.ino, name: entry.name.as_bytes().to_vec().into(), cookie: entry.cookie };
                let size = entry.packed_size() + 4;
                if size > room {
                    eof = false;
                    break;
                }
                room -= size;
                entries.push(entry);
            }
            if entries.is_empty() && !eof {
                return Err(Status::NFS3ERR_TOOSMALL);
            }
            Ok(READDIR3resok {
                dir_attributes: folder.some(&attr),
                cookieverf: cookieverf3::default(),
                reply: dirlist3 { entries: List(entries), eof },
            })
        });
        match found {
            Ok(found) => READDIR3res::Ok(found),
            Err(error) => READDIR3res::Err((error, READDIR3resfail::default())),
        }
    }
    fn readdirplus(&self, peer: SocketAddr, args: READDIRPLUS3args) -> READDIRPLUS3res<'static> {
        let found = self.find(peer, &args.dir).and_then(|(folder, id)| {
            let (attr, all) = folder.tree.list(id)?;
            let mut room = (args.maxcount.min(PIECE) as usize).saturating_sub(160);
            let mut entries = Vec::new();
            for (cookie, name) in [(1, "."), (2, "..")] {
                let ino = if cookie == 1 { id.ino } else { folder.tree.parent(id).ino };
                if args.cookie < cookie {
                    entries.push(entryplus3 {
                        fileid: ino,
                        name: name.as_bytes().into(),
                        cookie,
                        name_attributes: post_op_attr::None,
                        name_handle: post_op_fh3::None,
                    });
                    room = room.saturating_sub(40);
                }
            }
            let start = all.partition_point(|entry| entry.cookie <= args.cookie);
            let mut page = Vec::new();
            for entry in &all[start..] {
                // Numbers, attributes and handle, and the name filled up to four bytes.
                let size = 4 + 8 + 4 + entry.name.len().next_multiple_of(4) + 8 + 4 + 84 + 4 + 4 + 24;
                if size > room {
                    break;
                }
                room -= size;
                page.push(entry);
            }
            if entries.is_empty() && page.is_empty() && start < all.len() {
                return Err(Status::NFS3ERR_TOOSMALL);
            }
            let eof = start + page.len() == all.len();
            let names = page.iter().map(|entry| entry.name.as_os_str()).collect::<Vec<_>>();
            for (entry, attr) in page.iter().zip(folder.tree.entries(id, &names)?) {
                entries.push(entryplus3 {
                    fileid: entry.ino,
                    name: entry.name.as_bytes().to_vec().into(),
                    cookie: entry.cookie,
                    name_attributes: attr.as_ref().map_or(post_op_attr::None, |attr| folder.some(attr)),
                    name_handle: attr.map_or(post_op_fh3::None, |attr| post_op_fh3::Some(folder.handle(attr.id))),
                });
            }
            Ok(READDIRPLUS3resok {
                dir_attributes: folder.some(&attr),
                cookieverf: cookieverf3::default(),
                reply: dirlistplus3 { entries: List(entries), eof },
            })
        });
        match found {
            Ok(found) => READDIRPLUS3res::Ok(found),
            Err(error) => READDIRPLUS3res::Err((error, READDIRPLUS3resfail::default())),
        }
    }

    fn fsstat(&self, peer: SocketAddr, args: FSSTAT3args) -> FSSTAT3res {
        let found = self.find(peer, &args.fsroot).and_then(|(folder, id)| {
            let attr = folder.tree.attributes(id)?;
            let [tbytes, fbytes, abytes, tfiles, ffiles, afiles] = folder.tree.space()?;
            let obj_attributes = folder.some(&attr);
            Ok(FSSTAT3resok { obj_attributes, tbytes, fbytes, abytes, tfiles, ffiles, afiles, invarsec: 0 })
        });
        match found {
            Ok(found) => FSSTAT3res::Ok(found),
            Err(error) => FSSTAT3res::Err((error, FSSTAT3resfail::default())),
        }
    }
    fn fsinfo(&self, peer: SocketAddr, args: FSINFO3args) -> FSINFO3res {
        let found = self.find(peer, &args.fsroot).and_then(|(folder, id)| {
            Ok(FSINFO3resok {
                obj_attributes: folder.some(&folder.tree.attributes(id)?),
                rtmax: PIECE,
                rtpref: PIECE,
                rtmult: 4096,
                wtmax: PIECE,
                wtpref: PIECE,
                wtmult: 4096,
                dtpref: 128 * 1024,
                maxfilesize: i64::MAX as u64,
                time_delta: nfstime3 { seconds: 0, nseconds: 1 },
                properties: FSF3_HOMOGENEOUS | FSF3_CANSETTIME,
            })
        });
        match found {
            Ok(found) => FSINFO3res::Ok(found),
            Err(error) => FSINFO3res::Err((error, FSINFO3resfail::default())),
        }
    }
    fn pathconf(&self, peer: SocketAddr, args: PATHCONF3args) -> PATHCONF3res {
        let found =
            self.find(peer, &args.object).and_then(|(folder, id)| Ok(folder.some(&folder.tree.attributes(id)?)));
        match found {
            Ok(obj_attributes) => PATHCONF3res::Ok(PATHCONF3resok {
                obj_attributes,
                linkmax: 1,
                name_max: 255,
                no_trunc: true,
                chown_restricted: true,
                case_insensitive: false,
                case_preserving: true,
            }),
            Err(error) => PATHCONF3res::Err((error, PATHCONF3resfail::default())),
        }
    }

    /// Takes over what `nfs.json` says. A folder that stays the same keeps what it remembers.
    fn take(&self, access: &Access, data: &Path) {
        let before = self.served();
        let (mut now, mut absent) = (Vec::new(), HashSet::new());
        let known_absent = self.absent.read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
        for shared in access.exports.iter().filter(|_| access.network) {
            let path = data.join(&shared.path);
            let known = before.iter().find(|one| one.id == shared.number() && one.path == path && one.tree.current());
            let tree = match known {
                Some(known) => known.tree.clone(),
                None => match Tree::open(&path) {
                    Ok(tree) => Arc::new(tree),
                    Err(error) => {
                        if !known_absent.contains(&shared.number()) {
                            eprintln!("nfs: {} cannot be opened: {error}", shared.path);
                        }
                        absent.insert(shared.number());
                        continue;
                    }
                },
            };
            let write = shared.write && tree.tells_files_apart();
            if write != shared.write && known.is_none() {
                eprintln!("nfs: {} can only be read: its file system does not say when a file was made", shared.path);
            }
            now.push(Arc::new(Served {
                id: shared.number(),
                name: shared.name.clone(),
                path,
                clients: shared.nets(),
                write,
                any_port: shared.any_port,
                tree,
            }));
        }
        *self.absent.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = absent;
        *self.served.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = Arc::new(now);
    }
    fn something_absent(&self) -> bool {
        !self.absent.read().unwrap_or_else(|poisoned| poisoned.into_inner()).is_empty()
    }
    fn look_after(&self) {
        self.answered.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).retain(|_, answered| {
            answered.tidy();
            !answered.order.is_empty()
        });
        for folder in self.served().iter() {
            folder.tree.close_unused();
            if folder.tree.should_search() {
                let tree = folder.tree.clone();
                std::thread::spawn(move || tree.search());
            }
        }
    }
    fn knows(&self, peer: SocketAddr) -> bool {
        self.served().iter().any(|folder| folder.open_to(peer))
    }
}

async fn read_record(from: &mut (impl AsyncReadExt + Unpin)) -> Result<Option<Decoder>> {
    let mut marker = [0u8; 4];
    match tokio::time::timeout(IDLE, from.read_exact(&mut marker)).await {
        Err(_) => return Ok(None),
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Ok(read) => read?,
    };
    let mut record = RecordBuf::new(RECORD);
    tokio::time::timeout(PATIENCE, async {
        loop {
            record.start_fragment(marker)?;
            while let Some(mut room) = record.buf_mut() {
                if from.read_buf(&mut room).await? == 0 {
                    bail!("connection-ended-inside-a-request")
                }
            }
            if record.is_complete() {
                return Ok(());
            }
            from.read_exact(&mut marker).await?;
        }
    })
    .await
    .context("request-too-slow")??;
    Ok(Some(record.into_decoder()))
}

/// What one computer has open.
struct Guest {
    connections: usize,
    at_once: Arc<Semaphore>,
}

async fn converse(server: Arc<Server>, stream: TcpStream, peer: SocketAddr, of_computer: Arc<Semaphore>) -> Result<()> {
    stream.set_nodelay(true)?;
    let (mut from, mut to) = stream.into_split();
    let (answers, mut ready) = mpsc::channel(AT_ONCE);
    let at_once = Arc::new(Semaphore::new(AT_ONCE));
    let (damaged, mut end) = mpsc::channel::<()>(1);
    let reading = async {
        while let Some(record) = read_record(&mut from).await? {
            // Reading stops while too much is at work, so nobody can pile up requests here.
            // An answer counts until it is taken: a megabyte each adds up.
            let permits = (at_once.clone().acquire_owned().await?, of_computer.clone().acquire_owned().await?);
            let (server, answers, damaged) = (server.clone(), answers.clone(), damaged.clone());
            tokio::spawn(async move {
                let answer = tokio::task::spawn_blocking(move || server.answer(peer, record)).await;
                match answer {
                    Ok(Ok(Some(answer))) => drop(answers.send((answer, permits)).await),
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        note(format_args!("request from {} not understood: {error}", peer.ip()));
                        let _ = damaged.try_send(());
                    }
                    Err(error) => note(format_args!("a request failed: {error}")),
                }
            });
        }
        anyhow::Ok(())
    };
    let writing = async {
        while let Some((answer, permits)) = ready.recv().await {
            tokio::time::timeout(PATIENCE, to.write_all(&answer)).await.context("answer-not-taken")??;
            drop(permits);
        }
        anyhow::Ok(())
    };
    tokio::select! { ended = reading => ended, ended = writing => ended, _ = end.recv() => Ok(()) }
}

/// The private addresses of this machine, without those of containers.
pub(crate) fn addresses() -> Vec<String> {
    let mut found = home_addresses().map(|(ip, _)| ip.to_string()).collect::<Vec<_>>();
    found.sort();
    found.dedup();
    found
}
/// Those addresses with the size of their network.
pub(crate) fn home_addresses() -> impl Iterator<Item = (IpAddr, IpNet)> {
    nix::ifaddrs::getifaddrs()
        .into_iter()
        .flatten()
        .filter(|one| {
            !["lo", "docker", "br-", "veth", "virbr", "cni", "flannel"]
                .iter()
                .any(|name| one.interface_name.starts_with(name))
        })
        .filter_map(|one| {
            let address = one.address?;
            let ip = match (address.as_sockaddr_in(), address.as_sockaddr_in6()) {
                (Some(v4), _) => IpAddr::V4(v4.ip()),
                (_, Some(v6)) => IpAddr::V6(v6.ip()),
                _ => return None,
            };
            let mask = one.netmask?;
            let mask = match (mask.as_sockaddr_in(), mask.as_sockaddr_in6()) {
                (Some(v4), _) => IpAddr::V4(v4.ip()),
                (_, Some(v6)) => IpAddr::V6(v6.ip()),
                _ => return None,
            };
            let local = matches!(ip, IpAddr::V6(v6) if v6.is_unicast_link_local())
                || matches!(ip, IpAddr::V4(v4) if v4.is_link_local());
            let net = IpNet::with_netmask(ip, mask).ok()?;
            (!local && nfs::private(ip)).then_some((ip, net))
        })
}

/// What the web page shows about this server. `more` is what only one of them has to say.
pub(crate) fn report(control: &Path, listening: bool, problem: &str, more: serde_json::Value) -> Result<()> {
    let mut text = json!({"v":1,"time":crate::auth::now(),"listening":listening,"problem":problem,
        "addresses":if listening { addresses() } else { Vec::new() }});
    if let (Some(text), serde_json::Value::Object(more)) = (text.as_object_mut(), more) {
        text.extend(more);
    }
    let staged = control.join(".status.json.new");
    std::fs::write(&staged, text.to_string())?;
    std::fs::rename(staged, control.join("status.json"))?;
    Ok(())
}
/// A folder of the host that was replaced, by a restore for example, stays the old, deleted one in here
/// until the container starts again.
pub(crate) fn replaced(data: &Path) -> bool {
    ["shared", "teams", "homes"]
        .iter()
        .any(|name| std::fs::metadata(data.join(name)).is_ok_and(|meta| meta.nlink() == 0))
}
pub fn healthcheck(control: &Path) -> Result<()> {
    let status: serde_json::Value = serde_json::from_slice(&std::fs::read(control.join("status.json"))?)?;
    if status["time"].as_i64().is_none_or(|time| (crate::auth::now() - time).abs() > nfs::STATUS_MAX_AGE) {
        bail!("status-too-old")
    }
    Ok(())
}

pub async fn run() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("NAS_NFS_DATA").unwrap_or_else(|| "/shares".into()));
    let port = std::env::var("NAS_NFS_PORT").ok().and_then(|value| value.parse().ok()).unwrap_or(PORT);
    let days = std::env::var("NAS_SMB_RECYCLE_DAYS").ok().and_then(|value| value.parse::<i64>().ok()).unwrap_or(30);
    let control = nfs::directory();
    let server = Arc::new(Server::new());
    let (mut seen, mut listener, mut connections) = (None, None::<TcpListener>, JoinSet::<IpAddr>::new());
    let (mut guests, mut tried) = (HashMap::<IpAddr, Guest>::new(), Instant::now());
    let (mut told, mut reported) = (None, Instant::now());
    let mut cleaned = None::<Instant>;
    let cleaning = Arc::new(AtomicBool::new(false));
    let mut second = tokio::time::interval(Duration::from_secs(1));
    let mut end = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        let accepted = async {
            match &listener {
                Some(listener) => listener.accept().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = end.recv() => return Ok(()),
            Some(ended) = connections.join_next(), if !connections.is_empty() => {
                if let Ok(ip) = ended
                    && let Some(guest) = guests.get_mut(&ip)
                {
                    guest.connections -= 1;
                    if guest.connections == 0 {
                        guests.remove(&ip);
                    }
                }
                // All of them were ended because nothing is shared any more.
                if connections.is_empty() {
                    guests.clear();
                }
                continue;
            }
            arrived = accepted => {
                let Ok((stream, peer)) = arrived else {
                    // Out of descriptors, for example. Trying again at once would only burn time.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let peer = SocketAddr::new(peer.ip().to_canonical(), peer.port());
                if connections.len() >= CONNECTIONS || !nfs::private(peer.ip()) || !server.knows(peer) {
                    continue;
                }
                let guest = guests
                    .entry(peer.ip())
                    .or_insert_with(|| Guest { connections: 0, at_once: Arc::new(Semaphore::new(AT_ONCE_EACH)) });
                if guest.connections < CONNECTIONS_EACH {
                    guest.connections += 1;
                    let (server, at_once) = (server.clone(), guest.at_once.clone());
                    connections.spawn(async move {
                        if let Err(error) = converse(server, stream, peer, at_once).await {
                            note(format_args!("connection of {} ended: {error}", peer.ip()));
                        }
                        peer.ip()
                    });
                }
                continue;
            }
            _ = second.tick() => {}
        }
        let file = control.join("nfs.json");
        let stamp = std::fs::metadata(&file).ok().map(|now| (now.ino(), now.mtime(), now.mtime_nsec(), now.len()));
        // A folder may also come back or move without a change of the file.
        let moved = server.served().iter().any(|folder| !folder.tree.current());
        let again = server.something_absent() && tried.elapsed() > AGAIN;
        if stamp != seen || moved || again {
            (seen, tried) = (stamp, Instant::now());
            // Anything but the exact form shares nothing.
            let access = std::fs::read(&file).ok().and_then(|raw| Access::checked(&raw)).unwrap_or_default();
            let (server, data) = (server.clone(), data.clone());
            // On a thread of its own: a change of rights does not queue behind the clients' requests.
            let (done, taken) = tokio::sync::oneshot::channel();
            std::thread::spawn(move || {
                server.take(&access, &data);
                let _ = done.send(());
            });
            taken.await?;
        }
        let mut problem = "";
        if server.served().is_empty() {
            listener = None;
            connections.abort_all();
        } else if listener.is_none() {
            match TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)).await {
                Ok(bound) => listener = Some(bound),
                Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => problem = "port-in-use",
                Err(_) => match TcpListener::bind(("0.0.0.0", port)).await {
                    Ok(bound) => listener = Some(bound),
                    Err(error) => {
                        eprintln!("nfs: port {port} cannot be opened: {error}");
                        problem = "port-unavailable";
                    }
                },
            }
        }
        let now = Some((listener.is_some(), problem));
        if now != told || reported.elapsed() >= Duration::from_secs(30) {
            if replaced(&data) {
                // Docker starts it again, and then it has the new folder.
                bail!("a folder was replaced on the host")
            }
            (told, reported) = (now, Instant::now());
            if let Err(error) = report(&control, listener.is_some(), problem, json!({})) {
                eprintln!("nfs: status not written: {error}");
            }
        }
        server.look_after();
        if days > 0
            && cleaned.is_none_or(|at| at.elapsed() > Duration::from_secs(86_400))
            && !server.served().is_empty()
            && !cleaning.swap(true, Ordering::SeqCst)
        {
            cleaned = Some(Instant::now());
            let (server, cleaning) = (server.clone(), cleaning.clone());
            std::thread::spawn(move || {
                let removed = server
                    .served()
                    .iter()
                    .filter(|folder| folder.write)
                    .map(|folder| folder.tree.empty_recycle(days as u64))
                    .sum::<usize>();
                if removed > 0 {
                    println!("nfs: {removed} files deleted more than {days} days ago removed for good");
                }
                cleaning.store(false, Ordering::SeqCst);
            });
        }
    }
}

#[cfg(test)]
#[path = "nfs_server_tests.rs"]
mod tests;
