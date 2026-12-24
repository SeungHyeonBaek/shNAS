use super::*;
use std::{
    fs,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
};

struct Client {
    session: Session,
    _root: tempfile::TempDir,
    root: PathBuf,
}
type Told = Result<Vec<u8>, (u32, String)>;
fn text(value: impl AsRef<[u8]>) -> Vec<u8> {
    let value = value.as_ref();
    [&(value.len() as u32).to_be_bytes(), value].concat()
}
const PLAIN: [u8; 4] = [0; 4];
impl Client {
    /// `home` and `team` can be written, `shared` can only be read.
    fn new(keep_deleted: bool, room: u64) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let shares = [("home", true), ("shared", false), ("team", true)].map(|(name, write)| {
            fs::create_dir(root.join(name)).unwrap();
            Share {
                name: name.into(),
                tree: Tree::open(&root.join(name)).unwrap(),
                write,
                room: Arc::new(AtomicU64::new(if name == "home" { room } else { NO_LIMIT })),
                keep_deleted: keep_deleted || name != "home",
            }
        });
        let mut session = Session::new(shares.into());
        session.written = 0; // the disk of the test machine may be as full as it likes
        Self { session, _root: temp, root }
    }
    /// The body of the answer without its number, or the error.
    fn ask(&mut self, kind: u8, body: &[u8]) -> Told {
        let packet = [&(body.len() as u32 + 5).to_be_bytes()[..], &[kind], &7u32.to_be_bytes(), body].concat();
        let greeting = [&5u32.to_be_bytes()[..], &[1], &6u32.to_be_bytes()].concat();
        let mut answer = Vec::new();
        self.session.serve(&[greeting, packet].concat()[..], &mut answer).unwrap();
        let hello = super::greeting();
        assert!(answer.starts_with(&hello));
        let answer = &answer[hello.len()..];
        assert_eq!(u32::from_be_bytes(answer[..4].try_into().unwrap()) as usize, answer.len() - 4);
        assert_eq!(answer[5..9], 7u32.to_be_bytes());
        if answer[4] != 101 {
            return Ok(answer[9..].to_vec());
        }
        let mut rest = Request(&answer[9..]);
        let code = rest.number().ok().unwrap();
        let told = String::from_utf8(rest.text().ok().unwrap().to_vec()).unwrap();
        if code == code::OK { Ok(Vec::new()) } else { Err((code, told)) }
    }
    fn code(&mut self, kind: u8, body: &[u8]) -> u32 {
        self.ask(kind, body).map_or_else(|error| error.0, |_| 0)
    }
    fn open(&mut self, path: &str, flags: u32) -> Told {
        let handle = self.ask(3, &[&text(path)[..], &flags.to_be_bytes(), &PLAIN].concat())?;
        assert_eq!(handle.len(), 8);
        Ok(handle)
    }
    fn write(&mut self, handle: &[u8], offset: u64, data: &[u8]) -> Told {
        self.ask(6, &[handle, &offset.to_be_bytes(), &text(data)].concat())
    }
    fn put(&mut self, path: &str, data: &[u8]) -> Told {
        let handle = self.open(path, flag::WRITE | flag::CREATE | flag::EMPTY)?;
        let done = self.write(&handle, 0, data);
        self.ask(4, &handle).unwrap();
        done
    }
    fn read(&mut self, handle: &[u8], offset: u64, length: u32) -> Told {
        let data = self.ask(5, &[handle, &offset.to_be_bytes(), &length.to_be_bytes()].concat())?;
        assert_eq!(data[..4], (data.len() as u32 - 4).to_be_bytes());
        Ok(data[4..].to_vec())
    }
    fn list(&mut self, path: &str) -> Result<Vec<String>, (u32, String)> {
        let handle = self.ask(11, &text(path))?;
        let mut names = Vec::new();
        loop {
            match self.ask(12, &handle) {
                Err((code::END, _)) => break,
                Err(error) => return Err(error),
                Ok(page) => {
                    let mut page = Request(&page);
                    let count = page.number().ok().unwrap();
                    assert!(count > 0, "some clients take an empty page for the end");
                    for _ in 0..count {
                        let name = String::from_utf8(page.text().ok().unwrap().to_vec()).unwrap();
                        let line = String::from_utf8(page.text().ok().unwrap().to_vec()).unwrap();
                        assert!(line.ends_with(&name) && line.split_whitespace().count() >= 9, "{line}");
                        page.take(4 + 8 + 8 + 4 + 8).ok().unwrap();
                        names.push(name);
                    }
                }
            }
        }
        self.ask(4, &handle).unwrap();
        names.sort();
        Ok(names)
    }
    fn real(&mut self, path: &str) -> String {
        let answer = self.ask(16, &text(path)).unwrap();
        String::from_utf8(Request(&answer[4..]).text().ok().unwrap().to_vec()).unwrap()
    }
    /// Size and mode.
    fn stat(&mut self, path: &str) -> Result<(u64, u32), (u32, String)> {
        let answer = self.ask(17, &text(path))?;
        let mut answer = Request(&answer[4..]);
        let size = answer.long().ok().unwrap();
        answer.take(8).ok().unwrap();
        Ok((size, answer.number().ok().unwrap()))
    }
    fn rename(&mut self, from: &str, to: &str) -> u32 {
        self.code(18, &[text(from), text(to)].concat())
    }
    fn extended(&mut self, name: &str, body: &[u8]) -> Told {
        self.ask(200, &[&text(format!("{name}@openssh.com"))[..], body].concat())
    }
}

