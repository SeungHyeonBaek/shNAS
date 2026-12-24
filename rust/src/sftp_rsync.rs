//! rsync for one signed-in person.
//!
//! The program is the real rsync, started the way its own daemon mode over SSH works: the client asks for
//! `rsync --server --daemon .`, and folders are modules that we define. The older way, where the client
//! sends options and a path of the server, is refused: there the client would say what is allowed.
//!
//! rsync has its own list of names it hides, and there are ways around it. What counts is the cage
//! (`confine.rs`): the kernel opens to it, one by one, what is in the folders of this person and not hidden.
//! That is why it cannot make anything new right at the top of a folder, only below.
//!
//! It knows nothing of a limit for a folder, so this process stays beside it, outside of the cage and
//! without a word from the client, and looks at what is written.
use crate::{
    confine::{self, Filter, READ, READ_FILE, Ruleset},
    files, nfs_tree, paths,
    sftp::{Folder, Grant},
    sftp_protocol::spare,
    sftp_server::processes,
    sftp_session::{CHANGE, CONTROL},
};
use anyhow::{Context, Result};
use nix::{
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use std::{
    collections::HashMap,
    ffi::OsStr,
    io::{BufRead, BufReader, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{net::UnixStream, process::CommandExt},
    },
    path::Path,
    process::Command,
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};

const PROGRAM: &str = "/usr/bin/rsync";
/// The whole command of a client that asks for `NAME@NAS::home/folder`.
pub const ASKED: &str = "rsync --server --daemon .";

/// Whether this server can offer it. Before the third version of Landlock a program can empty files
/// outside of its folders, and without the counters nobody would see when a folder is full.
pub fn state() -> &'static str {
    if !Path::new(PROGRAM).exists() {
        "missing"
    } else if confine::abi().unwrap_or(0) < 3 || !Path::new("/proc/self/io").exists() {
        "kernel"
    } else {
        "ready"
    }
}

/// What a client may ask for. The list is one of what is possible: an option that a later version of rsync
/// brings is refused until somebody has looked at it.
const OPTIONS: &str = "!a !v !hard-links !relative !no-relative !implied-dirs !no-implied-dirs !compress* \
    !checksum !checksum-choice !update !one-file-system !whole-file !ignore-times !size-only !modify-window !existing \
    !ignore-existing !inplace !append* !partial !delay-updates !backup* !suffix !link-dest !copy-dest !timeout !bwlimit \
    !stats !itemize-changes !omit-dir-times !omit-link-times !prune-empty-dirs !files-from !numeric-ids !mkpath";
/// The last two remove files as well: what is the same elsewhere, and what a partial folder had.
const DELETING: &str = "!delete* !max-delete !force !ignore-errors !compare-dest !partial-dir";

/// The settings of rsync for one session: a module for each folder.
pub fn settings(grant: &Grant) -> String {
    // So that nobody trips over them. `***` is for the folder and all that is in it.
    let whole = paths::RESERVED_SCOPE_COMPONENTS.iter().chain(&["#recycle"]).map(|name| format!("/{name}/***"));
    // Files that are being written by others; see `paths::reserved_scope_path`.
    let half = ["part", "copy"].map(|end| format!(".*.{}.{end}", "[0-9a-fA-F]".repeat(32)));
    let hidden = whole.chain(half).chain(["/.shnas.db*".into(), format!(".dav-{}", "?".repeat(22))]);
    let hidden = hidden.collect::<Vec<_>>().join(" ");
    let mut text = format!(
        "use chroot = no
numeric ids = yes
reverse lookup = no
log file = /dev/null
charset = UTF-8
timeout = 600
list = yes
munge symlinks = yes
fake super = yes
exclude = {hidden}
"
    );
    for folder in grant.folders.iter().filter(|folder| plain(&folder.path)) {
        let read_only = if folder.write && folder.room != Some(0) { "no" } else { "yes" };
        // rsync deletes for good. Where deleted files are kept, it deletes nothing.
        let deleting = if folder.name == "home" && !grant.keep_deleted { DELETING } else { "" };
        // To rsync `[global]` is no folder. No other one has a plus sign in its name (`nfs::plain`).
        let mark = if folder.name.eq_ignore_ascii_case("global") { "+" } else { "" };
        text += &format!(
            "[{}{mark}]\npath = {}\nread only = {read_only}\nrefuse options = * {OPTIONS} {deleting}\n",
            folder.name, folder.path
        );
    }
    text
}
/// Whether a path means the same in the settings of rsync, where `%` and spaces have a meaning.
fn plain(path: &str) -> bool {
    path.starts_with('/') && path.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/-_.".contains(&byte))
}

