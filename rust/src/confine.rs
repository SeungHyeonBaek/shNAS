//! Takes rights away from a process for good: which folders it reaches (Landlock) and which calls of
//! the kernel it may make (seccomp). `renderer_sandbox.rs` uses it for programs that read documents,
//! `sftp_session.rs` for the process that serves one signed-in person.
//!
//! ABI layout and access bits: Linux UAPI linux/landlock.h and linux/seccomp.h.
//! Policy semantics: https://docs.kernel.org/userspace-api/landlock.html
use anyhow::{Context, Result};
use std::{
    fs::{File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::OpenOptionsExt,
    },
    path::Path,
};

pub const EXECUTE: u64 = 1;
pub const WRITE_FILE: u64 = 1 << 1;
pub const READ_FILE: u64 = 1 << 2;
pub const READ_DIR: u64 = 1 << 3;
pub const REMOVE_DIR: u64 = 1 << 4;
pub const REMOVE_FILE: u64 = 1 << 5;
pub const MAKE_DIR: u64 = 1 << 7;
pub const MAKE_FILE: u64 = 1 << 8;
/// Moving something from one folder into another.
pub const REFER: u64 = 1 << 13;
pub const TRUNCATE: u64 = 1 << 14;
pub const IOCTL_DEV: u64 = 1 << 15;
pub const READ: u64 = READ_FILE | READ_DIR;
/// Everything these versions of Landlock know about files.
fn known(abi: i32) -> u64 {
    match abi {
        ..=1 => (1 << 13) - 1,
        2 => (1 << 14) - 1,
        3 | 4 => (1 << 15) - 1,
        _ => (1 << 16) - 1,
    }
}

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

/// The version of Landlock in this kernel.
pub fn abi() -> io::Result<i32> {
    // SAFETY: with this flag the kernel only returns a number; there is no structure to read.
    let value =
        unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<RulesetAttr>(), 0usize, 1u32) };
    if value < 0 { Err(io::Error::last_os_error()) } else { Ok(value as i32) }
}

/// Folders a process keeps. Everything else on every disk is out of reach once it is enforced.
pub struct Ruleset {
    file: File,
    known: u64,
}
impl Ruleset {
    pub fn new() -> Result<Self> {
        let abi = abi().context("landlock-unavailable")?;
        let known = known(abi);
        // Version 6 also keeps signals and nameless sockets inside.
        let attr =
            RulesetAttr { handled_access_fs: known, handled_access_net: 0, scoped: if abi >= 6 { 3 } else { 0 } };
        // An older kernel accepts the longer structure as long as what it does not know is zero.
        // SAFETY: the structure lives until the call returns and its size is given.
        let fd = unsafe {
            libc::syscall(libc::SYS_landlock_create_ruleset, &attr, std::mem::size_of::<RulesetAttr>(), 0u32)
        };
        if fd < 0 {
            return Err(io::Error::last_os_error()).context("landlock-unavailable");
        }
        // SAFETY: the kernel just made this descriptor for us alone.
        Ok(Self { file: unsafe { File::from_raw_fd(fd as i32) }, known })
    }
    /// Allows `rights` for a file, or for a folder and everything below it.
    pub fn allow(&self, path: &Path, rights: u64) -> Result<()> {
        self.opened(path, rights, 0)
    }
    /// The same, but not for what a link points to.
    pub fn allow_itself(&self, path: &Path, rights: u64) -> Result<()> {
        self.opened(path, rights, libc::O_NOFOLLOW)
    }
    fn opened(&self, path: &Path, mut rights: u64, how: i32) -> Result<()> {
        let file = OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_CLOEXEC | how).open(path)?;
        if !file.metadata()?.is_dir() {
            rights &= EXECUTE | WRITE_FILE | READ_FILE | TRUNCATE | IOCTL_DEV;
        }
        let attr = PathRule { allowed_access: rights & self.known, parent_fd: file.as_raw_fd() };
        // SAFETY: the structure and both descriptors live until the call returns.
        if unsafe { libc::syscall(libc::SYS_landlock_add_rule, self.file.as_raw_fd(), 1u32, &attr, 0u32) } < 0 {
            return Err(io::Error::last_os_error()).context("landlock-rule-failed");
        }
        Ok(())
    }
}

fn instruction(code: u16, k: u32) -> libc::sock_filter {
    libc::sock_filter { code, jt: 0, jf: 0, k }
}
fn jump(k: u32, jt: u8, jf: u8) -> libc::sock_filter {
    libc::sock_filter { code: 0x15, jt, jf, k }
}

/// Calls no confined process needs: other processes, namespaces, new ways into the kernel, and
/// `open_by_handle_at`, which would go around the folders.
const NEVER: &[i64] = &[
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
    libc::SYS_fchown,
    libc::SYS_fchownat,
    libc::SYS_setxattr,
    libc::SYS_lsetxattr,
    libc::SYS_fsetxattr,
    libc::SYS_removexattr,
    libc::SYS_lremovexattr,
    libc::SYS_fremovexattr,
    463, // setxattrat, the same number everywhere
    466, // removexattrat
    469, // file_setattr
    #[cfg(target_arch = "x86_64")]
    libc::SYS_chown,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_lchown,
];

