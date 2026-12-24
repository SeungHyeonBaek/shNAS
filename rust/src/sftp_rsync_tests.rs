use super::*;

fn folder(name: &str, path: &str, write: bool, room: Option<u64>) -> Folder {
    Folder { name: name.into(), path: path.into(), write, room }
}
fn grant(keep_deleted: bool) -> Grant {
    let folders = vec![
        folder("home", "/shares/homes/id-1", true, None),
        folder("가족", "/shares/teams/t.1", true, Some(0)),
        folder("shared", "/shares/shared", false, None),
    ];
    Grant { keep_deleted, folders }
}
/// The lines of one module.
fn module<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
    let after = text.lines().skip_while(|line| *line != format!("[{name}]")).skip(1);
    after.take_while(|line| !line.starts_with('[')).collect()
}

#[test]
fn every_folder_is_a_module_with_the_same_rights() {
    let text = settings(&grant(true));
    let head = text.split("\n[").next().unwrap();
    for line in ["use chroot = no", "munge symlinks = yes", "fake super = yes"] {
        assert!(head.lines().any(|one| one == line), "{line}");
    }
    let home = module(&text, "home");
    assert_eq!(home[..2], ["path = /shares/homes/id-1", "read only = no"]);
    assert_eq!(module(&text, "가족")[1], "read only = yes", "a full one takes nothing");
    assert_eq!(module(&text, "shared")[1], "read only = yes");
    assert!(!text.contains("!delete"), "what is deleted would not be kept");
    assert!(!text.contains("!compare-dest") && !text.contains("!partial-dir") && !text.contains("!partial*"));
    let text = settings(&grant(false));
    assert!(module(&text, "home")[2].contains("!delete*"));
    assert!(!module(&text, "가족")[2].contains("!delete"), "what others have is not one person's to delete");
    for name in ["home", "가족", "shared"] {
        assert!(module(&text, name)[2].starts_with("refuse options = * !a "), "all that is not in the list");
    }
}

#[test]
fn what_is_hidden_stays_hidden() {
    let text = settings(&grant(true));
    let line = text.lines().find(|line| line.starts_with("exclude = ")).unwrap();
    for name in paths::RESERVED_SCOPE_COMPONENTS.iter().chain(&["#recycle"]) {
        assert!(line.contains(&format!(" /{name}/***")), "{name}: the name alone would not be enough");
    }
}

#[test]
fn a_path_that_means_something_else_to_rsync_is_left_out() {
    for path in ["/a b", "/%HOME%", "/a\npre-xfer exec = /bin/sh", "homes/x", "/a]", "/#x", ""] {
        let text = settings(&Grant { keep_deleted: true, folders: vec![folder("home", path, true, None)] });
        assert!(!text.contains("[home]"), "{path:?}");
    }
}

#[test]
fn a_team_called_global_is_a_folder_too() {
    let team = folder("Global", "/shares/teams/t", true, None);
    let text = settings(&Grant { keep_deleted: true, folders: vec![team] });
    assert_eq!(module(&text, "Global+")[0], "path = /shares/teams/t");
}

#[test]
fn names_that_are_hidden_are_not_opened() {
    for name in [".versions", ".trash", ".uploads", "#recycle", ".shnas.db-wal", ".zfs"] {
        assert!(closed(OsStr::new(name)), "{name}");
    }
    assert!(!closed(OsStr::new("사진")) && !closed(OsStr::new(".config")));
}

#[test]
fn a_folder_that_is_full_ends_the_session() {
    let place = tempfile::tempdir().unwrap();
    let at = |room| Room::new(folder("home", place.path().to_str().unwrap(), true, room), 0);
    let full = Some("This folder is full.");
    let never = |_: &Folder| -> Option<u64> { panic!("nobody needs to look") };
    let mut room = at(Some(100));
    assert_eq!(room.over(0, never), None);
    assert_ne!(room.over(50, never), full);
    // From here on it is known what is there, and what replaces something else takes no room.
    assert_ne!(room.over(5000, |_| Some(1000)), full);
    assert_ne!(room.over(5100, never), full);
    for written in [5101, 9000, 90000] {
        assert_ne!(room.over(written, |_| Some(1000)), full, "{written}");
    }
    assert_ne!(room.over(90101, |_| Some(1100)), full, "all of it is used");
    assert_ne!(room.over(90102, |_| Some(1100)), full, "and again something is replaced");
    assert_eq!(room.over(90103, |_| Some(1101)), full);
    // Something was deleted meanwhile.
    let mut room = at(Some(100));
    room.over(60, |_| Some(1000));
    room.over(161, |_| Some(900));
    assert_eq!(room.folder.room, Some(200));
    // One look that fails says nothing, but nobody writes without a limit because of it.
    assert_ne!(room.over(1000, |_| None), full);
    assert_ne!(room.over(1001, |_| Some(900)), full);
    let ends = (0..3).map(|more| room.over(2000 + more, |_| None) == full).collect::<Vec<_>>();
    assert_eq!(ends, [false, false, true]);
    assert_ne!(at(None).over(u64::MAX, never), full);
}

#[test]
fn one_that_stands_still_can_be_ended() {
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    let state = || std::fs::read_to_string(format!("/proc/{}/stat", child.id())).unwrap();
    paused(child.id(), || {
        std::thread::sleep(Duration::from_millis(50));
        assert!(state().contains(") T "), "{}", state());
    });
    std::thread::sleep(Duration::from_millis(50));
    assert!(!state().contains(") T "));
    send(&[child.id()], Signal::SIGSTOP);
    send(&[child.id()], Signal::SIGTERM);
    send(&[child.id()], Signal::SIGCONT);
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGTERM));
}

#[test]
fn only_what_goes_to_the_disk_is_counted() {
    let place = tempfile::tempdir().unwrap();
    let script = "sh -c 'head -c 3000000 /dev/zero > file; sync file'; head -c 9000000 /dev/zero | cat > /dev/null; sleep 30 & echo; wait";
    let mut child = Command::new("sh")
        .args(["-c", script])
        .current_dir(place.path())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
    let written = written(child.id());
    assert!(written < 9_000_000, "{written}");
    assert_eq!(family(child.id()).len(), 2, "with what it has started");
    end(child.id());
    assert!(!child.wait().unwrap().success());
}
