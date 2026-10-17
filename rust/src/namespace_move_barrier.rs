//! Probe the actual source using an unnamed disposable inode. Both a write
//! descriptor and an already writable MAP_SHARED page predate the read-only
//! transition. No user file is modified, named, or deleted by this probe.

use super::*;
use std::{
    ffi::CString,
    io::Write,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::FileExt,
    },
};

pub(super) struct WriterProbe {
    file: File,
    mapping: *mut libc::c_void,
    len: usize,
}
impl Drop for WriterProbe {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.mapping, self.len) };
    }
}
impl WriterProbe {
    pub(super) fn new(path: &Path) -> Result<Self> {
        let root = native::checked_directory(path)?;
        if root.metadata()?.uid() != 0 {
            bail!("namespace-move-source-root-owner-required");
        }
        let dot = CString::new(".")?;
        let fd = unsafe {
            libc::openat(
                root.as_raw_fd(),
                dot.as_ptr(),
                libc::O_TMPFILE | libc::O_RDWR | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error())
                .context("namespace-move-unnamed-writer-probe-unavailable");
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        let len = 4096usize;
        file.write_all(&vec![0x21; len])?;
        file.sync_all()?;
        let mapping = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if mapping == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error())
                .context("namespace-move-mapped-writer-probe-unavailable");
        }
        // Establish a writable PTE before the property transition. Testing
        // only a mapping's first fault after the transition would miss this.
        unsafe { std::ptr::write_volatile(mapping.cast::<u8>(), 0x21) };
        Ok(Self { file, mapping, len })
    }
    pub(super) fn verify_denial(&self) -> Result<Value> {
        let byte = [0x22u8];
        let written = unsafe { libc::pwrite(self.file.as_raw_fd(), byte.as_ptr().cast(), 1, 0) };
        let denied =
            written < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EROFS);
        if !denied {
            bail!("namespace-move-existing-fd-write-not-denied");
        }
        // A denied mapped write can deliver SIGBUS. Keep that signal within a
        // disposable child rather than installing a process-wide handler in a
        // multithreaded server. The child only calls async-signal-safe libc.
        let parent = unsafe { libc::getpid() };
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(std::io::Error::last_os_error())
                .context("namespace-move-writer-probe-fork-failed");
        }
        if pid == 0 {
            unsafe {
                let limit = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                libc::setrlimit(libc::RLIMIT_CORE, &limit);
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                if libc::getppid() != parent {
                    libc::_exit(34);
                }
                libc::signal(libc::SIGBUS, libc::SIG_DFL);
                libc::signal(libc::SIGSEGV, libc::SIG_DFL);
                std::ptr::write_volatile(self.mapping.cast::<u8>(), 0x23);
                libc::_exit(33);
            }
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut status = 0;
        loop {
            let result = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
            if result == pid {
                break;
            }
            if result < 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                    libc::waitpid(pid, &mut status, 0);
                }
                return Err(error.into());
            }
            if Instant::now() >= deadline {
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                    libc::waitpid(pid, &mut status, 0);
                }
                bail!("namespace-move-mapped-writer-probe-timeout");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if !libc::WIFSIGNALED(status) || libc::WTERMSIG(status) != libc::SIGBUS {
            bail!("namespace-move-existing-mmap-write-not-denied");
        }
        let mut observed = [0u8; 1];
        self.file.read_exact_at(&mut observed, 0)?;
        if observed != [0x21] {
            bail!("namespace-move-writer-probe-content-changed");
        }
        Ok(
            json!({"v":1,"existing_fd_denied":true,"existing_dirty_shared_mapping_denied":true,"source_root_owned_by_root":true,"unnamed_inode":true,"kernel_release":kernel_release()?,"checked":auth::now()}),
        )
    }
}
pub(super) fn kernel_release() -> Result<String> {
    let raw = fs::read_to_string("/proc/sys/kernel/osrelease")?;
    if raw.len() > 256 {
        bail!("namespace-move-kernel-observation-invalid");
    }
    Ok(raw.trim().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn writable_filesystem_cannot_be_mistaken_for_a_kernel_write_barrier() {
        let directory = tempfile::tempdir().unwrap();
        if unsafe { libc::geteuid() } != 0 {
            assert_eq!(
                WriterProbe::new(directory.path())
                    .err()
                    .unwrap()
                    .to_string(),
                "namespace-move-source-root-owner-required"
            );
            return;
        }
        let probe = WriterProbe::new(directory.path()).unwrap();
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
        assert_eq!(
            probe.verify_denial().unwrap_err().to_string(),
            "namespace-move-existing-fd-write-not-denied"
        );
        drop(probe);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
    }
}
