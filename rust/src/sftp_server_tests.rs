use super::*;
use crate::sftp::Folder;

fn account(name: &str, password: &str, folders: &[(&str, bool, Option<u64>)]) -> Account {
    let folders = folders
        .iter()
        .map(|(name, write, room)| Folder {
            name: (*name).into(),
            path: format!("teams/{name}"),
            write: *write,
            room: *room,
        })
        .collect();
    Account { name: name.into(), password: password.into(), keys: vec![], grant: Grant { keep_deleted: true, folders } }
}
fn supervisor(program: &Path) -> Arc<Supervisor> {
    Arc::new(Supervisor {
        data: "/shares".into(),
        program: program.into(),
        run: std::env::temp_dir(),
        state: Mutex::new(State { known: BTreeMap::new(), working: HashMap::new(), last_id: FIRST }),
        waiting: Mutex::default(),
    })
}
fn take(supervisor: &Supervisor, accounts: &[Account]) -> bool {
    locked(&supervisor.state).take(Access::of(accounts))
}
fn id(supervisor: &Supervisor, name: &str) -> Option<u32> {
    locked(&supervisor.state).known.get(name).map(|known| known.id)
}

#[test]
fn a_new_password_makes_another_person_of_an_account() {
    let supervisor = supervisor(Path::new("/bin/true"));
    let ann = account("ann", "$6$one", &[("home", true, None)]);
    assert!(take(&supervisor, std::slice::from_ref(&ann)));
    let first = id(&supervisor, "ann").unwrap();
    assert!(first > FIRST);
    assert!(!take(&supervisor, &[account("ann", "$6$one", &[("home", false, Some(3))])]), "the same password");
    assert_eq!(id(&supervisor, "ann"), Some(first));
    assert!(take(&supervisor, &[account("ann", "$6$two", &[("home", true, None)])]));
    let second = id(&supervisor, "ann").unwrap();
    assert_ne!(second, first);
    assert!(take(&supervisor, &[]));
    assert!(take(&supervisor, &[ann]));
    assert!(id(&supervisor, "ann").unwrap() > second, "an id is never used twice");
}

#[test]
fn a_key_that_is_taken_back_ends_what_it_opened() {
    let supervisor = supervisor(Path::new("/bin/true"));
    let with = |password: &str, keys: &[&str]| Account {
        keys: keys.iter().map(|key| (*key).to_owned()).collect(),
        ..account("ann", password, &[("home", true, None)])
    };
    let mut last = 0;
    // Whether the files are written again, and whether those who are here must go.
    for (now, written, ends) in [
        (with("$6$one", &[]), true, true),
        (with("$6$one", &["a"]), true, false),
        (with("$6$one", &["a", "b"]), true, false),
        (with("$6$one", &["b", "a"]), true, false),
        (with("$6$one", &["b"]), true, true),
        (with("", &["b"]), true, true),
        (with("", &["b"]), false, false),
        (with("$6$two", &["b"]), true, false),
        (with("$6$two", &["c"]), true, true),
    ] {
        assert_eq!(take(&supervisor, std::slice::from_ref(&now)), written, "{now:?}");
        let id = id(&supervisor, "ann").unwrap();
        assert_eq!(id != last, ends, "{now:?}");
        last = id;
    }
}