#[test]
fn files_come_back_as_they_went() {
    let mut client = Client::new(true, NO_LIMIT);
    let data = (0..700_000u32).flat_map(u32::to_le_bytes).collect::<Vec<_>>();
    let handle = client.open("photos.bin", flag::WRITE | flag::CREATE | flag::EMPTY).unwrap();
    for (index, piece) in data.chunks(PIECE).enumerate() {
        client.write(&handle, (index * PIECE) as u64, piece).unwrap();
    }
    assert_eq!(client.read(&handle, 0, 10).unwrap_err().0, code::DENIED, "opened only to write");
    assert_eq!(client.extended("fsync", &handle), Ok(vec![]));
    assert_eq!(client.code(4, &handle), 0);
    assert_eq!(client.code(4, &handle), code::FAILED, "closed already");
    assert_eq!(fs::read(client.root.join("home/photos.bin")).unwrap(), data);
    assert_eq!(client.stat("/home/photos.bin").unwrap(), (data.len() as u64, 0o100660));
    let handle = client.open("/home/photos.bin", flag::READ).unwrap();
    let mut back = Vec::new();
    while let Ok(piece) = client.read(&handle, back.len() as u64, u32::MAX) {
        back.extend(piece);
    }
    assert!(back == data);
    assert_eq!(client.read(&handle, u64::MAX, 10).unwrap_err().0, code::END);
    assert_eq!(client.write(&handle, 0, b"x").unwrap_err().0, code::DENIED);
    // Going on with a transfer that was cut off, and adding at the end wherever the client says.
    let handle = client.open("photos.bin", flag::WRITE).unwrap();
    client.write(&handle, data.len() as u64, b"more").unwrap();
    let handle = client.open("photos.bin", flag::WRITE | flag::APPEND).unwrap();
    client.write(&handle, 0, b"!").unwrap();
    assert!(fs::read(client.root.join("home/photos.bin")).unwrap() == [&data[..], b"more!"].concat());
    assert!(client.open("photos.bin", flag::WRITE | flag::CREATE | flag::NEW).is_err());
    assert_eq!(client.open("nothing.bin", flag::WRITE).unwrap_err().0, code::MISSING);
}

