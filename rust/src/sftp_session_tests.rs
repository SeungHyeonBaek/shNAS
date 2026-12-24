use super::*;
use nix::{
    errno::Errno,
    fcntl::AT_FDCWD,
    sys::{
        stat::{UtimensatFlags, futimens, utimensat},
        time::TimeSpec,
    },
};

/// Rights are taken from one thread only, so the other tests keep theirs.
fn confined<T: Send + 'static>(run: impl FnOnce() -> T + Send + 'static) -> T {
    let run = move || {
        confine::enforce(None, &Filter::new(DENIED, &[], false).unwrap().alone()).unwrap();
        run()
    };
    std::thread::spawn(run).join().unwrap()
}

#[test]
fn a_worker_has_threads_but_no_other_process() {
    assert_eq!(confined(|| std::thread::spawn(|| 7).join().unwrap()), 7);
    assert!(confined(|| std::process::Command::new("/bin/true").spawn().is_err()));
    // SAFETY: only the number of the call and plain values. A child, if there were one, ends at once.
    let copied = confined(|| unsafe {
        let child = libc::syscall(libc::SYS_clone, libc::SIGCHLD, 0, 0, 0, 0);
        if child == 0 {
            libc::_exit(0)
        }
        (child, Errno::last())
    });
    assert_eq!(copied, (-1, Errno::EPERM));
}

#[test]
fn files_are_changed_only_once_they_are_open() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("file");
    std::fs::write(&path, "content").unwrap();
    let kept = path.clone();
    confined(move || {
        let (time, name) = (TimeSpec::new(5, 0), std::ffi::CString::new(path.to_str().unwrap()).unwrap());
        let by_path = utimensat(AT_FDCWD, &path, &time, &time, UtimensatFlags::NoFollowSymlink);
        assert_eq!(by_path, Err(Errno::EPERM));
        // SAFETY: the name ends with a zero byte and lives until the calls return.
        unsafe {
            assert_eq!(libc::truncate(name.as_ptr(), 0), -1);
            assert_eq!(libc::syscall(452, libc::AT_FDCWD, name.as_ptr(), 0, 0), -1);
        }
        let file = File::options().write(true).open(&path).unwrap();
        futimens(&file, &time, &time).unwrap();
        file.set_len(3).unwrap();
    });
    let found = std::fs::metadata(&kept).unwrap();
    assert_eq!(found.len(), 3);
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&found.permissions()) & 0o400, 0o400);
}

#[test]
fn whatever_is_passed_along_is_closed_again() {
    let open = || std::fs::read_dir("/proc/self/fd").unwrap().filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok());
    let file = tempfile::NamedTempFile::new().unwrap();
    let copies = || open().filter(|to| to == file.path()).count();
    assert_eq!(copies(), 1);
    for count in [1usize, 3, 5, 200] {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let fds = vec![file.as_file().as_raw_fd(); count];
        let sent = [ControlMessage::ScmRights(&fds)];
        sendmsg::<()>(ours.as_raw_fd(), &[IoSlice::new(b"x\n")], &sent, MsgFlags::empty(), None).unwrap();
        let taken = take_over(&theirs);
        assert_eq!(taken.is_ok(), count == 3);
        drop(taken);
        assert_eq!(copies(), 1, "{count}");
    }
}