#[test]
fn everybody_has_a_file_with_the_own_keys() {
    let (supervisor, root) = (supervisor(Path::new("/bin/true")), tempfile::tempdir().unwrap());
    let place = root.path().join("keys");
    let found = || {
        let read = |file: fs::DirEntry| {
            let mode = file.metadata().unwrap().permissions().mode() & 0o777;
            (file.file_name().into_string().unwrap(), mode, fs::read_to_string(file.path()).unwrap())
        };
        let mut all = fs::read_dir(&place).unwrap().map(|file| read(file.unwrap())).collect::<Vec<_>>();
        all.sort();
        all
    };
    let ann = Account { keys: vec!["kind AAAA".into(), "kind BBBB".into()], ..account("ann.x", "", &[]) };
    take(&supervisor, &[ann, account("ann.new", "$6$n", &[])]);
    write_keys(&place, &locked(&supervisor.state).known).unwrap();
    let [shadow, ..] = accounts(&locked(&supervisor.state).known);
    assert!(shadow.2.contains("\nann.x:*:"), "only the keys open it: {}", shadow.2);
    let keys = "restrict kind AAAA\nrestrict kind BBBB\n";
    assert_eq!(found(), [("ann.new".into(), 0o644, String::new()), ("ann.x".into(), 0o644, keys.into())]);
    take(&supervisor, &[account("ann.new", "$6$n", &[])]);
    write_keys(&place, &locked(&supervisor.state).known).unwrap();
    assert_eq!(found(), [("ann.new".into(), 0o644, String::new())]);
}

#[test]
fn only_what_was_taken_away_ends_a_session() {
    let before = account("a", "", &[("home", true, None), ("team", false, None)]).grant;
    for (now, ends) in [
        (vec![("home", true, None), ("team", false, None)], false),
        (vec![("home", true, Some(0)), ("team", true, None), ("new", true, None)], false),
        (vec![("home", false, None), ("team", false, None)], true),
        (vec![("home", true, None)], true),
    ] {
        assert_eq!(lost(&before, &account("a", "", &now).grant), ends, "{now:?}");
    }
    let mut moved = before.clone();
    moved.folders[0].path = "homes/other".into();
    assert!(lost(&before, &moved));
    assert!(lost(&before, &Grant { keep_deleted: false, ..before.clone() }));
}

#[test]
fn accounts_look_like_those_of_a_system() {
    let supervisor = supervisor(Path::new("/bin/true"));
    take(&supervisor, &[account("root", "$6$r", &[]), account("nas", "$6$n", &[]), account("Ann.B", "$6$a", &[])]);
    let [shadow, passwd, group] = accounts(&locked(&supervisor.state).known);
    assert_eq!((passwd.1, shadow.1, group.1), (0o644, 0o600, 0o644));
    for line in passwd.2.lines() {
        let fields = line.split(':').collect::<Vec<_>>();
        assert_eq!(fields.len(), 7, "{line}");
        let id = fields[2].parse::<u32>().unwrap();
        let service = ["_root", "sshd", "_nas"].contains(&fields[0]);
        assert_eq!(id > FIRST, !service, "{line}: nobody who signs in owns a file");
        assert_eq!(fields[6] == "/bin/false", service);
    }
    assert!(passwd.2.contains("\nroot:x:1000") && passwd.2.contains("\nnas:x:10000"));
    assert!(shadow.2.contains("\nAnn.B:$6$a:") && shadow.2.contains("sshd:!:") && shadow.2.contains("_root:!:"));
    assert!(shadow.2.lines().all(|line| line.split(':').count() == 9));
}

#[test]
fn sessions_belong_to_the_connection_they_came_with() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut connections = HashMap::new();
    let mut clients = Vec::new();
    for sshd in [10, 20, 30] {
        clients.push(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
        let socket = listener.accept().unwrap().0;
        let from = [10, 0, 0, 1].into();
        connections.insert(u64::from(sshd) + 5, Connection { socket, from, sshd, account: None, ended: false });
    }
    // sshd 10 serves an account that is there, 20 one that is not any more, 30 nobody yet.
    let processes = HashMap::from([
        (1, (0, 0)),
        (10, (0, 1)),
        (11, (100_001, 10)),
        (12, (100_001, 11)),
        (20, (0, 1)),
        (21, (0, 20)),
        (22, (100_002, 21)),
        (30, (0, 1)),
        (31, (22, 30)),
        (40, (100_009, 1)),
        (41, (100_001, 1)),
        (50, (1000, 1)),
    ]);
    let mut stray = look_after(&mut connections, &processes, &HashSet::from([100_001]));
    stray.sort_unstable();
    assert_eq!(stray, [22, 40, 41], "of an account that is gone, or without a connection");
    let state = |sshd: u64| connections[&(sshd + 5)].account;
    assert_eq!((state(10), state(20), state(30)), (Some(100_001), Some(100_002), None));
    let ended = |client: &TcpStream| {
        client.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        matches!(std::io::Read::read(&mut &*client, &mut [0]), Ok(0))
    };
    assert_eq!(clients.iter().map(ended).collect::<Vec<_>>(), [false, true, false]);
    assert!(admit(&mut connections, [10, 0, 0, 1].into()));
    assert!(processes_here());
}
fn processes_here() -> bool {
    let me = processes()[&std::process::id()];
    me == (nix::unistd::getuid().as_raw(), nix::unistd::getppid().as_raw() as u32)
}