#[test]
fn a_path_leads_nowhere_else() {
    let mut client = Client::new(true, NO_LIMIT);
    let secret = tempfile::tempdir().unwrap();
    fs::write(secret.path().join("secret"), "x").unwrap();
    let home = client.root.join("home");
    std::os::unix::fs::symlink(secret.path(), home.join("out")).unwrap();
    std::os::unix::fs::symlink(secret.path().join("secret"), home.join("link")).unwrap();
    nix::unistd::mkfifo(&home.join("pipe"), Mode::from_bits_truncate(0o600)).unwrap();
    for name in [".trash", ".versions", ".shnas-vault"] {
        fs::create_dir(home.join(name)).unwrap();
        fs::write(home.join(name).join("kept"), "x").unwrap();
    }
    for path in
        ["link", "out", "out/secret", "pipe", ".trash", ".trash/kept", ".versions/kept", "/etc/passwd", "/nobody"]
    {
        assert_eq!(client.stat(path).unwrap_err().0, code::MISSING, "{path}");
        assert_eq!(client.open(path, flag::READ).unwrap_err().0, code::MISSING, "{path}");
        assert!(client.list(path).is_err(), "{path}");
        assert_ne!(
            client.code(9, &[&text(path)[..], &4u32.to_be_bytes(), &0o777u32.to_be_bytes()].concat()),
            0,
            "{path}"
        );
        assert_ne!(client.code(13, &text(path)), 0, "{path}");
        assert_ne!(client.rename(path, "taken"), 0, "{path}");
    }
    for path in ["link", "out/new", ".trash/new", ".versions", "/new", "/home", "a\\b", "/nobody/new"] {
        assert!(client.put(path, b"y").is_err(), "{path}");
        assert_ne!(client.code(14, &[&text(path)[..], &PLAIN].concat()), 0, "{path}");
    }
    assert!(client.stat("../../../../etc/passwd").is_err());
    assert_eq!(client.real("../../../etc/./passwd/.."), "/etc");
    assert_eq!(
        (client.real(".").as_str(), client.real("").as_str(), client.real("/").as_str()),
        ("/home", "/home", "/")
    );
    assert_eq!(client.real("a/../b//c/"), "/home/b/c");
    assert_eq!(client.list("/").unwrap(), ["home", "shared", "team"]);
    assert_eq!(client.list("/home").unwrap(), Vec::<String>::new(), "nothing of it is shown");
    assert_eq!(fs::read(secret.path().join("secret")).unwrap(), b"x");
    assert_eq!(client.stat("/").unwrap(), (0, 0o040550));
    // Neither do links go in.
    assert_eq!(client.code(20, &[text("/etc/passwd"), text("new")].concat()), code::UNSUPPORTED);
    assert_eq!(client.extended("hardlink", &[text("link"), text("new")].concat()).unwrap_err().0, code::UNSUPPORTED);
}

#[test]
fn what_can_only_be_read_stays_as_it_is() {
    let mut client = Client::new(true, NO_LIMIT);
    let shared = client.root.join("shared");
    fs::create_dir(shared.join("folder")).unwrap();
    fs::write(shared.join("file"), "old").unwrap();
    client.put("mine", b"new").unwrap();
    for flags in [flag::WRITE, flag::APPEND, flag::CREATE, flag::EMPTY, flag::READ | flag::EMPTY] {
        assert_eq!(client.open("/shared/file", flags).unwrap_err().0, code::DENIED);
    }
    let attributes = [&text("/shared/file")[..], &1u32.to_be_bytes(), &0u64.to_be_bytes()].concat();
    assert_eq!(client.code(9, &attributes), code::DENIED);
    assert_eq!(client.code(13, &text("/shared/file")), code::DENIED);
    assert_eq!(client.code(15, &text("/shared/folder")), code::DENIED);
    assert_eq!(client.code(14, &[&text("/shared/new")[..], &PLAIN].concat()), code::DENIED);
    assert_eq!(client.rename("/shared/file", "/shared/other"), code::DENIED);
    assert_eq!(client.rename("mine", "/shared/mine"), code::DENIED);
    let both = [text("mine"), text("/shared/file")].concat();
    assert_eq!(client.extended("posix-rename", &both).unwrap_err().0, code::DENIED);
    let folder = client.ask(11, &text("/shared")).unwrap();
    assert_eq!(client.code(10, &[&folder[..], &8u32.to_be_bytes(), &[0; 8]].concat()), code::DENIED);
    assert_eq!(client.stat("/shared/file").unwrap(), (3, 0o100440));
    assert_eq!(fs::read(shared.join("file")).unwrap(), b"old");
}

