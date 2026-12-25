//! Linux confinement for document/media parsers. The converter can read its
//! private input tree and installed runtime files, and write only its work tree.
//! No host path, network destination or policy is accepted from document data.
//! Unsupported kernels fail closed; these guarantees are not inferred from a
//! private cwd, file modes, container names or resource admission estimates.
//! How it is done is in `confine.rs`.
use crate::confine::{self, EXECUTE, Filter, MAKE_DIR, MAKE_FILE, READ, READ_FILE, Ruleset, WRITE_FILE, abi};
use anyhow::{Context, Result, bail};
use std::{
    ffi::OsStr,
    fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

const WORK: u64 = READ
    | WRITE_FILE
    | confine::REMOVE_DIR
    | confine::REMOVE_FILE
    | MAKE_DIR
    | MAKE_FILE
    // Sockets, pipes and links between its own files.
    | (1 << 9)
    | (1 << 10)
    | (1 << 12)
    | confine::REFER
    | confine::TRUNCATE;
const MIN_ABI: i32 = 6; // Includes cross-domain signals and abstract Unix sockets.

pub fn status() -> serde_json::Value {
    let abi = abi().ok();
    serde_json::json!({"required":true,"available":abi.is_some_and(|v|v>=MIN_ABI),"landlock_abi":abi,"minimum_abi":MIN_ABI,
        "input":"read-only-private-tree","writes":"private-work-tree","network":"denied","scope":"converter-descendants"})
}

/// Set mode at creation: tempfile's default directory mode follows umask and
/// can be group/world readable. Confinement requires a private input directory.
pub fn private_workspace() -> Result<tempfile::TempDir> {
    Ok(tempfile::Builder::new().prefix("shnas-render-").permissions(fs::Permissions::from_mode(0o700)).tempdir()?)
}

pub struct Policy {
    rules: Ruleset,
    filter: Filter,
}

fn rule(rules: &Ruleset, path: &Path, rights: u64, optional: bool) -> Result<()> {
    if optional && fs::metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
        return Ok(());
    }
    rules.allow(path, rights).context("render-sandbox-rule-failed")
}
fn private_directory(path: &Path) -> Result<()> {
    if !path.is_absolute() || path == Path::new("/") || fs::canonicalize(path)? != path {
        bail!("render-sandbox-workspace-invalid")
    }
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() || metadata.uid() != unsafe { libc::geteuid() } {
        bail!("render-sandbox-workspace-invalid")
    }
    Ok(())
}
fn executable(program: &OsStr) -> Result<PathBuf> {
    let input = Path::new(program);
    if input.components().count() > 1 {
        if !input.is_absolute() {
            bail!("render-sandbox-program-invalid")
        }
        return fs::canonicalize(input).context("render-sandbox-program-missing");
    }
    for directory in crate::render_process::TOOL_PATH.split(':') {
        let candidate = Path::new(directory).join(program);
        if fs::metadata(&candidate).ok().is_some_and(|m| m.is_file() && m.mode() & 0o111 != 0) {
            return fs::canonicalize(candidate).context("render-sandbox-program-invalid");
        }
    }
    bail!("render-sandbox-program-missing")
}

/// Refuses on a kernel that cannot confine a converter, before anything is copied for it.
pub fn require() -> Result<()> {
    if abi().unwrap_or(0) < MIN_ABI {
        bail!("render-sandbox-unavailable")
    }
    Ok(())
}

