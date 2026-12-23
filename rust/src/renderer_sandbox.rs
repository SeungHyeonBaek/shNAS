//! Linux confinement for document/media parsers. The converter can read its
//! private input tree and installed runtime files, and write only its work tree.
//! No host path, network destination or policy is accepted from document data.
//! Unsupported kernels fail closed; these guarantees are not inferred from a
//! private cwd, file modes, container names or resource admission estimates.
//!
//! ABI layout/access bits: Linux UAPI linux/landlock.h and linux/seccomp.h.
//! Policy semantics: https://docs.kernel.org/userspace-api/landlock.html
use anyhow::{Context, Result, bail};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

const EXECUTE: u64 = 1;
const WRITE_FILE: u64 = 1 << 1;
const READ_FILE: u64 = 1 << 2;
const READ_DIR: u64 = 1 << 3;
const REFER: u64 = 1 << 13;
const TRUNCATE: u64 = 1 << 14;
const IOCTL_DEV: u64 = 1 << 15;
const READ: u64 = READ_FILE | READ_DIR;
const WORK: u64 =
    READ | WRITE_FILE | (1 << 4) | (1 << 5) | (1 << 7) | (1 << 8) | (1 << 9) | (1 << 10) | (1 << 12) | REFER | TRUNCATE;
const HANDLED: u64 = (1 << 16) - 1;
const MIN_ABI: i32 = 6; // Includes cross-domain signals and abstract Unix sockets.

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
    scoped: u64,
}
#[repr(C, packed)]
struct PathRule {
    allowed_access: u64,
    parent_fd: i32,
}

pub fn abi() -> io::Result<i32> {
    let value =
        unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<RulesetAttr>(), 0usize, 1u32) };
    if value < 0 { Err(io::Error::last_os_error()) } else { Ok(value as i32) }
}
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
    ruleset: File,
    filter: Vec<libc::sock_filter>,
}

fn rule(ruleset: &File, path: &Path, mut rights: u64, optional: bool) -> Result<()> {
    let file = match OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_CLOEXEC).open(path) {
        Ok(value) => value,
        Err(error) if optional && error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if !file.metadata()?.is_dir() {
        rights &= EXECUTE | WRITE_FILE | READ_FILE | TRUNCATE | IOCTL_DEV;
    }
    let attr = PathRule { allowed_access: rights, parent_fd: file.as_raw_fd() };
    if unsafe { libc::syscall(libc::SYS_landlock_add_rule, ruleset.as_raw_fd(), 1u32, &attr, 0u32) } < 0 {
        return Err(io::Error::last_os_error()).context("render-sandbox-rule-failed");
    }
    Ok(())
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

pub fn prepare(program: &OsStr, workspace: &Path, input_tree: &Path) -> Result<Policy> {
    if abi().unwrap_or(0) < MIN_ABI {
        bail!("render-sandbox-unavailable")
    }
    private_directory(workspace)?;
    private_directory(input_tree)?;
    if workspace.parent() != Some(input_tree) || fs::symlink_metadata(input_tree)?.mode() & 0o077 != 0 {
        bail!("render-sandbox-workspace-invalid")
    }
    let attr = RulesetAttr { handled_access_fs: HANDLED, handled_access_net: 0, scoped: 3 };
    let fd =
        unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &attr, std::mem::size_of::<RulesetAttr>(), 0u32) };
    if fd < 0 {
        return Err(io::Error::last_os_error()).context("render-sandbox-unavailable");
    }
    let ruleset = unsafe { File::from_raw_fd(fd as i32) };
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
    Ok(Policy { ruleset, filter: network_and_metadata_filter()? })
}