#[test]
fn deleted_files_go_where_they_should() {
    for keep in [true, false] {
        let mut client = Client::new(keep, NO_LIMIT);
        for path in ["/home/a.txt", "/team/a.txt", "/home/dir/b.txt"] {
            let _ = client.code(14, &[&text("/home/dir")[..], &PLAIN].concat());
            client.put(path, b"data").unwrap();
            assert_eq!(client.code(13, &text(path)), 0);
        }
        let there = |path: &str| client.root.join(path).exists();
        assert_eq!((there("home/#recycle/a.txt"), there("home/#recycle/dir/b.txt")), (keep, keep));
        assert!(there("team/#recycle/a.txt"), "a team decides together");
        assert!(!client.list("/team").unwrap().contains(&RECYCLE.to_owned()));
        assert_eq!(client.list("/team/#recycle").unwrap(), ["a.txt"]);
        assert_eq!(client.code(13, &text("/team/#recycle/a.txt")), 0);
        assert_eq!(client.list("/team/#recycle").unwrap(), Vec::<String>::new());
        assert_eq!(client.code(13, &text("/home/dir")), code::FAILED, "a folder");
        client.put("/home/dir/c", b"c").unwrap();
        assert_eq!(client.code(15, &text("/home/dir")), code::FAILED, "not empty");
        assert_eq!(client.code(13, &text("/home/dir/c")), 0);
        assert_eq!(client.code(15, &text("/home/dir")), 0);
        assert_eq!(client.code(15, &text("/home")), code::DENIED);
    }
}

#[test]
fn moving_replaces_only_when_asked() {
    let mut client = Client::new(true, NO_LIMIT);
    client.put("a", b"a").unwrap();
    client.put("b", b"b").unwrap();
    assert_eq!(client.rename("a", "b"), code::FAILED);
    assert_eq!(client.extended("posix-rename", &[text("a"), text("b")].concat()), Ok(vec![]));
    assert_eq!(fs::read(client.root.join("home/b")).unwrap(), b"a");
    client.code(14, &[&text("dir")[..], &PLAIN].concat());
    assert_eq!(client.rename("b", "dir/c"), 0);
    assert_eq!(client.rename("dir", "dir/in"), code::FAILED);
    let (code, why) = client.ask(18, &[text("dir/c"), text("/team/c")].concat()).unwrap_err();
    assert!(code == code::FAILED && why.contains("copy"), "{why}");
    assert_eq!(client.rename("/home", "/team/x"), code::DENIED);
    assert_eq!(client.rename("dir/c", ".trash/c"), code::MISSING);
    assert_eq!(client.rename("dir/c", ".versions"), code::DENIED);
}

#[test]
fn names_look_the_same_whoever_writes_them() {
    let mut client = Client::new(true, NO_LIMIT);
    let apart = "\u{1112}\u{1161}\u{11ab}.txt";
    client.put(apart, b"1").unwrap();
    assert_eq!(client.list("").unwrap(), ["한.txt"]);
    client.put("한.txt", b"22").unwrap();
    assert_eq!(client.stat(apart).unwrap().0, 2);
    fs::write(client.root.join("home").join(OsStr::from_bytes(b"\xff\xfe")), "x").unwrap();
    assert_eq!(client.list("").unwrap(), ["한.txt"], "a name nobody can type");
    assert_eq!(client.ask(17, &text(b"\xff\xfe")).unwrap_err().0, code::FAILED);
}

#[test]
fn a_full_folder_takes_nothing_new_but_lets_go() {
    let mut client = Client::new(false, 10);
    client.put("a", b"12345678").unwrap();
    let handle = client.open("a", flag::WRITE).unwrap();
    assert_eq!(client.write(&handle, 0, b"87654321"), Ok(vec![]), "no larger than before");
    let (code, why) = client.write(&handle, 8, b"abc").unwrap_err();
    assert!(code == code::FAILED && why.contains("full"), "{why}");
    client.write(&handle, 8, b"ab").unwrap();
    let larger = [&handle[..], &1u32.to_be_bytes(), &11u64.to_be_bytes()].concat();
    assert_eq!(client.code(10, &larger), code::FAILED);
    let space = client.extended("statvfs", &text("/home")).unwrap();
    let field = |index: usize| u64::from_be_bytes(space[index * 8..][..8].try_into().unwrap());
    assert_eq!((space.len(), field(3), field(4)), (88, 0, 0));
    assert_eq!(client.code(13, &text("a")), 0);
    assert!(client.put("/team/a", b"other folders have their own limit").is_ok());
    client.session.shares[0].room.store(NO_LIMIT, Ordering::Relaxed);
    client.put("b", b"there is room again").unwrap();
}