/// Connections that arrive from an address until no more fit, or a hundred.
fn arrive(connections: &mut HashMap<u64, Connection>, last: u8, account: Option<u32>) -> usize {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let from: IpAddr = [10, 0, 0, last].into();
    let mut count = 0;
    while count < 100 && admit(connections, from) {
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let number = connections.len() as u64;
        connections.insert(number, Connection { socket, from, sshd: number as u32, account, ended: false });
        count += 1;
    }
    count
}
#[test]
fn one_address_does_not_take_all_the_places() {
    let mut connections = HashMap::new();
    assert_eq!(arrive(&mut connections, 1, None), STRANGERS_EACH);
    assert_eq!(arrive(&mut connections, 2, None), STRANGERS_EACH);
    // Enough wait to sign in. Whoever comes now is let in, and who came first has to go.
    assert!(admit(&mut connections, [10, 0, 0, 3].into()));
    let ended = |connections: &HashMap<u64, Connection>| {
        let mut ended = connections.iter().filter(|(_, one)| one.ended).map(|(number, _)| *number).collect::<Vec<_>>();
        ended.sort_unstable();
        ended
    };
    assert_eq!(ended(&connections).len(), 1);
    assert_eq!(network("fd00::1:2:3:4".parse().unwrap()), "fd00::".parse::<IpAddr>().unwrap());
    let mut connections = HashMap::new();
    let one = Some(100_001);
    assert_eq!(
        [1, 2, 3].map(|last| arrive(&mut connections, last, one)),
        [CONNECTIONS_EACH, CONNECTIONS_EACH, CONNECTIONS - 2 * CONNECTIONS_EACH]
    );
    // All of them belong to one account, and that is too many.
    assert_eq!(look_after(&mut connections, &HashMap::new(), &HashSet::from([100_001])), Vec::<u32>::new());
    assert_eq!(ended(&connections), (CONNECTIONS_EACH as u64..CONNECTIONS as u64).collect::<Vec<_>>());
}

#[test]
fn one_account_does_not_keep_the_others_waiting() {
    let supervisor = supervisor(Path::new("/bin/true"));
    let places = std::iter::from_fn(|| Place::take(&supervisor, 100_001)).take(100).collect::<Vec<_>>();
    assert_eq!(places.len(), WAITING_EACH);
    assert!(Place::take(&supervisor, 100_002).is_some());
    drop(places);
    assert!(locked(&supervisor.waiting).is_empty());
}

#[test]
fn settings_offer_files_and_nothing_else() {
    let text = settings(Path::new("/keys"));
    for line in [
        "ForceCommand sftp-attach",
        "DisableForwarding yes",
        "PermitTTY no",
        "PermitRootLogin no",
        "HostKey /keys/ssh_host_rsa_key",
        "AuthorizedKeysFile /etc/ssh/keys/%u",
    ] {
        assert!(text.lines().any(|one| one == line), "{line}");
    }
    assert!(!text.contains("Include") && !text.contains("Match"));
}