/// Calls the kernel does not answer to rsync. It changes owners, times and marks of files it has opened;
/// by a path, some of these would reach files outside of the folders.
const DENIED: &[i64] = &[
    libc::SYS_truncate,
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
    libc::SYS_symlink,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_mknod,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_chmod,
];

/// Names at the top of a folder that rsync does not get to.
fn closed(name: &OsStr) -> bool {
    name == "#recycle" || nfs_tree::hidden(Path::new(name))
}
fn cage(grant: &Grant, settings: &Path) -> Result<(Ruleset, Filter)> {
    let rules = Ruleset::new()?;
    for folder in &grant.folders {
        // One that is gone, such as one on a disk that is not mounted, is not in the list either.
        let Ok(entries) = std::fs::read_dir(&folder.path) else { continue };
        let _ = rules.allow(Path::new(&folder.path), confine::READ_DIR);
        for entry in entries.flatten().filter(|entry| !closed(&entry.file_name())) {
            let Ok(kind) = entry.file_type() else { continue };
            let rights = if folder.write && kind.is_dir() { READ | CHANGE } else { READ };
            if kind.is_dir() || kind.is_file() {
                let _ = rules.allow_itself(&entry.path(), rights);
            }
        }
    }
    // The program with its libraries. Of all programs, only itself can be started.
    for library in ["/lib", "/usr/lib"] {
        let _ = rules.allow(Path::new(library), READ);
    }
    rules.allow(Path::new(PROGRAM), READ_FILE | confine::EXECUTE)?;
    let loaders =
        std::fs::read_dir("/lib")?.flatten().filter(|file| file.file_name().as_encoded_bytes().starts_with(b"ld-"));
    for loader in loaders {
        rules.allow(&loader.path(), READ_FILE | confine::EXECUTE)?;
    }
    rules.allow(settings, READ_FILE)?;
    rules.allow(Path::new("/dev/null"), READ_FILE | confine::WRITE_FILE)?;
    rules.allow(Path::new("/dev/urandom"), READ_FILE)?;
    Ok((rules, Filter::new(DENIED, &[libc::SYS_fsetxattr, libc::SYS_fremovexattr], true)?))
}

/// How much more may be stored in a folder.
struct Room {
    folder: Folder,
    /// How much this session had written when that was so.
    since: u64,
    /// What was in the folder then, once somebody has looked.
    size: Option<u64>,
    failed: u8,
}
impl Room {
    fn new(folder: Folder, since: u64) -> Self {
        Self { folder, since, size: None, failed: 0 }
    }
    /// Why a session that has written this much must end. Bytes that were written are no proof: they may
    /// have replaced others. When they could fill the folder, it is measured.
    fn over(&mut self, written: u64, measure: impl Fn(&Folder) -> Option<u64>) -> Option<&'static str> {
        const FULL: Option<&str> = Some("This folder is full.");
        if written == 0 {
            return None;
        }
        let more = written.saturating_sub(self.since);
        if let Some(room) = self.folder.room
            && more > if self.size.is_some() { room } else { room / 2 }
        {
            if let Some(now) = measure(&self.folder) {
                // The first look only says where counting begins: nobody knows how much of it was new. The
                // next word from shNAS, which counts every minute, has it.
                let Some(left) = (room + self.size.unwrap_or(now)).checked_sub(now) else { return FULL };
                self.folder.room = Some(left);
                (self.since, self.size, self.failed) = (written, Some(now), 0);
            } else {
                self.failed += 1;
                if self.failed == 3 {
                    return FULL;
                }
            }
        }
        let disk = nix::sys::statvfs::statvfs(Path::new(&self.folder.path)).ok()?;
        let bytes = |blocks| blocks as u64 * disk.fragment_size() as u64;
        (bytes(disk.blocks_available()) < spare(bytes(disk.blocks()))).then_some("The disk is almost full.")
    }
}
fn measure(folder: &Folder) -> Option<u64> {
    let path = Path::new(&folder.path);
    if folder.name == "shared" { files::checked_shared_usage(path) } else { files::checked_quota_usage(path) }.ok()
}