fn instruction(code: u16, k: u32) -> libc::sock_filter {
    libc::sock_filter { code, jt: 0, jf: 0, k }
}
fn jump(k: u32, jt: u8, jf: u8) -> libc::sock_filter {
    libc::sock_filter { code: 0x15, jt, jf, k }
}
fn network_and_metadata_filter() -> Result<Vec<libc::sock_filter>> {
    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xc000003e;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xc00000b7;
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        bail!("render-sandbox-architecture-unsupported")
    }
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    {
        const LD: u16 = 0x20;
        const RET: u16 = 0x06;
        const DENY: u32 = 0x00050000 | libc::EPERM as u32;
        const ALLOW: u32 = 0x7fff0000;
        let mut filter = vec![instruction(LD, 4), jump(ARCH, 1, 0), instruction(RET, 0x80000000), instruction(LD, 0)];
        // Refuse x32 and other non-native syscall tables before matching numbers.
        #[cfg(target_arch = "x86_64")]
        {
            filter.push(libc::sock_filter { code: 0x35, jt: 0, jf: 1, k: 0x40000000 });
            filter.push(instruction(RET, DENY));
        }
        let mut denied = vec![
            libc::SYS_connect,
            libc::SYS_bind,
            libc::SYS_listen,
            libc::SYS_accept,
            libc::SYS_accept4,
            libc::SYS_ptrace,
            libc::SYS_process_vm_readv,
            libc::SYS_process_vm_writev,
            libc::SYS_bpf,
            libc::SYS_userfaultfd,
            libc::SYS_mount,
            libc::SYS_umount2,
            libc::SYS_pivot_root,
            libc::SYS_chroot,
            libc::SYS_unshare,
            libc::SYS_setns,
            libc::SYS_setsid,
            libc::SYS_setpgid,
            libc::SYS_open_by_handle_at,
            libc::SYS_io_uring_setup,
            libc::SYS_io_uring_enter,
            libc::SYS_io_uring_register,
            libc::SYS_fchmod,
            libc::SYS_fchmodat,
            libc::SYS_fchown,
            libc::SYS_fchownat,
            libc::SYS_utimensat,
            libc::SYS_setxattr,
            libc::SYS_lsetxattr,
            libc::SYS_fsetxattr,
            libc::SYS_removexattr,
            libc::SYS_lremovexattr,
            libc::SYS_fremovexattr,
        ];
        #[cfg(target_arch = "x86_64")]
        {
            denied.extend([
                libc::SYS_chmod,
                libc::SYS_chown,
                libc::SYS_lchown,
                libc::SYS_utime,
                libc::SYS_utimes,
                libc::SYS_futimesat,
            ]);
        }
        // fchmodat2 has the same number in both supported native syscall tables.
        denied.push(452);
        for syscall in denied {
            filter.push(jump(syscall as u32, 0, 1));
            filter.push(instruction(RET, DENY));
        }
        for syscall in [libc::SYS_socket, libc::SYS_socketpair] {
            filter.push(jump(syscall as u32, 0, 4));
            filter.push(instruction(LD, 16));
            filter.push(jump(libc::AF_UNIX as u32, 1, 0));
            filter.push(instruction(RET, DENY));
            filter.push(instruction(RET, ALLOW));
        }
        filter.push(instruction(RET, ALLOW));
        Ok(filter)
    }
}

impl Policy {
    /// Pre-exec only: no allocation, locks, path lookup or formatting after fork.
    /// All other descriptors become close-on-exec before the parser starts.
    pub unsafe fn enforce(&self) -> io::Result<()> {
        if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if unsafe { libc::syscall(libc::SYS_landlock_restrict_self, self.ruleset.as_raw_fd(), 0u32) } < 0 {
            return Err(io::Error::last_os_error());
        }
        if unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 4u32) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let program =
            libc::sock_fprog { len: self.filter.len() as u16, filter: self.filter.as_ptr() as *mut libc::sock_filter };
        if unsafe { libc::prctl(libc::PR_SET_SECCOMP, 2, &program as *const libc::sock_fprog, 0, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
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
        let script = r#"import os,sys,socket,errno
inp,private=sys.argv[1:]
assert open(inp).read()=='clean input'
def denied(action):
 try: action()
 except OSError as e: assert e.errno in (errno.EPERM,errno.EACCES,errno.EXDEV),e
 else: raise AssertionError('sandbox allowed forbidden action')
denied(lambda:open(private).read())
denied(lambda:open(inp,'w'))
denied(lambda:os.truncate(inp,0))
denied(lambda:os.chmod(private,0o777))
denied(lambda:socket.socket(socket.AF_INET,socket.SOCK_STREAM))
denied(lambda:socket.socket(socket.AF_INET6,socket.SOCK_DGRAM))
denied(lambda:os.setsid())
denied(lambda:os.setpgid(0,0))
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
            .arg(&private);
        unsafe {
            command.pre_exec(move || policy.enforce());
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(fs::read(&input).unwrap(), b"clean input");
        assert_eq!(fs::read(&private).unwrap(), b"private secret");
        assert_eq!(fs::read(work.join("output.txt")).unwrap(), b"rendered");
    }
}
