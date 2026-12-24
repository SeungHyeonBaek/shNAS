use super::*;
use std::fs;

struct Nas {
    _temp: tempfile::TempDir,
    data: PathBuf,
    server: Server,
    write: bool,
}
const HERE: &str = "192.168.0.5:700";

fn nas(write: bool) -> Nas {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().to_owned();
    fs::create_dir_all(data.join("shared")).unwrap();
    fs::create_dir_all(data.join("teams/t1")).unwrap();
    fs::write(data.join(".shnas.db"), "secret").unwrap();
    let mut nas = Nas { _temp: temp, data, server: Server::new(), write };
    nas.restart();
    nas
}
impl Nas {
    fn restart(&mut self) {
        self.server = Server::new();
        self.share(self.write);
    }
    fn share(&self, write: bool) {
        let text = json!({"v":1,"network":true,"exports":[
            {"id":"00000000000000aa","name":"shared","path":"shared","clients":["192.168.0.5"],"write":write,"any_port":false},
            {"id":"00000000000000bb","name":"team","path":"teams/t1","clients":["192.168.0.0/24"],"write":write,"any_port":true}]});
        self.server.take(&Access::checked(text.to_string().as_bytes()).unwrap(), &self.data);
    }
    fn root(&self) -> PathBuf {
        self.data.join("shared")
    }
    fn send(&self, from: &str, xid: u32, program: u32, procedure: u32, args: &impl Pack) -> Option<Bytes> {
        let auth = nfs3_types::rpc::auth_unix::default();
        let head = rpc_msg {
            xid,
            body: msg_body::CALL(nfs3_types::rpc::call_body {
                rpcvers: 2,
                prog: program,
                vers: 3,
                proc: procedure,
                cred: opaque_auth::auth_unix(&auth).unwrap(),
                verf: opaque_auth::default(),
            }),
        };
        let mut out = Encoder::new(64);
        head.pack(&mut out).unwrap();
        args.pack(&mut out).unwrap();
        let mut record = out.finish_record().unwrap();
        record.advance(4);
        let record = record.copy_to_bytes(record.remaining());
        self.server.answer(from.parse().unwrap(), Decoder::copying(record)).unwrap()
    }
    fn ask<T: Unpack>(&self, from: &str, program: u32, procedure: u32, args: &impl Pack) -> T {
        static XID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        read_answer(self.send(from, XID.fetch_add(1, Ordering::SeqCst), program, procedure, args).unwrap())
    }
    fn nfs<T: Unpack>(&self, procedure: NFS_PROGRAM, args: &impl Pack) -> T {
        self.ask(HERE, nfs3::PROGRAM, procedure as u32, args)
    }
    fn mount(&self, from: &str, path: &str) -> std::result::Result<nfs_fh3, mountstat3> {
        match self.ask(from, mount::PROGRAM, 1, &dirpath::from_slice(path.as_bytes()).unwrap()) {
            mountres3::Ok(found) => Ok(nfs_fh3 { data: found.fhandle.0 }),
            mountres3::Err(error) => Err(error),
        }
    }
    fn top(&self) -> nfs_fh3 {
        self.mount(HERE, "/shared").unwrap()
    }
    fn lookup(&self, dir: &nfs_fh3, name: &str) -> Answer<nfs_fh3> {
        match self.nfs(NFS_PROGRAM::NFSPROC3_LOOKUP, &LOOKUP3args { what: at(dir, name) }) {
            LOOKUP3res::Ok(found) => Ok(found.object),
            LOOKUP3res::Err((error, _)) => Err(error),
        }
    }
    fn create(&self, dir: &nfs_fh3, name: &str, how: createhow3) -> Answer<nfs_fh3> {
        match self.nfs(NFS_PROGRAM::NFSPROC3_CREATE, &CREATE3args { where_: at(dir, name), how }) {
            CREATE3res::Ok(CREATE3resok { obj: post_op_fh3::Some(handle), .. }) => Ok(handle),
            CREATE3res::Ok(_) => panic!("no handle"),
            CREATE3res::Err((error, _)) => Err(error),
        }
    }
    fn write(&self, file: &nfs_fh3, offset: u64, data: &[u8]) -> Answer<()> {
        let args = WRITE3args {
            file: file.clone(),
            offset,
            count: data.len() as u32,
            stable: stable_how::UNSTABLE,
            data: Opaque::borrowed(data),
        };
        match self.nfs(NFS_PROGRAM::NFSPROC3_WRITE, &args) {
            WRITE3res::Ok(done) => {
                assert_eq!(done.count as usize, data.len());
                Ok(())
            }
            WRITE3res::Err((error, _)) => Err(error),
        }
    }
    fn read(&self, from: &str, file: &nfs_fh3, offset: u64, count: u32) -> Answer<(Vec<u8>, bool)> {
        let args = READ3args { file: file.clone(), offset, count };
        match self.ask(from, nfs3::PROGRAM, 6, &args) {
            READ3res::Ok(found) => Ok((found.data.as_ref().to_vec(), found.eof)),
            READ3res::Err((error, _)) => Err(error),
        }
    }
    fn remove(&self, dir: &nfs_fh3, name: &str) -> Answer<()> {
        match self.nfs(NFS_PROGRAM::NFSPROC3_REMOVE, &REMOVE3args { object: at(dir, name) }) {
            REMOVE3res::Ok(_) => Ok(()),
            REMOVE3res::Err((error, _)) => Err(error),
        }
    }
    fn rename(&self, from: &nfs_fh3, name: &str, to: &nfs_fh3, new: &str) -> Answer<()> {
        let args = RENAME3args { from: at(from, name), to: at(to, new) };
        match self.nfs(NFS_PROGRAM::NFSPROC3_RENAME, &args) {
            RENAME3res::Ok(_) => Ok(()),
            RENAME3res::Err((error, _)) => Err(error),
        }
    }
    /// All pages of a folder, asked for with little room.
    fn names(&self, dir: &nfs_fh3, plus: bool) -> Vec<String> {
        let (mut cookie, mut names) = (0, Vec::new());
        loop {
            let (page, eof): (Vec<(String, u64)>, bool) = if plus {
                let args = READDIRPLUS3args {
                    dir: dir.clone(),
                    cookie,
                    cookieverf: cookieverf3::default(),
                    dircount: 1024,
                    maxcount: 4096,
                };
                let answer = self.send(HERE, 9, nfs3::PROGRAM, 17, &args).unwrap();
                assert!(answer.len() <= 4096 + 4 + 24, "{} bytes", answer.len());
                match read_answer(answer) {
                    READDIRPLUS3res::Ok(found) => {
                        (found.reply.entries.0.iter().map(|e| (text(&e.name), e.cookie)).collect(), found.reply.eof)
                    }
                    READDIRPLUS3res::Err((error, _)) => panic!("{error}"),
                }
            } else {
                let args = READDIR3args { dir: dir.clone(), cookie, cookieverf: cookieverf3::default(), count: 1024 };
                let answer = self.send(HERE, 9, nfs3::PROGRAM, 16, &args).unwrap();
                assert!(answer.len() <= 1024 + 4 + 24, "{} bytes", answer.len());
                match read_answer(answer) {
                    READDIR3res::Ok(found) => {
                        (found.reply.entries.0.iter().map(|e| (text(&e.name), e.cookie)).collect(), found.reply.eof)
                    }
                    READDIR3res::Err((error, _)) => panic!("{error}"),
                }
            };
            cookie = page.last().map_or(cookie, |last| last.1);
            names.extend(page.into_iter().map(|entry| entry.0));
            if eof {
                return names;
            }
        }
    }
    /// What the server does once a second when a client asks for a file it does not remember.
    fn search(&self) {
        // It rests between two searches, and only the second one gives a file up.
        for _ in 0..30 {
            for folder in self.server.served().iter() {
                if folder.tree.should_search() {
                    folder.tree.search();
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
fn text(name: &filename3<'_>) -> String {
    String::from_utf8(name.as_ref().to_vec()).unwrap()
}
fn at(dir: &nfs_fh3, name: &str) -> diropargs3<'static> {
    diropargs3 { dir: dir.clone(), name: name.as_bytes().to_vec().into() }
}
fn read_answer<T: Unpack>(answer: Bytes) -> T {
    let mut input = Decoder::copying(answer.slice(4..));
    let head = rpc_msg::unpack(&mut input).unwrap();
    assert!(
        matches!(
            head.body,
            msg_body::REPLY(reply_body::MSG_ACCEPTED(accepted_reply { reply_data: accept_stat_data::SUCCESS, .. }))
        ),
        "{head:?}"
    );
    let value = T::unpack(&mut input).unwrap();
    assert!(input.is_empty());
    value
}
fn new_file() -> createhow3 {
    createhow3::UNCHECKED(sattr3::default())
}

#[test]
fn files_are_made_written_read_moved_and_deleted_into_the_recycle_folder() {
    let nas = nas(true);
    let top = nas.top();
    let made: MKDIR3res =
        nas.nfs(NFS_PROGRAM::NFSPROC3_MKDIR, &MKDIR3args { where_: at(&top, "앨범"), attributes: sattr3::default() });
    assert!(matches!(made, MKDIR3res::Ok(_)));
    let album = nas.lookup(&top, "앨범").unwrap();
    let file = nas.create(&album, "a.txt", new_file()).unwrap();
    nas.write(&file, 0, b"hello world").unwrap();
    nas.write(&file, 6, b"there").unwrap();
    let commit = COMMIT3args { file: file.clone(), offset: 0, count: 0 };
    assert!(matches!(nas.nfs(NFS_PROGRAM::NFSPROC3_COMMIT, &commit), COMMIT3res::Ok(_)));
    assert_eq!(fs::read(nas.root().join("앨범/a.txt")).unwrap(), b"hello there");
    assert_eq!(nas.read(HERE, &file, 6, 100), Ok((b"there".to_vec(), true)));
    assert_eq!(nas.read(HERE, &file, 0, 5), Ok((b"hello".to_vec(), false)));
    assert_eq!(nas.read(HERE, &file, 100, 5), Ok((Vec::new(), true)));
    nas.rename(&album, "a.txt", &top, "b.txt").unwrap();
    assert_eq!(nas.read(HERE, &file, 0, 5).unwrap().0, b"hello", "a handle follows its file");
    nas.rename(&top, "앨범", &top, "사진").unwrap();
    nas.rename(&top, "b.txt", &album, "c.txt").unwrap();
    nas.remove(&album, "c.txt").unwrap();
    assert_eq!(nas.lookup(&album, "c.txt"), Err(Status::NFS3ERR_NOENT));
    assert_eq!(fs::read(nas.root().join("#recycle/사진/c.txt")).unwrap(), b"hello there");
    let again = nas.create(&album, "c.txt", new_file()).unwrap();
    nas.write(&again, 0, b"second").unwrap();
    nas.remove(&album, "c.txt").unwrap();
    assert_eq!(fs::read(nas.root().join("#recycle/사진/Copy #1 of c.txt")).unwrap(), b"second");
    // What was thrown away is deleted for good when it is deleted there.
    let bin = nas.lookup(&nas.lookup(&top, "#recycle").unwrap(), "사진").unwrap();
    nas.remove(&bin, "c.txt").unwrap();
    assert!(!nas.root().join("#recycle/사진/c.txt").exists());
    let removed: RMDIR3res = nas.nfs(NFS_PROGRAM::NFSPROC3_RMDIR, &RMDIR3args { object: at(&top, "사진") });
    assert!(matches!(removed, RMDIR3res::Ok(_)));
}

#[test]
fn a_made_up_handle_reaches_nothing_outside_the_folder_and_nothing_hidden_in_it() {
    let nas = nas(true);
    fs::create_dir_all(nas.root().join(".versions")).unwrap();
    fs::write(nas.root().join(".versions/old"), "old").unwrap();
    fs::write(nas.root().join("seen"), "seen").unwrap();
    std::os::unix::fs::symlink("../.shnas.db", nas.root().join("link")).unwrap();
    std::os::unix::fs::symlink("..", nas.root().join("up")).unwrap();
    let top = nas.top();
    let forged = |path: &str| {
        let folder = Tree::open(nas.data.join(path).parent().unwrap()).unwrap();
        let attr = folder.lookup(folder.top(), nas.data.join(path).file_name().unwrap());
        let id = match attr {
            Ok((attr, _)) => attr.id,
            Err(_) => FileId { ino: fs::symlink_metadata(nas.data.join(path)).unwrap().ino(), born: 0 },
        };
        nas.server.served()[0].handle(id)
    };
    for path in [".shnas.db", "teams/t1", "shared/.versions", "shared/.versions/old", "shared/link", "shared/up"] {
        let handle = forged(path);
        assert_eq!(nas.read(HERE, &handle, 0, 10), Err(Status::NFS3ERR_JUKEBOX), "{path}");
        std::thread::sleep(Duration::from_millis(30));
        nas.search();
        assert_eq!(nas.read(HERE, &handle, 0, 10), Err(Status::NFS3ERR_STALE), "{path}");
    }
    let seen = forged("shared/seen");
    nas.read(HERE, &seen, 0, 10).unwrap_err();
    std::thread::sleep(Duration::from_millis(30));
    nas.search();
    assert_eq!(nas.read(HERE, &seen, 0, 10).unwrap().0, b"seen");
    for name in [".versions", "link", "up", "../.shnas.db", "seen/..", "", "a\0b"] {
        assert!(nas.lookup(&top, name).is_err(), "{name}");
    }
    assert_eq!(nas.lookup(&top, "..").unwrap(), top, "nothing is above the shared folder");
    for name in [".versions", ".trash", "a/b", "..", ".", "", "a\\b"] {
        assert!(nas.create(&top, name, new_file()).is_err(), "{name}");
        assert!(nas.rename(&top, "seen", &top, name).is_err(), "{name}");
    }
    let mut names = nas.names(&top, true);
    names.sort();
    assert_eq!(names, [".", "..", "seen"]);
    assert!(nas.mount(HERE, "/shared/..").is_err() && nas.mount(HERE, "/shared/.versions").is_err());
}

#[test]
fn only_named_computers_get_in_and_a_change_counts_at_once() {
    let nas = nas(true);
    fs::write(nas.root().join("a"), "a").unwrap();
    let top = nas.top();
    let file = nas.lookup(&top, "a").unwrap();
    for stranger in ["192.168.0.6:700", "10.0.0.1:700", "192.168.0.5:50000", "[fd00::5]:700"] {
        assert!(matches!(nas.mount(stranger, "/shared"), Err(mountstat3::MNT3ERR_ACCES)), "{stranger}");
        assert_eq!(nas.read(stranger, &file, 0, 1), Err(Status::NFS3ERR_ACCES), "{stranger}");
    }
    assert!(nas.mount("192.168.0.6:50000", "/team").is_ok(), "this folder allows any port and the whole network");
    assert!(matches!(nas.mount(HERE, "/nothing"), Err(mountstat3::MNT3ERR_ACCES)));
    let seen: List<export_node<'_, '_>> = nas.ask("192.168.0.6:700", mount::PROGRAM, 5, &Void);
    assert_eq!(seen.0.len(), 1, "a computer sees only what it may use");
    // From one folder a file cannot be moved into another.
    let team = nas.mount(HERE, "/team").unwrap();
    assert_eq!(nas.rename(&top, "a", &team, "a"), Err(Status::NFS3ERR_XDEV));
    nas.share(false);
    assert_eq!(nas.read(HERE, &file, 0, 1).unwrap().0, b"a");
    assert_eq!(nas.write(&file, 0, b"b"), Err(Status::NFS3ERR_ROFS));
    assert_eq!(nas.create(&top, "b", new_file()), Err(Status::NFS3ERR_ROFS));
    assert_eq!(nas.remove(&top, "a"), Err(Status::NFS3ERR_ROFS));
    nas.server.take(&Access::default(), &nas.data);
    assert_eq!(nas.read(HERE, &file, 0, 1), Err(Status::NFS3ERR_STALE));
}

#[test]
fn handles_outlive_a_restart_and_a_move_by_somebody_else() {
    let mut nas = nas(true);
    fs::create_dir_all(nas.root().join("a/b/c")).unwrap();
    fs::write(nas.root().join("a/b/c/file"), "text").unwrap();
    let mut at = nas.top();
    for name in ["a", "b", "c", "file"] {
        at = nas.lookup(&at, name).unwrap();
    }
    nas.restart();
    assert_eq!(nas.read(HERE, &at, 0, 9), Err(Status::NFS3ERR_JUKEBOX), "the client is asked to come back");
    nas.search();
    assert_eq!(nas.read(HERE, &at, 0, 9).unwrap().0, b"text");
    nas.server.served()[0].tree.close_unused();
    fs::rename(nas.root().join("a/b/c/file"), nas.root().join("moved")).unwrap();
    std::thread::sleep(Duration::from_millis(3100));
    nas.server.served()[0].tree.close_unused();
    assert_eq!(nas.read(HERE, &at, 0, 9), Err(Status::NFS3ERR_JUKEBOX));
    std::thread::sleep(Duration::from_millis(50));
    nas.search();
    assert_eq!(nas.read(HERE, &at, 0, 9).unwrap().0, b"text");
    // A new file of the same name is a different one.
    fs::write(nas.root().join("new"), "new").unwrap();
    fs::rename(nas.root().join("new"), nas.root().join("moved")).unwrap();
    std::thread::sleep(Duration::from_millis(3100));
    nas.server.served()[0].tree.close_unused();
    assert!(nas.read(HERE, &at, 0, 9).is_err());
    assert!(nas.write(&at, 0, b"over the new file").is_err());
}

#[test]
fn a_large_folder_is_listed_completely_and_once_even_while_it_changes() {
    let nas = nas(true);
    let expected = (0..1500).map(|n| format!("사진 {n:04}.jpg")).collect::<std::collections::BTreeSet<_>>();
    for name in &expected {
        fs::write(nas.root().join(name), "").unwrap();
    }
    let top = nas.top();
    for plus in [false, true] {
        let names = nas.names(&top, plus);
        assert_eq!(names.len(), 1502);
        assert_eq!(
            names.iter().filter(|name| !name.starts_with('.')).cloned().collect::<std::collections::BTreeSet<_>>(),
            expected
        );
    }
    // Go on from a place whose entry is gone, as when a folder is deleted page by page.
    // For all entries: how far one is from the start must not matter.
    let list = nas.server.served()[0].tree.list(nas.server.served()[0].tree.top()).unwrap().1;
    let cookie = list[700].cookie;
    fs::remove_file(nas.root().join(&list[700].name)).unwrap();
    let args = READDIR3args { dir: top, cookie, cookieverf: cookieverf3::default(), count: 65536 };
    let READDIR3res::Ok(rest) = nas.nfs(NFS_PROGRAM::NFSPROC3_READDIR, &args) else { panic!() };
    assert_eq!(rest.reply.entries.0.len() + 701, 1500);
    let cookies = list.iter().map(|entry| entry.cookie).collect::<std::collections::HashSet<_>>();
    assert_eq!(cookies.len(), 1500);
    let (mut cookie, mut left) = (0, 1499);
    loop {
        let list = nas.server.served()[0].tree.list(nas.server.served()[0].tree.top()).unwrap().1;
        let page = list.iter().filter(|entry| entry.cookie > cookie).take(100).collect::<Vec<_>>();
        let Some(last) = page.last() else { break };
        cookie = last.cookie;
        for entry in page {
            fs::remove_file(nas.root().join(&entry.name)).unwrap();
            left -= 1;
        }
    }
    assert_eq!(left, 0, "deleting page by page leaves nothing behind");
}

#[test]
fn a_file_replaced_on_the_web_page_takes_no_more_writes_into_the_old_one() {
    let nas = nas(true);
    let top = nas.top();
    let file = nas.create(&top, "a", new_file()).unwrap();
    nas.write(&file, 0, b"one").unwrap();
    fs::write(nas.root().join("b"), "restored").unwrap();
    fs::rename(nas.root().join("b"), nas.root().join("a")).unwrap();
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(300));
        let _ = nas.write(&file, 0, b"two");
    }
    assert!(nas.write(&file, 0, b"two").is_err(), "kept open by use, but not the file of that name any more");
    assert_eq!(fs::read_to_string(nas.root().join("a")).unwrap(), "restored");
}

#[test]
fn a_very_deep_folder_does_not_hide_other_files_from_a_search() {
    let mut nas = nas(true);
    let top = nas.top();
    let folder = nas.root().join("z");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("file"), "here").unwrap();
    let inside = nas.lookup(&top, "z").unwrap();
    let file = nas.lookup(&inside, "file").unwrap();
    // Folders before and after it, so that one is searched first whatever the order.
    for name in ["a", "zz"] {
        fs::create_dir_all(nas.root().join(name).join(["d"; 260].join("/"))).unwrap();
    }
    nas.restart();
    assert_eq!(nas.read(HERE, &file, 0, 9), Err(Status::NFS3ERR_JUKEBOX));
    nas.search();
    assert_eq!(nas.read(HERE, &file, 0, 9).unwrap().0, b"here");
    assert_eq!(nas.lookup(&file, "x"), Err(Status::NFS3ERR_NOTDIR));
}

#[test]
fn a_folder_that_is_away_for_a_while_is_waited_for() {
    let nas = nas(true);
    let top = nas.top();
    let (here, away) = (nas.root(), nas.data.join("away"));
    fs::rename(&here, &away).unwrap();
    assert!(!nas.server.served()[0].tree.current());
    nas.share(true);
    assert!(nas.server.something_absent());
    assert_eq!(nas.lookup(&top, "a"), Err(Status::NFS3ERR_JUKEBOX));
    fs::rename(&away, &here).unwrap();
    nas.share(true);
    assert!(!nas.server.something_absent());
    assert_eq!(nas.lookup(&top, "a"), Err(Status::NFS3ERR_NOENT));
}

#[test]
fn a_file_with_the_longest_name_can_be_deleted_again_and_again() {
    let nas = nas(true);
    let top = nas.top();
    let name = format!("{}.jpg", "가".repeat(83));
    for text in ["one", "two", "three"] {
        fs::write(nas.root().join(&name), text).unwrap();
        nas.remove(&top, &name).unwrap();
    }
    assert_eq!(fs::read_dir(nas.root().join("#recycle")).unwrap().count(), 3);
}

#[test]
fn answers_of_one_computer_do_not_push_out_those_of_another() {
    let mut answered = Answered::default();
    for number in 0..3000u32 {
        answered.by.insert((number, [0; 32]), (number != 0).then(Bytes::new));
        answered.order.push_back(((number, [0; 32]), Instant::now()));
        answered.tidy();
    }
    assert!(answered.order.len() <= ANSWERED && answered.by.len() == answered.order.len());
    assert!(answered.by.contains_key(&(0, [0; 32])), "still at work");
    assert!(answered.by.contains_key(&(2999, [0; 32])) && !answered.by.contains_key(&(1, [0; 32])));
}

#[test]
fn a_repeated_request_is_not_done_twice() {
    let nas = nas(true);
    let top = nas.top();
    fs::write(nas.root().join("a"), "").unwrap();
    let args = REMOVE3args { object: at(&top, "a") };
    let first = nas.send(HERE, 77, nfs3::PROGRAM, 12, &args).unwrap();
    assert!(matches!(read_answer(first.clone()), REMOVE3res::Ok(_)));
    assert_eq!(nas.send(HERE, 77, nfs3::PROGRAM, 12, &args).unwrap(), first);
    assert!(matches!(read_answer(nas.send(HERE, 78, nfs3::PROGRAM, 12, &args).unwrap()), REMOVE3res::Err(_)));
    // Made with a mark: the same mark finds the same file, another one does not.
    let mark = || createhow3::EXCLUSIVE(createverf3([1, 2, 3, 4, 5, 6, 7, 8]));
    let file = nas.create(&top, "x", mark()).unwrap();
    assert_eq!(nas.create(&top, "x", mark()).unwrap(), file);
    let other = createhow3::EXCLUSIVE(createverf3([9; 8]));
    assert_eq!(nas.create(&top, "x", other), Err(Status::NFS3ERR_EXIST));
    assert_eq!(nas.create(&top, "x", createhow3::GUARDED(sattr3::default())), Err(Status::NFS3ERR_EXIST));
}

#[test]
fn owners_stay_and_only_the_run_bit_of_a_mode_changes() {
    let nas = nas(true);
    let top = nas.top();
    let file = nas.create(&top, "run.sh", new_file()).unwrap();
    let set = |attributes: sattr3| -> SETATTR3res {
        let args = SETATTR3args { object: file.clone(), new_attributes: attributes, guard: sattrguard3::None };
        nas.nfs(NFS_PROGRAM::NFSPROC3_SETATTR, &args)
    };
    let mode = || {
        std::os::unix::fs::PermissionsExt::mode(&fs::metadata(nas.root().join("run.sh")).unwrap().permissions()) & 0o777
    };
    let before = mode();
    assert!(matches!(set(sattr3 { mode: set_mode3::Some(0o700), ..Default::default() }), SETATTR3res::Ok(_)));
    assert_eq!(mode(), before | 0o110);
    assert!(matches!(set(sattr3 { mode: set_mode3::Some(0), ..Default::default() }), SETATTR3res::Ok(_)));
    assert_eq!(mode(), before, "the NAS can always read its files");
    let SETATTR3res::Err((error, _)) = set(sattr3 { uid: set_uid3::Some(4_000_000), ..Default::default() }) else {
        panic!()
    };
    assert_eq!(error, Status::NFS3ERR_PERM);
    nas.write(&file, 0, b"123456").unwrap();
    let time = nfstime3 { seconds: 1_000_000, nseconds: 5 };
    set(sattr3 { size: set_size3::Some(3), mtime: set_mtime::SET_TO_CLIENT_TIME(time), ..Default::default() });
    let now = fs::metadata(nas.root().join("run.sh")).unwrap();
    assert_eq!((now.len(), now.mtime(), now.mtime_nsec()), (3, 1_000_000, 5));
    assert_eq!(nas.write(&file, u64::MAX - 1, b"123"), Err(Status::NFS3ERR_FBIG));
}

#[test]
fn old_deleted_files_leave_the_recycle_folder_for_good() {
    let nas = nas(true);
    let bin = nas.root().join("#recycle/album");
    fs::create_dir_all(&bin).unwrap();
    for (name, days) in [("old", 40u64), ("new", 2)] {
        let file = fs::File::create(bin.join(name)).unwrap();
        let at = std::time::SystemTime::now() - Duration::from_secs(days * 86_400);
        file.set_times(fs::FileTimes::new().set_accessed(at).set_modified(at)).unwrap();
    }
    std::os::unix::fs::symlink(&nas.data, bin.join("link")).unwrap();
    assert_eq!(nas.server.served()[0].tree.empty_recycle(30), 1);
    assert!(bin.join("new").exists() && !bin.join("old").exists() && nas.data.join(".shnas.db").exists());
}

#[test]
fn damaged_requests_are_refused_without_harm() {
    let nas = nas(true);
    fs::write(nas.root().join("a"), "kept").unwrap();
    let top = nas.top();
    let args = LOOKUP3args { what: at(&top, "a") };
    let mut out = Encoder::new(64);
    rpc_msg {
        xid: 5,
        body: msg_body::CALL(nfs3_types::rpc::call_body {
            rpcvers: 2,
            prog: nfs3::PROGRAM,
            vers: 3,
            proc: 3,
            cred: opaque_auth::auth_unix(&Default::default()).unwrap(),
            verf: opaque_auth::default(),
        }),
    }
    .pack(&mut out)
    .unwrap();
    args.pack(&mut out).unwrap();
    let mut record = out.finish_record().unwrap();
    record.advance(4);
    let good = record.copy_to_bytes(record.remaining()).to_vec();
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    for _ in 0..60_000 {
        let mut bad = good.clone();
        for _ in 0..=seed % 3 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let at = (seed >> 8) as usize % bad.len();
            bad[at] = (seed >> 40) as u8;
        }
        if seed % 5 == 0 {
            bad.truncate((seed >> 20) as usize % bad.len());
        }
        let _ = nas.server.answer(HERE.parse().unwrap(), Decoder::copying(bad));
    }
    assert_eq!(fs::read(nas.root().join("a")).unwrap(), b"kept");
}