#[test]
fn space_that_was_freed_can_be_used_again() {
    let mut client = Client::new(false, 10);
    let left = |client: &Client| client.session.shares[0].room.load(Ordering::Relaxed);
    client.put("a", b"1234567890").unwrap();
    for round in 0..5 {
        client.put("a", b"0987654321").unwrap_or_else(|why| panic!("{round}: {why:?}"));
        assert_eq!(left(&client), 0);
    }
    let shorter = [&text("a")[..], &1u32.to_be_bytes(), &4u64.to_be_bytes()].concat();
    assert_eq!((client.code(9, &shorter), left(&client)), (0, 6));
    client.put("b", b"123").unwrap();
    assert_eq!(client.extended("posix-rename", &[text("b"), text("a")].concat()), Ok(vec![]));
    assert_eq!(left(&client), 7);
    fs::hard_link(client.root.join("home/a"), client.root.join("home/twice")).unwrap();
    assert_eq!((client.code(13, &text("twice")), left(&client)), (0, 7), "it is still there under the other name");
    assert_eq!((client.code(13, &text("a")), left(&client)), (0, 10));
    // A file that is still open gives its space back once, not again when it is emptied.
    let handle = client.open("c", flag::WRITE | flag::CREATE).unwrap();
    let to = |size: u64| [&handle[..], &1u32.to_be_bytes(), &size.to_be_bytes()].concat();
    assert_eq!((client.code(10, &to(10)), left(&client)), (0, 0));
    assert_eq!((client.code(13, &text("c")), left(&client)), (0, 10));
    assert_eq!((client.code(10, &to(0)), left(&client)), (0, 10));
    // What is kept in the recycle bin still takes its space.
    let mut client = Client::new(true, 10);
    client.put("a", b"1234").unwrap();
    assert_eq!((client.code(13, &text("a")), left(&client)), (0, 6));
}

#[test]
fn a_refused_request_leaves_the_file_as_it_was() {
    let mut client = Client::new(true, NO_LIMIT);
    client.put("a", b"content").unwrap();
    while client.open("a", flag::READ).is_ok() {}
    assert_eq!(client.session.open.len(), HANDLES);
    assert!(
        client.open("a", flag::WRITE | flag::EMPTY).is_err() && client.open("new", flag::WRITE | flag::CREATE).is_err()
    );
    assert_eq!(fs::read(client.root.join("home/a")).unwrap(), b"content");
    assert!(!client.root.join("home/new").exists());
}

#[test]
fn two_that_append_do_not_overwrite_each_other() {
    let mut client = Client::new(true, NO_LIMIT);
    let how = flag::WRITE | flag::CREATE | flag::APPEND;
    let (one, two) = (client.open("log", how).unwrap(), client.open("log", how).unwrap());
    for (handle, line) in [(&one, b"1\n"), (&two, b"2\n"), (&one, b"3\n")] {
        client.write(handle, 0, line).unwrap();
    }
    assert_eq!(fs::read(client.root.join("home/log")).unwrap(), b"1\n2\n3\n");
}

#[test]
fn everything_can_be_deleted_whatever_was_deleted_before() {
    let mut client = Client::new(true, NO_LIMIT);
    client.put("backup", b"a file").unwrap();
    assert_eq!(client.code(13, &text("backup")), 0);
    client.ask(14, &[&text("backup")[..], &PLAIN].concat()).unwrap();
    client.put("backup/b", b"in a folder of the same name").unwrap();
    assert_eq!(client.code(13, &text("backup/b")), 0);
    assert_eq!(client.code(15, &text("backup")), 0);
    assert_eq!(client.list("#recycle").unwrap(), ["Copy #1 of backup", "backup"]);
    assert_eq!(client.list("#recycle/Copy #1 of backup").unwrap(), ["b"]);
    for _ in 0..60 {
        client.put("state.json", b"again").unwrap();
        assert_eq!(client.code(13, &text("state.json")), 0);
    }
    assert_eq!(client.list("#recycle").unwrap().len(), 62);
    // With a file where the bin should be nothing can be kept, and nobody is told that it is gone.
    let mut client = Client::new(true, NO_LIMIT);
    fs::write(client.root.join("home/#recycle"), "").unwrap();
    client.put("a", b"content").unwrap();
    assert_eq!(client.code(13, &text("a")), code::FAILED);
    assert!(client.root.join("home/a").exists());
}