pub fn prepare(program: &OsStr, workspace: &Path, input_tree: &Path) -> Result<Policy> {
    require()?;
    private_directory(workspace)?;
    private_directory(input_tree)?;
    if workspace.parent() != Some(input_tree) || fs::symlink_metadata(input_tree)?.mode() & 0o077 != 0 {
        bail!("render-sandbox-workspace-invalid")
    }
    let ruleset = Ruleset::new().context("render-sandbox-unavailable")?;
    // These are installed runtime trees, not user folders or the NAS data root.
    for path in ["/usr", "/bin", "/sbin", "/lib", "/lib64"] {
        rule(&ruleset, Path::new(path), READ | EXECUTE, true)?;
    }
    for path in [
        "/etc/fonts",
        "/etc/ld.so.cache",
        "/etc/localtime",
        "/etc/ImageMagick-6",
        "/etc/ImageMagick-7",
        "/etc/libreoffice",
        "/etc/ghostscript",
        "/var/cache/fontconfig",
    ] {
        rule(&ruleset, Path::new(path), READ, true)?;
    }
    for path in ["/dev/urandom", "/dev/random", "/dev/zero"] {
        rule(&ruleset, Path::new(path), READ_FILE, true)?;
    }
    rule(&ruleset, Path::new("/dev/null"), READ_FILE | WRITE_FILE, true)?;
    rule(&ruleset, input_tree, READ, false)?;
    rule(&ruleset, workspace, WORK, false)?;
    rule(&ruleset, &executable(program)?, READ_FILE | EXECUTE, false)?;
    Ok(Policy {
        rules: ruleset,
        filter: Filter::new(METADATA, &[], true).context("render-sandbox-architecture-unsupported")?.few_ioctls(),
    })
}

/// A converter has no business with the modes and times of files.
const METADATA: &[i64] = &[
    libc::SYS_fchmod,
    libc::SYS_fchmodat,
    libc::SYS_utimensat,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_chmod,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_utime,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_utimes,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_futimesat,
    // fchmodat2 has the same number everywhere.
    452,
];