/// Which calls stay possible. `denied` comes on top of `NEVER`, `allowed` is taken out of it. Sockets are refused, but those between
/// processes of this machine are possible with `local_sockets`.
pub struct Filter(Vec<libc::sock_filter>);
impl Filter {
    pub fn new(denied: &[i64], allowed: &[i64], local_sockets: bool) -> Result<Self> {
        #[cfg(target_arch = "x86_64")]
        const ARCH: u32 = 0xc000003e;
        #[cfg(target_arch = "aarch64")]
        const ARCH: u32 = 0xc00000b7;
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        {
            let _ = (denied, allowed, local_sockets);
            anyhow::bail!("seccomp-architecture-unsupported")
        }
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        {
            const LD: u16 = 0x20;
            const RET: u16 = 0x06;
            const DENY: u32 = 0x00050000 | libc::EPERM as u32;
            const ALLOW: u32 = 0x7fff0000;
            let mut filter =
                vec![instruction(LD, 4), jump(ARCH, 1, 0), instruction(RET, 0x80000000), instruction(LD, 0)];
            // Refuse x32 and other non-native syscall tables before matching numbers.
            #[cfg(target_arch = "x86_64")]
            {
                filter.push(libc::sock_filter { code: 0x35, jt: 0, jf: 1, k: 0x40000000 });
                filter.push(instruction(RET, DENY));
            }
            for call in NEVER.iter().filter(|call| !allowed.contains(call)).chain(denied) {
                filter.push(jump(*call as u32, 0, 1));
                filter.push(instruction(RET, DENY));
            }
            for call in [libc::SYS_socket, libc::SYS_socketpair] {
                if local_sockets {
                    filter.push(jump(call as u32, 0, 4));
                    filter.push(instruction(LD, 16));
                    filter.push(jump(libc::AF_UNIX as u32, 1, 0));
                    filter.push(instruction(RET, DENY));
                    filter.push(instruction(RET, ALLOW));
                } else {
                    filter.push(jump(call as u32, 0, 1));
                    filter.push(instruction(RET, DENY));
                }
            }
            filter.push(instruction(RET, ALLOW));
            Ok(Self(filter))
        }
    }
    /// For a program that is handed a file of a user. Many requests of `ioctl` change a file that was
    /// opened only for reading: its flags, its extents, or fs-verity, which locks it for good. Only
    /// what the usual libraries ask of terminals and pipes is left, the rest is "not a terminal".
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    pub fn few_ioctls(mut self) -> Self {
        const LD: u16 = 0x20;
        const RET: u16 = 0x06;
        const ALLOW: u32 = 0x7fff0000;
        const REFUSE: u32 = 0x00050000 | libc::ENOTTY as u32;
        // TCGETS, TCGETS2, TIOCGWINSZ, FIONREAD, FIONBIO, FIOCLEX and FIONCLEX
        const HARMLESS: [u32; 7] = [0x5401, 0x802c542a, 0x5413, 0x541b, 0x5421, 0x5451, 0x5450];
        let count = HARMLESS.len() as u8;
        self.0.pop(); // "everything else is allowed" comes last again
        self.0.push(jump(libc::SYS_ioctl as u32, 0, count + 3));
        // The kernel reads the request as 32 bits, so its upper half means nothing.
        self.0.push(instruction(LD, 24));
        self.0.extend(HARMLESS.iter().enumerate().map(|(at, request)| jump(*request, count - at as u8, 0)));
        self.0.push(instruction(RET, REFUSE));
        self.0.push(instruction(RET, ALLOW));
        self.0.push(instruction(RET, ALLOW));
        self
    }
    /// For a program that needs threads but no other process, and changes times only of files it opened:
    /// Landlock does not look at times, so a path would reach files outside the folders.
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    pub fn alone(mut self) -> Self {
        const LD: u16 = 0x20;
        const ANY_BIT: u16 = 0x45;
        const RET: u16 = 0x06;
        const ALLOW: u32 = 0x7fff0000;
        const FAIL: u32 = 0x00050000;
        let refuse = instruction(RET, FAIL | libc::EPERM as u32);
        self.0.pop(); // "everything else is allowed" comes last again
        self.0.extend([
            jump(libc::SYS_clone as u32, 0, 4),
            instruction(LD, 16),
            libc::sock_filter { code: ANY_BIT, jt: 1, jf: 0, k: libc::CLONE_THREAD as u32 },
            refuse,
            instruction(RET, ALLOW),
            // Its flags are out of reach here. Told that it does not exist, libraries use the other one.
            jump(libc::SYS_clone3 as u32, 0, 1),
            instruction(RET, FAIL | libc::ENOSYS as u32),
            // Limits of this process, not of others with the same user id.
            jump(libc::SYS_prlimit64 as u32, 0, 4),
            instruction(LD, 16),
            jump(0, 1, 0),
            refuse,
            instruction(RET, ALLOW),
            // Both halves of the pointer to the path.
            jump(libc::SYS_utimensat as u32, 0, 6),
            instruction(LD, 24),
            jump(0, 0, 2),
            instruction(LD, 28),
            jump(0, 1, 0),
            refuse,
            instruction(RET, ALLOW),
            instruction(RET, ALLOW),
        ]);
        self
    }
}

/// Confines this process, or the one that is about to be started: it allocates and locks nothing, so
/// it may run between fork and exec. Threads that run already are not confined.
pub fn enforce(rules: Option<&Ruleset>, filter: &Filter) -> io::Result<()> {
    let done = |result: i64| if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) };
    // SAFETY: plain numbers.
    done(unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) }.into())?;
    if let Some(rules) = rules {
        // SAFETY: the descriptor belongs to `rules`, which lives until the call returns.
        done(unsafe { libc::syscall(libc::SYS_landlock_restrict_self, rules.file.as_raw_fd(), 0u32) })?;
    }
    let program = libc::sock_fprog { len: filter.0.len() as u16, filter: filter.0.as_ptr() as *mut libc::sock_filter };
    // SAFETY: the kernel copies the program, which lives until the call returns.
    done(unsafe { libc::prctl(libc::PR_SET_SECCOMP, 2, &program as *const libc::sock_fprog, 0, 0) }.into())
}
