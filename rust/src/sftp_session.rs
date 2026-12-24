//! One signed-in person: the two small programs behind every SFTP session.
//!
//! `attach` is what sshd starts for somebody who signed in, whatever they asked for. It runs under a user
//! id of its own that owns no file and reaches none. All it does is hand its input and output to the
//! supervisor (`sftp_server.rs`) and wait for the end.
//!
//! `worker` is started by the supervisor. It may open files, so before it reads the first byte of the
//! client it gives up everything but the folders of this person (`confine.rs`).
use crate::{
    confine::{self, Filter, READ, Ruleset},
    nfs_tree::Tree,
    sftp::Grant,
    sftp_protocol::{NO_LIMIT, Session, Share},
};
use anyhow::{Context, Result, bail};
use nix::{
    cmsg_space,
    sys::socket::{ControlMessage, MsgFlags, sendmsg},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, IoSlice, Read},
    os::{
        fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

/// Set by sshd: what the client wanted to run, or the name of the SFTP subsystem.
const ASKED: &str = "SSH_ORIGINAL_COMMAND";
pub const LONGEST: usize = 4096;
/// Where the worker finds its connection to the supervisor.
pub const CONTROL: RawFd = 3;

/// How a session ended.
#[derive(Debug, Default, Deserialize, Serialize)]
pub struct End {
    pub exit: i32,
    /// For the person, on the error output.
    pub say: String,
}

/// The program sshd starts. Returns the exit code.
pub fn attach() -> Result<i32> {
    let directory = PathBuf::from(std::env::var_os("NAS_SFTP_RUN").unwrap_or_else(|| "/run/sftp".into()));
    let supervisor = UnixStream::connect(directory.join("attach.sock"))?;
    let asked = std::env::var(ASKED).unwrap_or_default();
    let mut asked = asked.into_bytes();
    asked.truncate(LONGEST - 1);
    asked.push(b'\n'); // so that there is always something to send
    hand_over(&supervisor, &asked)?;
    // The client must see the end as soon as the worker is gone, so no other copy stays open.
    // SAFETY: nothing in this process uses its input and output any more.
    unsafe {
        drop(OwnedFd::from_raw_fd(0));
        drop(OwnedFd::from_raw_fd(1));
    }
    let mut answer = String::new();
    BufReader::new(supervisor).take(LONGEST as u64).read_line(&mut answer)?;
    let end = serde_json::from_str::<End>(&answer).unwrap_or(End { exit: 1, say: String::new() });
    if !end.say.is_empty() {
        eprintln!("{}", end.say);
    }
    Ok(end.exit)
}
fn hand_over(supervisor: &UnixStream, asked: &[u8]) -> Result<()> {
    let fds = [0, 1, 2];
    let sent = sendmsg::<()>(
        supervisor.as_raw_fd(),
        &[IoSlice::new(asked)],
        &[ControlMessage::ScmRights(&fds)],
        MsgFlags::empty(),
        None,
    )?;
    if sent == asked.len() { Ok(()) } else { bail!("not-handed-over") }
}
/// The other side of it: what was asked for, and input, output and error output of the client.
pub fn take_over(from: &UnixStream) -> Result<(String, [OwnedFd; 3])> {
    let mut asked = vec![0; LONGEST];
    // As many as the kernel ever passes at once.
    let mut room = cmsg_space!([RawFd; 253]);
    room.resize(room.capacity(), 0);
    let mut fds = Vec::new();
    // By hand: whatever arrives is owned before anything can fail, or it would stay open here for good.
    // SAFETY: the message points to buffers that live until the end of the block, and the kernel says how
    // much of them it filled. The descriptors are new, and nobody else has them.
    let (length, whole) = unsafe {
        let mut into = libc::iovec { iov_base: asked.as_mut_ptr().cast(), iov_len: asked.len() };
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &mut into;
        message.msg_iovlen = 1;
        message.msg_control = room.as_mut_ptr().cast();
        message.msg_controllen = room.len() as _;
        let length = libc::recvmsg(from.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC);
        if length < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut part = libc::CMSG_FIRSTHDR(&message);
        while let Some(header) = part.as_ref() {
            if (header.cmsg_level, header.cmsg_type) == (libc::SOL_SOCKET, libc::SCM_RIGHTS) {
                let bytes = header.cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                let first = libc::CMSG_DATA(part).cast::<RawFd>();
                for index in 0..bytes / std::mem::size_of::<RawFd>() {
                    fds.push(OwnedFd::from_raw_fd(first.add(index).read_unaligned()));
                }
            }
            part = libc::CMSG_NXTHDR(&message, part);
        }
        (length as usize, message.msg_flags & libc::MSG_CTRUNC == 0)
    };
    asked.truncate(length);
    let asked = String::from_utf8(asked).context("command-not-text")?;
    let fds = fds.try_into().ok().filter(|_| whole).context("no-input-and-output")?;
    Ok((asked.trim_end_matches('\n').to_owned(), fds))
}

/// Calls the kernel no longer answers to a worker: starting programs, signals, links and devices, and
/// what changes a file by its path without Landlock looking at it.
const DENIED: &[i64] = &[
    libc::SYS_execve,
    libc::SYS_execveat,
    libc::SYS_kill,
    libc::SYS_tkill,
    libc::SYS_tgkill,
    libc::SYS_rt_sigqueueinfo,
    libc::SYS_rt_tgsigqueueinfo,
    libc::SYS_truncate,
    libc::SYS_linkat,
    libc::SYS_symlinkat,
    libc::SYS_mknodat,
    libc::SYS_fchmodat,
    452, // fchmodat2
    463, // setxattrat
    466, // removexattrat
    469, // file_setattr
    libc::SYS_memfd_create,
    libc::SYS_pidfd_open,
    libc::SYS_pidfd_getfd,
    libc::SYS_pidfd_send_signal,
    libc::SYS_setuid,
    libc::SYS_setgid,
    libc::SYS_keyctl,
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_perf_event_open,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_link,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_symlink,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_mknod,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_chmod,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_utime,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_utimes,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_futimesat,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_fork,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_vfork,
];

/// To change what is in a folder.
pub const CHANGE: u64 = confine::WRITE_FILE
    | confine::REMOVE_FILE
    | confine::REMOVE_DIR
    | confine::MAKE_FILE
    | confine::MAKE_DIR
    | confine::REFER
    | confine::TRUNCATE;

fn confine(grant: &Grant) -> Result<()> {
    // The first version refuses to move a file into another folder. There, and without any, what is left
    // is that `nfs_tree.rs` opens nothing outside.
    let rules = if confine::abi().unwrap_or(0) >= 2 { Some(Ruleset::new()?) } else { None };
    if let Some(rules) = &rules {
        for folder in &grant.folders {
            let rights = if folder.write { READ | CHANGE } else { READ };
            // One that is gone, such as one on a disk that is not mounted, is not in the list either.
            let _ = rules.allow(Path::new(&folder.path), rights);
        }
    }
    nix::sys::prctl::set_dumpable(false)?;
    Ok(confine::enforce(rules.as_ref(), &Filter::new(DENIED, &[], false)?.alone())?)
}

/// Serves SFTP on its input and output. Everything it may do arrives as the first line on `CONTROL`;
/// later lines say how much room there is, and their end means that the session is over.
pub fn worker() -> Result<()> {
    // SAFETY: the supervisor put this descriptor there for us, and nothing else uses it.
    let mut control = BufReader::new(unsafe { UnixStream::from_raw_fd(CONTROL) });
    let mut line = String::new();
    control.read_line(&mut line)?;
    let grant: Grant = serde_json::from_str(&line).context("no-grant")?;
    nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o007));
    // When memory runs out, a session ends before the services do.
    let _ = std::fs::write("/proc/self/oom_score_adj", "500");
    let mut rooms = HashMap::new();
    let mut shares = Vec::new();
    for folder in &grant.folders {
        let Ok(tree) = Tree::open(Path::new(&folder.path)) else { continue };
        let room = Arc::new(AtomicU64::new(folder.room.unwrap_or(NO_LIMIT)));
        rooms.insert(folder.name.clone(), room.clone());
        shares.push(Share {
            // Only the own folder: what a team or everybody has is not one person's to delete for good.
            keep_deleted: grant.keep_deleted || folder.name != "home",
            name: folder.name.clone(),
            write: folder.write,
            tree,
            room,
        });
    }
    let input = File::from(std::io::stdin().as_fd().try_clone_to_owned()?);
    let output = File::from(std::io::stdout().as_fd().try_clone_to_owned()?);
    confine(&grant)?;
    // Threads started from here on are confined as well.
    std::thread::spawn(move || {
        for line in control.lines() {
            let Ok(news) = line.map_err(drop).and_then(|line| serde_json::from_str(&line).map_err(drop)) else { break };
            let news: HashMap<String, Option<u64>> = news;
            for (name, room) in news {
                if let Some(known) = rooms.get(&name) {
                    known.store(room.unwrap_or(NO_LIMIT), Ordering::Relaxed);
                }
            }
        }
        std::process::exit(1);
    });
    // Whatever the client did wrong, the answer is that the session ends.
    if let Err(error) = Session::new(shares).serve(input, output)
        && error.kind() == std::io::ErrorKind::InvalidData
    {
        eprintln!("This is not SFTP: {error}");
        std::process::exit(1);
    }
    Ok(())
}

/// Removes for good what was deleted long ago: `sftp-clean DAYS FOLDER...`.
pub fn clean(arguments: Vec<String>) -> Result<()> {
    let days = arguments.first().and_then(|days| days.parse().ok()).context("how-many-days")?;
    let folders = arguments[1..].iter().filter_map(|folder| Tree::open(Path::new(folder)).ok());
    let removed = folders.map(|tree| tree.empty_recycle(days)).sum::<usize>();
    if removed > 0 {
        println!("sftp: {removed} files deleted more than {days} days ago removed for good");
    }
    Ok(())
}

#[cfg(test)]
#[path = "sftp_session_tests.rs"]
mod tests;