impl Policy {
    /// Pre-exec only: no allocation, locks, path lookup or formatting after fork.
    /// All other descriptors become close-on-exec before the parser starts.
    ///
    /// # Safety
    /// Only between fork and exec, where no other thread uses the descriptors.
    pub unsafe fn enforce(&self) -> io::Result<()> {
        // SAFETY: marks descriptors, which the caller promises nobody else uses.
        if unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 4u32) } < 0 {
            return Err(io::Error::last_os_error());
        }
        confine::enforce(Some(&self.rules), &self.filter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unsupported_kernel_is_an_explicit_unavailable_state() {
        let status = status();
        assert_eq!(status["available"], abi().is_ok_and(|v| v >= MIN_ABI));
        if abi().unwrap_or(0) < MIN_ABI {
            let dir = tempfile::tempdir().unwrap();
            let work = dir.path().join("work");
            fs::create_dir(&work).unwrap();
            assert!(
                prepare(OsStr::new("sh"), &work, dir.path())
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("render-sandbox-unavailable")
            );
        }
    }
    #[test]
    fn an_open_file_of_a_user_cannot_be_changed_by_ioctl_or_newer_calls() {
        let directory = tempfile::tempdir().unwrap();
        let film = directory.path().join("film.mkv");
        fs::write(&film, b"a film").unwrap();
        let file = fs::File::open(&film).unwrap();
        // The filter counts for this thread only.
        std::thread::spawn(move || {
            use std::os::fd::AsRawFd;
            let fd = file.as_raw_fd();
            let (pipe, _writer) = std::io::pipe().unwrap();
            let mut number = 1i32;
            let mut request = |fd: i32, what: u64| {
                // SAFETY: every request below reads or writes at most this number or fails before.
                let result = unsafe { libc::syscall(libc::SYS_ioctl, fd, what, &mut number) };
                if result == 0 { 0 } else { io::Error::last_os_error().raw_os_error().unwrap() }
            };
            assert_eq!(request(pipe.as_raw_fd(), 0x5452), 0, "FIOASYNC works before");
            confine::enforce(None, &Filter::new(METADATA, &[], true).unwrap().few_ioctls()).unwrap();
            // FIOASYNC, FS_IOC_SETFLAGS, FS_IOC_FSSETXATTR, FS_IOC_ENABLE_VERITY, BTRFS_IOC_DEFRAG, FICLONE
            for what in [0x5452, 0x40086602, 0x401c5820, 0x40806685, 0x50009402, 0x40049409] {
                assert_eq!(request(pipe.as_raw_fd(), what), libc::ENOTTY, "{what:x}");
                assert_eq!(request(fd, what), libc::ENOTTY, "{what:x}");
                assert_eq!(request(fd, what | 1 << 40), libc::ENOTTY, "{what:x} with an upper half");
            }
            assert_eq!(request(pipe.as_raw_fd(), 0x541b), 0, "FIONREAD still works");
            assert_eq!(request(pipe.as_raw_fd(), 0x5421), 0, "FIONBIO still works");
            for call in [463, 466, 469, libc::SYS_fchmod, libc::SYS_fsetxattr] {
                // SAFETY: refused before the kernel looks at an argument.
                assert_eq!(unsafe { libc::syscall(call, fd, 0, 0, 0, 0, 0) }, -1);
                assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EPERM), "{call}");
            }
        })
        .join()
        .unwrap();
        assert_eq!(fs::read(&film).unwrap(), b"a film");
    }
    #[test]
    #[ignore = "requires Linux Landlock ABI 6; mandatory in the native renderer gate"]
    fn kernel_blocks_input_mutation_other_files_network_and_process_group_escape() {
        use std::os::unix::process::CommandExt;
        let dir = private_workspace().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let work = root.join("work");
        fs::create_dir(&work).unwrap();
        let input = root.join("input.txt");
        fs::write(&input, b"clean input").unwrap();
        let other = tempfile::tempdir().unwrap();
        let private = other.path().join("private.txt");
        fs::write(&private, b"private secret").unwrap();
        let film = other.path().join("film.mkv");
        fs::write(&film, b"a film").unwrap();
        let film_before = fs::metadata(&film).unwrap();
        let script = r#"import os,sys,socket,errno,fcntl
inp,private=sys.argv[1:]
assert open(inp).read()=='clean input'
def denied(action):
 try: action()
 except OSError as e: assert e.errno in (errno.EPERM,errno.EACCES,errno.EXDEV,errno.ENOTTY),e
 else: raise AssertionError('sandbox allowed forbidden action')
denied(lambda:open(private).read())
denied(lambda:open(inp,'w'))
denied(lambda:os.truncate(inp,0))
denied(lambda:os.chmod(private,0o777))
denied(lambda:socket.socket(socket.AF_INET,socket.SOCK_STREAM))
denied(lambda:socket.socket(socket.AF_INET6,socket.SOCK_DGRAM))
denied(lambda:os.setsid())
denied(lambda:os.setpgid(0,0))
assert os.read(0,6)==b'a film'
denied(lambda:os.open('/proc/self/fd/0',os.O_WRONLY))
denied(lambda:os.open('/proc/self/fd/0',os.O_RDWR))
denied(lambda:os.link('/proc/self/fd/0','mine',follow_symlinks=True))
denied(lambda:os.chmod(0,0o777))
denied(lambda:os.utime(0,(1,1)))
denied(lambda:os.setxattr(0,'user.x',b'1'))
denied(lambda:fcntl.ioctl(0,0x40086602,b'\0'*8))
denied(lambda:fcntl.ioctl(0,0x40806685,b'\1\0\0\0\1\0\0\0\0\x10\0\0'+b'\0'*116))
open('output.txt','w').write('rendered')
print('confined')"#;
        let policy = prepare(OsStr::new("python3"), &work, &root).unwrap();
        let mut command = std::process::Command::new("python3");
        command
            .current_dir(&work)
            .env_clear()
            .env("PATH", crate::render_process::TOOL_PATH)
            .args(["-I", "-c", script])
            .arg(&input)
            .arg(&private)
            .stdin(fs::File::open(&film).unwrap());
        unsafe {
            command.pre_exec(move || policy.enforce());
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(fs::read(&input).unwrap(), b"clean input");
        assert_eq!(fs::read(&private).unwrap(), b"private secret");
        let film_after = fs::metadata(&film).unwrap();
        assert_eq!(fs::read(&film).unwrap(), b"a film");
        assert_eq!(
            (film_after.ctime(), film_after.ctime_nsec(), film_after.mode(), film_after.nlink()),
            (film_before.ctime(), film_before.ctime_nsec(), film_before.mode(), 1)
        );
        assert_eq!(fs::read(work.join("output.txt")).unwrap(), b"rendered");
    }
}