#[tokio::test]
async fn a_connection_carries_many_requests_and_an_oversized_one_ends_it() {
    let nas = nas(true);
    let top = nas.top();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let Nas { server, _temp, .. } = nas;
    let server = Arc::new(server);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(converse(server.clone(), stream, HERE.parse().unwrap(), Arc::new(Semaphore::new(4))));
        }
    });
    let request = |xid: u32| {
        let mut out = Encoder::new(64);
        let body = nfs3_types::rpc::call_body {
            rpcvers: 2,
            prog: nfs3::PROGRAM,
            vers: 3,
            proc: 1,
            cred: opaque_auth::auth_unix(&Default::default()).unwrap(),
            verf: opaque_auth::default(),
        };
        rpc_msg { xid, body: msg_body::CALL(body) }.pack(&mut out).unwrap();
        GETATTR3args { object: top.clone() }.pack(&mut out).unwrap();
        let mut record = out.finish_record().unwrap();
        record.copy_to_bytes(record.remaining())
    };
    let mut stream = TcpStream::connect(address).await.unwrap();
    for xid in 0..200 {
        stream.write_all(&request(xid)).await.unwrap();
    }
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..200 {
        let length = stream.read_u32().await.unwrap() & 0x7fff_ffff;
        let mut answer = vec![0; length as usize];
        stream.read_exact(&mut answer).await.unwrap();
        seen.insert(u32::from_be_bytes(answer[..4].try_into().unwrap()));
    }
    assert_eq!(seen.len(), 200);
    stream.write_all(&0xffff_ffffu32.to_be_bytes()).await.unwrap();
    assert_eq!(stream.read(&mut [0; 8]).await.unwrap(), 0, "the connection is closed");
}