/// A process with all it has started, from the first to the last.
fn family(first: u32) -> Vec<u32> {
    let processes = processes();
    let mut all = vec![first];
    let mut at = 0;
    while let Some(parent) = all.get(at).copied() {
        all.extend(processes.iter().filter(|(_, (_, of))| *of == parent).map(|(number, _)| *number));
        at += 1;
    }
    all
}
/// Bytes for the disk, by those who still run; a parent has those of its ended children. What goes to the
/// client is not among them.
fn written(first: u32) -> u64 {
    let of = |process: u32| {
        let text = std::fs::read_to_string(format!("/proc/{process}/io")).ok()?;
        text.lines().find_map(|line| line.strip_prefix("write_bytes: ")?.parse::<u64>().ok())
    };
    family(first).into_iter().filter_map(of).sum()
}
fn send(to: &[u32], signal: Signal) {
    for process in to {
        let _ = kill(Pid::from_raw(*process as i32), signal);
    }
}
/// Does something while rsync stands still, so that it neither writes on nor renames what is looked at.
fn paused<T>(first: u32, work: impl FnOnce() -> T) -> T {
    let all = family(first);
    send(&all, Signal::SIGSTOP);
    let done = work();
    send(&all, Signal::SIGCONT);
    done
}
/// Tells the client something. It may be one that does not listen, and nothing must wait for that.
fn say(text: String) {
    let (done, told) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = writeln!(std::io::stderr(), "{text}");
        let _ = done.send(());
    });
    let _ = told.recv_timeout(Duration::from_millis(300));
}
/// Ends rsync. At the first signal it removes what is half written.
fn end(first: u32) {
    static ONCE: Mutex<bool> = Mutex::new(false);
    let mut done = ONCE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if first == 0 || std::mem::replace(&mut *done, true) {
        return;
    }
    let all = family(first);
    let there = |process: &u32| {
        let state = std::fs::read_to_string(format!("/proc/{process}/status")).unwrap_or_default();
        state.contains("\nState:") && !state.contains("\nState:\tZ")
    };
    for signal in [Signal::SIGTERM, Signal::SIGKILL] {
        let left = all.iter().copied().filter(there).collect::<Vec<_>>();
        send(&left, signal);
        send(&left, Signal::SIGCONT); // one that stands still hears nothing
        let begin = Instant::now();
        while all.iter().any(there) && begin.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Runs rsync on the input and output of this process: `rsync-worker SETTINGS`. The first line on `CONTROL`
/// says what the person may do; later lines and their end mean the same as for SFTP.
pub fn worker(settings: &Path) -> Result<()> {
    // SAFETY: the supervisor put this descriptor there for us, and nothing else uses it.
    let control = unsafe { UnixStream::from_raw_fd(CONTROL) };
    // SAFETY: a plain call on a descriptor of ours. rsync does not get it.
    unsafe { libc::fcntl(control.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    let mut control = BufReader::new(control);
    let mut line = String::new();
    control.read_line(&mut line)?;
    let grant: Grant = serde_json::from_str(&line).context("no-grant")?;
    nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o007));
    let _ = std::fs::write("/proc/self/oom_score_adj", "500");

    let (rules, filter) = cage(&grant, settings)?;
    let mut command = Command::new(PROGRAM);
    command.args(["--server", "--daemon"]).arg(format!("--config={}", settings.display())).arg(".");
    command.env_clear().current_dir("/");
    // SAFETY: `enforce` is made for the time between fork and exec, and this process has no threads yet.
    unsafe {
        command.pre_exec(move || confine::enforce(Some(&rules), &filter));
    }
    // Said before anything else: rsync itself only calls such a folder read-only, and its client then leaves.
    let full = grant.folders.iter().filter(|folder| folder.write && folder.room == Some(0));
    let full = full.map(|folder| folder.name.as_str()).collect::<Vec<_>>();
    if !full.is_empty() {
        let _ = writeln!(std::io::stderr(), "Full, and only to be read until there is room again: {}", full.join(", "));
    }
    let mut child = command.spawn().context("rsync-not-started")?;
    let first = child.id();

    // Two threads, so that an end is never kept waiting by the measuring of a large folder.
    let (tell, news) = mpsc::channel::<HashMap<String, Option<u64>>>();
    std::thread::spawn(move || {
        for line in control.lines() {
            let Some(line) = line.ok().and_then(|line| serde_json::from_str(&line).ok()) else { break };
            let _ = tell.send(line);
        }
        say("The session was ended by the server.".into());
        end(first);
    });
    std::thread::spawn(move || {
        let mut rooms = grant.folders.into_iter().map(|folder| Room::new(folder, 0)).collect::<Vec<_>>();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let written = written(first);
            for (name, room) in news.try_iter().flatten() {
                for known in rooms.iter_mut().filter(|known| known.folder.name == name) {
                    *known = Room::new(Folder { room, ..known.folder.clone() }, written);
                }
            }
            // Where it works says which folder it was asked for.
            let Ok(place) = std::fs::read_link(format!("/proc/{first}/cwd")) else { continue };
            let Some(room) = rooms.iter_mut().find(|room| place.starts_with(&room.folder.path)) else { continue };
            if let Some(why) = room.over(written, |folder| paused(first, || measure(folder))) {
                say(why.into());
                end(first);
                return;
            }
        }
    });
    let code = child.wait()?.code().unwrap_or(1);
    end(0); // waits for one that is under way
    std::process::exit(code)
}

#[cfg(test)]
#[path = "sftp_rsync_tests.rs"]
mod tests;