#[test]
fn attributes_are_taken_as_far_as_they_mean_something() {
    let mut client = Client::new(true, NO_LIMIT);
    client.put("run.sh", b"#!").unwrap();
    client.code(14, &[&text("dir")[..], &PLAIN].concat());
    let all = |path: &str, mode: u32| {
        let numbers = [500u32, 500, mode, 1_000_000_000, 1_100_000_000].map(u32::to_be_bytes).concat();
        [&text(path)[..], &(2u32 | 4 | 8).to_be_bytes(), &numbers].concat()
    };
    for path in ["run.sh", "dir"] {
        assert_eq!(client.code(9, &all(path, 0o4755)), 0);
        let meta = fs::metadata(client.root.join("home").join(path)).unwrap();
        let time = meta.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        assert_eq!(time, 1_100_000_000);
        assert_eq!(meta.permissions().mode() & 0o4007, 0, "nobody else gets in, whatever was asked");
    }
    assert_eq!(client.stat("run.sh").unwrap().1, 0o100770);
    assert_eq!(client.extended("lsetstat", &all("run.sh", 0o600)), Ok(vec![]));
    assert_eq!(client.stat("run.sh").unwrap().1, 0o100660);
    let size = [&text("run.sh")[..], &1u32.to_be_bytes(), &1u64.to_be_bytes()].concat();
    assert_eq!(client.code(9, &size), 0);
    assert_eq!(fs::read(client.root.join("home/run.sh")).unwrap(), b"#");
    assert_eq!(client.code(9, &all("/", 0o700)), code::DENIED);
}

#[test]
fn long_lists_come_in_pages() {
    let mut client = Client::new(true, NO_LIMIT);
    let mut names = (0..250).map(|number| format!("{number:04}.jpg")).collect::<Vec<_>>();
    for name in &names {
        fs::write(client.root.join("home").join(name), "").unwrap();
    }
    assert_eq!(client.list("").unwrap(), names);
    // Those that vanish between two pages are left out, even a whole page of them.
    let handle = client.ask(11, &text("")).unwrap();
    client.ask(12, &handle).unwrap();
    for name in names.drain(..) {
        fs::remove_file(client.root.join("home").join(name)).unwrap();
    }
    assert_eq!(client.ask(12, &handle).unwrap_err().0, code::END);
    for _ in 0..HANDLES - 1 {
        client.ask(11, &text("")).unwrap();
    }
    assert_eq!(client.ask(11, &text("")).unwrap_err().0, code::FAILED, "enough is enough");
    assert_eq!(client.ask(4, &handle), Ok(vec![]));
    assert!(client.ask(11, &text("")).is_ok());
}

#[test]
fn what_is_no_sftp_ends_the_session() {
    for bytes in
        [&b"SSH-2.0"[..], &[0; 9], &[0xff; 9], &[0, 0, 0, 5, 3, 0, 0, 0, 1], &[0, 0, 0, 2, 1, 0], &[0, 0, 0, 5, 1]]
    {
        let mut answer = Vec::new();
        assert!(Client::new(true, NO_LIMIT).session.serve(bytes, &mut answer).is_err(), "{bytes:?}");
        assert!(answer.is_empty());
    }
}

#[test]
fn whatever_arrives_is_answered_or_refused() {
    let rounds = std::env::var("SHNAS_FUZZ_ITERS").ok().and_then(|value| value.parse().ok()).unwrap_or(2_000);
    let mut client = Client::new(true, 1 << 20);
    client.put("file", b"data").unwrap();
    let outside = fs::read_dir(&client.root).unwrap().count();
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut random = |below: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % below
    };
    const WORDS: [&str; 12] = [
        "file",
        "/",
        "..",
        "/home/dir",
        "/team/x",
        "#recycle",
        ".trash",
        "posix-rename@openssh.com",
        "statvfs@openssh.com",
        "~",
        "",
        "한",
    ];
    for _ in 0..rounds {
        let kind = [1, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 200, 99][random(21) as usize];
        let mut body = Vec::new();
        for _ in 0..random(6) {
            match random(5) {
                0 | 1 => body.extend(text(WORDS[random(WORDS.len() as u64) as usize])),
                2 => body.extend((random(64) as u32).to_be_bytes()),
                3 => body.extend(text((random(8) as u32 + 1).to_be_bytes())),
                _ => body.extend([0u32, u32::MAX, 0x7fff_ffff, 1 << 20][random(4) as usize].to_be_bytes()),
            }
        }
        body.truncate(body.len() - random(3).min(body.len() as u64) as usize);
        let _ = client.ask(kind, &body);
        if client.session.open.len() > HANDLES / 2 {
            client.session.open.clear();
        }
    }
    assert_eq!(fs::read_dir(&client.root).unwrap().count(), outside);
}
