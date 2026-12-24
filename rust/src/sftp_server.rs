//! The SFTP server, a program of its own without the database or the keys.
//!
//! The way in is OpenSSH: it does the encryption and checks the password. This supervisor owns the port
//! and starts one sshd for each connection from a private address, with settings and accounts that exist
//! only in this container. It knows only the file `access.json` that shNAS writes (`sftp.rs`).
//!
//! Every account has a user id of its own that owns no file. Whatever somebody asks for after signing in,
//! sshd starts `attach` with that id (`sftp_session.rs`), which passes the connection back to here, and
//! here a confined worker is started for it. The user id, which the kernel tells us, says who it is.
//!
//! A new password gives a new user id, and so does a key that was taken back. A process with an id that is not in use any more ends with its
//! connection within a second, so what was opened with either of them ends.
use crate::{
    nfs, nfs_server,
    sftp::{self, Access, Account, Grant},
    sftp_rsync,
    sftp_session::{CONTROL, End, take_over},
};
use anyhow::{Context, Result, bail};
use base64::Engine;
use nix::{
    sys::{
        signal::{Signal, kill, killpg},
        socket::{getsockopt, sockopt::PeerCredentials},
        wait::{Id, WaitPidFlag, waitid},
    },
    unistd::Pid,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, OpenOptions},
    io::Write,
    net::{IpAddr, Ipv6Addr, Shutdown, TcpStream},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::{
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, task::JoinSet};

const PORT: u16 = 2222;
const SSHD: &str = "/usr/sbin/sshd";
const SETTINGS: &str = "/etc/ssh/sshd_config";
/// User ids of accounts start here. Nothing on the disks belongs to them.
const FIRST: u32 = 100_000;
/// Where sshd looks for the keys of an account.
const KEYS_OF_PEOPLE: &str = "/etc/ssh/keys";
const GROUP: u32 = 99_999;
/// The owner of all files.
const NAS: u32 = 1000;
const CONNECTIONS: usize = 64;
/// rclone opens about a dozen at once.
const CONNECTIONS_EACH: usize = 24;
/// Connections nobody signed in to yet.
const STRANGERS: usize = 32;
const STRANGERS_EACH: usize = 16;
const WORKERS_EACH: usize = 16;
const WAITING_EACH: usize = 32;
/// Processes of one account: the parts of sshd and `attach` for all of its connections.
const PROCESSES_EACH: u64 = 160;
/// How long rsync may take to tidy up.
const PATIENCE: Duration = Duration::from_secs(4);

struct Known {
    id: u32,
    account: Account,
}
struct Working {
    account: String,
    process: Pid,
    rsync: bool,
    /// When it was asked to end.
    ending: Option<Instant>,
    /// Its end tells the worker to stop.
    control: UnixStream,
}
/// Accounts and sessions under one lock: a change of rights and the start of a session never miss each
/// other, and nobody waits for the other.
struct State {
    known: BTreeMap<String, Known>,
    working: HashMap<u64, Working>,
    last_id: u32,
}
struct Supervisor {
    data: PathBuf,
    program: PathBuf,
    /// For the settings of rsync, one file for each session.
    run: PathBuf,
    state: Mutex<State>,
    /// How many programs of an account are handing over a connection or waiting for its end.
    waiting: Mutex<HashMap<u32, usize>>,
}
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
/// One of the places in `waiting`.
struct Place(Arc<Supervisor>, u32);
impl Place {
    fn take(supervisor: &Arc<Supervisor>, id: u32) -> Option<Self> {
        let mut waiting = locked(&supervisor.waiting);
        let all = waiting.values().sum::<usize>();
        let own = waiting.entry(id).or_insert(0);
        if all >= CONNECTIONS * 4 || *own >= WAITING_EACH {
            return None;
        }
        *own += 1;
        Some(Self(supervisor.clone(), id))
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        let mut waiting = locked(&self.0.waiting);
        if let Some(own) = waiting.get_mut(&self.1) {
            *own -= 1;
        }
        waiting.retain(|_, own| *own > 0);
    }
}

/// Whether something that was allowed is not any more.
fn lost(before: &Grant, now: &Grant) -> bool {
    before.keep_deleted != now.keep_deleted
        || before.folders.iter().any(|old| {
            !now.folders.iter().any(|new| (&new.name, &new.path) == (&old.name, &old.path) && (new.write || !old.write))
        })
}

/// Whether a way in was taken away. One more changes nothing for those who are already here.
fn shut(before: &Account, now: &Account) -> bool {
    !before.password.is_empty() && before.password != now.password
        || before.keys.iter().any(|key| !now.keys.contains(key))
}

impl State {
    /// Takes over what `access.json` says. Returns whether the accounts are others than before.
    fn take(&mut self, access: Access) -> bool {
        let mut before = std::mem::take(&mut self.known);
        let mut changed = false;
        for account in access.accounts.into_iter().filter(|_| access.on) {
            let name = account.name.clone();
            let id = match before.remove(&name) {
                Some(old) if !shut(&old.account, &account) => {
                    changed |= (&old.account.password, &old.account.keys) != (&account.password, &account.keys);
                    if lost(&old.account.grant, &account.grant) {
                        self.stop(&name);
                    } else if old.account.grant != account.grant {
                        self.tell_room(&name, &account.grant);
                    }
                    old.id
                }
                old => {
                    if let Some(old) = old {
                        self.stop(&old.account.name);
                    }
                    changed = true;
                    self.last_id += 1;
                    self.last_id
                }
            };
            self.known.insert(name, Known { id, account });
        }
        for gone in before.into_values() {
            changed = true;
            self.stop(&gone.account.name);
        }
        changed
    }
    /// Ends all sessions of an account.
    fn stop(&mut self, account: &str) {
        self.working.values_mut().filter(|one| one.account == account).for_each(Working::end);
    }
    fn tell_room(&self, account: &str, grant: &Grant) {
        let rooms = grant.folders.iter().map(|folder| (&folder.name, folder.room)).collect::<HashMap<_, _>>();
        let Ok(news) = serde_json::to_string(&rooms) else { return };
        for one in self.working.values().filter(|one| one.account == account) {
            let _ = writeln!(&one.control, "{news}");
        }
    }
    /// Sessions count for themselves what they write. This brings them back in step.
    fn tell_rooms(&self) {
        self.known.iter().for_each(|(name, known)| self.tell_room(name, &known.account.grant));
    }
}
impl Working {
    /// A worker that something else took over would not listen, so it is not asked. Only the one beside
    /// rsync hears of it first, as nobody else would remove a file that is half written.
    fn end(&mut self) {
        if self.rsync {
            self.ending.get_or_insert_with(Instant::now);
            let _ = self.control.shutdown(Shutdown::Both);
        } else {
            self.kill();
        }
    }
    fn kill(&self) {
        let _ = killpg(self.process, Signal::SIGKILL);
    }
    fn late(&self) -> bool {
        self.ending.is_some_and(|since| since.elapsed() > PATIENCE)
    }
}

impl Supervisor {
    /// What `attach` gets for an answer. Waits until the session is over.
    fn serve(&self, from: &UnixStream, id: u32) -> Result<End> {
        // It is sent at once, by a program of ours.
        from.set_read_timeout(Some(Duration::from_secs(5)))?;
        let refuse = |say: &str| Ok(End { exit: 1, say: say.into() });
        let (asked, streams) = take_over(from)?;
        let rsync = asked == sftp_rsync::ASKED;
        if rsync && sftp_rsync::state() != "ready" {
            return refuse("rsync needs Linux 6.2 or later on this server.");
        }
        if !rsync && asked != "shnas-sftp" {
            return refuse(if asked.starts_with("scp ") {
                "This server speaks SFTP only. Use a newer scp, or scp -s."
            } else if asked.starts_with("rsync ") {
                "For rsync, write two colons and the name of a folder: NAME@NAS::home/backup"
            } else {
                "This server offers SFTP and rsync only."
            });
        }
        let (ours, theirs) = UnixStream::pair()?;
        // A worker that does not read must not hold up the others.
        ours.set_nonblocking(true)?;
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let [input, output, errors] = streams.map(Stdio::from);
        let mut command = Command::new(&self.program);
        let settings = self.run.join(format!("rsync-{number}.conf"));
        if rsync {
            command.arg("rsync-worker").arg(&settings);
        } else {
            command.arg("sftp-worker");
        }
        command.stdin(input).stdout(output).stderr(errors).uid(NAS).gid(NAS).current_dir("/");
        command.process_group(0);
        command.env_clear().envs(std::env::vars().filter(|(name, _)| name.starts_with("MIMALLOC_")));
        let theirs = OwnedFd::from(theirs);
        let raw = theirs.as_raw_fd();
        // SAFETY: only calls that are allowed between fork and exec. `raw` is open until the start is over.
        unsafe {
            command.pre_exec(move || {
                let done = if raw == CONTROL { libc::fcntl(raw, libc::F_SETFD, 0) } else { libc::dup2(raw, CONTROL) };
                if done < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
            });
        }
        let mut child = {
            // What the account may do is looked up only now, together with the entry: whatever is taken
            // away from here on finds this worker.
            let mut state = locked(&self.state);
            let Some(known) = state.known.values().find(|known| known.id == id) else {
                return refuse("This sign-in is not valid any more.");
            };
            let (name, mut grant) = (known.account.name.clone(), known.account.grant.clone());
            if state.working.values().filter(|one| one.account == name).count() >= WORKERS_EACH {
                return refuse("Too many connections of this account.");
            }
            for folder in &mut grant.folders {
                folder.path = self.data.join(&folder.path).to_string_lossy().into_owned();
            }
            writeln!(&ours, "{}", serde_json::to_string(&grant)?)?;
            if rsync {
                put(&settings, 0o644, &sftp_rsync::settings(&grant))?;
            }
            let child = command.spawn().context("worker-not-started")?;
            let process = Pid::from_raw(child.id() as i32);
            state.working.insert(number, Working { account: name, process, rsync, ending: None, control: ours });
            child
        };
        // Our copies of the client's input and output, or it would never see their end.
        drop((command, theirs));
        // The number of the process stays taken until the entry is gone, so `stop` meets nobody else.
        let process = Pid::from_raw(child.id() as i32);
        while waitid(Id::Pid(process), WaitPidFlag::WEXITED | WaitPidFlag::WNOWAIT) == Err(nix::errno::Errno::EINTR) {}
        if let Some(worker) = locked(&self.state).working.remove(&number) {
            worker.kill(); // and whatever it may have left behind
        }
        let ended = child.wait()?;
        if rsync {
            let _ = fs::remove_file(&settings);
        }
        Ok(match ended.code() {
            Some(exit) => End { exit, say: String::new() },
            None => End { exit: 1, say: "The session was ended: access to a folder has changed.".into() },
        })
    }
    /// Before this program ends: whatever is under way is told, and has a moment to tidy up.
    async fn finish(&self) {
        locked(&self.state).working.values_mut().for_each(Working::end);
        let begin = Instant::now();
        while !locked(&self.state).working.is_empty() && begin.elapsed() < PATIENCE {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    fn listen(self: &Arc<Self>, at: &Path) -> Result<()> {
        let _ = fs::remove_file(at);
        let listener = UnixListener::bind(at)?;
        // Every account may ask. Who it is says the kernel.
        fs::set_permissions(at, fs::Permissions::from_mode(0o666))?;
        let supervisor = self.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                let Ok(id) = getsockopt(&stream, PeerCredentials).map(|who| who.uid()) else { continue };
                if !locked(&supervisor.state).known.values().any(|known| known.id == id) {
                    continue;
                }
                let Some(place) = Place::take(&supervisor, id) else { continue };
                // Without a thread to spare, this one connection ends.
                let _ = std::thread::Builder::new().spawn(move || {
                    let Place(supervisor, id) = &place;
                    let end = supervisor.serve(&stream, *id).unwrap_or_else(|error| {
                        eprintln!("sftp: a session failed: {error:#}");
                        End { exit: 1, say: "The session could not be started.".into() }
                    });
                    let _ = writeln!(&stream, "{}", serde_json::to_string(&end).unwrap_or_default());
                });
            }
        });
        Ok(())
    }
}

/// `shadow`, `passwd` and `group` of the container. It has no other accounts than these. In this order: a
/// new password with the old user id is of no use, but the old password with the new id would be.
fn accounts(known: &BTreeMap<String, Known>) -> [(&'static str, u32, String); 3] {
    let mut passwd =
        format!("_root:x:0:0::/:/bin/false\nsshd:x:22:22::/var/empty:/bin/false\n_nas:x:{NAS}:{NAS}::/:/bin/false\n");
    let mut shadow = "_root:!::0:::::\nsshd:!::0:::::\n_nas:!::0:::::\n".to_owned();
    for (name, one) in known {
        passwd += &format!("{name}:x:{}:{GROUP}::/var/empty:/usr/local/bin/shnas\n", one.id);
        // No password fits `*`, but unlike `!` it does not lock the account for keys.
        let password = if one.account.password.is_empty() { "*" } else { &one.account.password };
        shadow += &format!("{name}:{password}::0:::::\n");
    }
    let group = format!("_root:x:0:\nsshd:x:22:\n_nas:x:{NAS}:\nsftp:x:{GROUP}:\n");
    [("shadow", 0o600, shadow), ("passwd", 0o644, passwd), ("group", 0o644, group)]
}
/// The keys of everybody, a file for each account. They are public, and sshd reads them as that person.
fn write_keys(directory: &Path, known: &BTreeMap<String, Known>) -> Result<()> {
    fs::create_dir_all(directory)?;
    for (name, one) in known {
        // `restrict` turns off everything a key could allow, now and in later versions of OpenSSH.
        let lines = one.account.keys.iter().map(|key| format!("restrict {key}\n")).collect::<String>();
        put(&directory.join(name), 0o644, &lines)?;
    }
    for file in fs::read_dir(directory)?.flatten() {
        if file.file_name().to_str().is_none_or(|name| !known.contains_key(name)) {
            fs::remove_file(file.path())?;
        }
    }
    Ok(())
}
fn settings(keys: &Path) -> String {
    let keys = KEYS.map(|(name, _)| format!("HostKey {}\n", key_file(keys, name).display())).concat();
    // `ForceCommand` is what makes this server one for files: nobody gets a shell or a way into the
    // network, whatever they ask for. The other lines say the same once more.
    let people = format!("AuthorizedKeysFile {KEYS_OF_PEOPLE}/%u\n");
    // An agent offers all of its keys before the password comes up, and each counts as a try.
    keys + &people
        + "\
PasswordAuthentication yes
PubkeyAuthentication yes
KbdInteractiveAuthentication no
HostbasedAuthentication no
PermitEmptyPasswords no
PermitRootLogin no
AllowGroups sftp
StrictModes yes
LoginGraceTime 30
MaxAuthTries 12
MaxSessions 4
UnusedConnectionTimeout 60
ClientAliveInterval 60
ClientAliveCountMax 3
DisableForwarding yes
AllowTcpForwarding no
AllowStreamLocalForwarding no
AllowAgentForwarding no
X11Forwarding no
PermitTunnel no
PermitTTY no
PermitUserRC no
PermitUserEnvironment no
UseDNS no
Compression no
PrintMotd no
PidFile none
LogLevel INFO
Subsystem sftp shnas-sftp
ForceCommand sftp-attach
"
}
/// In one step: sshd may be reading the old one.
fn put(path: &Path, mode: u32, text: &str) -> Result<()> {
    // No account begins with a dot, so this is nobody's file.
    let staged =
        path.with_file_name(format!(".{}.new", path.file_name().and_then(|name| name.to_str()).unwrap_or_default()));
    let _ = fs::remove_file(&staged);
    let mut file = OpenOptions::new().write(true).create_new(true).mode(mode).open(&staged)?;
    file.write_all(text.as_bytes())?;
    fs::set_permissions(&staged, fs::Permissions::from_mode(mode))?;
    fs::rename(&staged, path)?;
    Ok(())
}

/// All three from the first day: programs keep the kind they saw first, and one that came later would
/// look like another server to them.
const KEYS: [(&str, &str); 3] = [("ed25519", "256"), ("ecdsa", "256"), ("rsa", "3072")];
fn key_file(directory: &Path, kind: &str) -> PathBuf {
    directory.join(format!("ssh_host_{kind}_key"))
}
/// Makes the keys of this server once and returns what people compare: kind and fingerprint.
fn host_keys(directory: &Path) -> Result<Vec<Value>> {
    KEYS.into_iter()
        .map(|(kind, bits)| {
            let file = key_file(directory, kind);
            let public = |file: &Path| PathBuf::from(format!("{}.pub", file.display()));
            if !file.exists() {
                let staged = directory.join(format!("{kind}.new"));
                let (_, _) = (fs::remove_file(&staged), fs::remove_file(public(&staged)));
                let made = Command::new("ssh-keygen")
                    .args(["-q", "-t", kind, "-b", bits, "-N", "", "-C", "", "-f"])
                    .arg(&staged)
                    .stdin(Stdio::null())
                    .status()?;
                if !made.success() {
                    bail!("host-key-not-made")
                }
                // The key itself last: it says that both are there.
                fs::rename(public(&staged), public(&file))?;
                fs::rename(&staged, &file)?;
            }
            let text = fs::read_to_string(public(&file))?;
            let key = text.split_whitespace().nth(1).context("host-key-not-valid")?;
            let key = base64::engine::general_purpose::STANDARD.decode(key).context("host-key-not-valid")?;
            let sha256 = base64::engine::general_purpose::STANDARD_NO_PAD.encode(crate::security::sha256(&key));
            Ok(json!({"type":kind.to_uppercase(),"sha256":sha256}))
        })
        .collect()
}

/// One connection and the sshd that serves it.
struct Connection {
    /// Ending this ends the connection for every process that has it.
    socket: TcpStream,
    from: IpAddr,
    sshd: u32,
    /// The user id of whoever signed in.
    account: Option<u32>,
    /// Its place was given to somebody else.
    ended: bool,
}
impl Connection {
    fn end(&mut self) {
        self.ended = true;
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}
/// The user id and the parent of a process of this container.
fn process(number: u32) -> Option<(u32, u32)> {
    let text = fs::read_to_string(format!("/proc/{number}/status")).ok()?;
    let field = |name: &str| {
        let line = text.lines().find_map(|line| line.strip_prefix(name))?;
        line.split_whitespace().next()?.parse::<u32>().ok()
    };
    Some((field("Uid:")?, field("PPid:")?))
}
pub fn processes() -> HashMap<u32, (u32, u32)> {
    let entries = fs::read_dir("/proc").into_iter().flatten().flatten();
    let numbers = entries.filter_map(|entry| entry.file_name().to_str()?.parse().ok());
    numbers.filter_map(|number| Some((number, process(number)?))).collect()
}
/// Notes who signed in, and ends connections of accounts that are not there any more, and those that are
/// too many for one account. Returns the processes that have to go: those of such accounts, and those
/// without a connection.
fn look_after(
    connections: &mut HashMap<u64, Connection>,
    processes: &HashMap<u32, (u32, u32)>,
    ids: &HashSet<u32>,
) -> Vec<u32> {
    let numbers = connections.iter().map(|(number, one)| (one.sshd, *number)).collect::<HashMap<_, _>>();
    let mut stray = Vec::new();
    for (process, (id, _)) in processes.iter().filter(|(_, (id, _))| *id >= FIRST) {
        let mut at = Some(*process);
        let mut found = None;
        for _ in 0..32 {
            let Some(here) = at else { break };
            found = numbers.get(&here);
            if found.is_some() {
                break;
            }
            at = processes.get(&here).map(|(_, parent)| *parent);
        }
        if let Some(connection) = found.and_then(|number| connections.get_mut(number)) {
            connection.account = Some(*id);
            if ids.contains(id) {
                continue;
            }
            connection.end();
        }
        stray.push(*process);
    }
    let mut each = HashMap::<u32, usize>::new();
    let mut numbers = connections.keys().copied().collect::<Vec<_>>();
    numbers.sort_unstable();
    for number in numbers {
        let Some(connection) = connections.get_mut(&number) else { continue };
        let Some(count) = connection.account.map(|id| each.entry(id).or_insert(0)) else { continue };
        *count += 1;
        if *count > CONNECTIONS_EACH {
            connection.end();
        }
    }
    stray
}
/// Whether one more connection from this address fits. When too many wait to sign in, one of the network
/// that has the most of them makes room, so a flood pushes out itself and not the others.
fn admit(connections: &mut HashMap<u64, Connection>, from: IpAddr) -> bool {
    let waits = |one: &Connection| one.account.is_none() && !one.ended;
    let here = || connections.values().filter(|one| one.from == from);
    if connections.len() >= CONNECTIONS
        || here().count() >= CONNECTIONS_EACH
        || here().filter(|one| waits(one)).count() >= STRANGERS_EACH
    {
        return false;
    }
    let mut networks = HashMap::<IpAddr, Vec<u64>>::new();
    for (number, one) in connections.iter().filter(|(_, one)| waits(one)) {
        networks.entry(network(one.from)).or_default().push(*number);
    }
    if networks.values().map(Vec::len).sum::<usize>() >= STRANGERS
        && let Some(longest) = networks.into_values().max_by_key(Vec::len).and_then(|numbers| numbers.into_iter().min())
        && let Some(connection) = connections.get_mut(&longest)
    {
        connection.end();
    }
    true
}
/// A computer can give itself as many addresses of its IPv6 network as it likes.
fn network(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V4(_) => address,
        IpAddr::V6(address) => Ipv6Addr::from(u128::from(address) >> 64 << 64).into(),
    }
}
/// Hands a connection to an sshd of its own.
fn greet(stream: tokio::net::TcpStream, from: IpAddr) -> Result<(tokio::process::Child, Connection)> {
    stream.set_nodelay(true)?;
    let socket = stream.into_std()?;
    // sshd expects a stream that waits.
    socket.set_nonblocking(false)?;
    let mut command = tokio::process::Command::new(SSHD);
    command
        .args(["-i", "-e", "-f", SETTINGS])
        .env_clear()
        .stdin(Stdio::from(OwnedFd::from(socket.try_clone()?)))
        .stdout(Stdio::from(OwnedFd::from(socket.try_clone()?)));
    // Counts for each user id. The kernel does not hold root to it.
    // SAFETY: one call that is allowed between fork and exec, with a structure of its own.
    unsafe {
        command.pre_exec(|| {
            let limit = libc::rlimit { rlim_cur: PROCESSES_EACH, rlim_max: PROCESSES_EACH };
            if libc::setrlimit(libc::RLIMIT_NPROC, &limit) < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
        });
    }
    let child = command.spawn()?;
    let sshd = child.id().context("sshd-ended")?;
    Ok((child, Connection { socket, from, sshd, account: None, ended: false }))
}

pub fn healthcheck() -> Result<()> {
    nfs_server::healthcheck(&sftp::status_directory())
}

pub async fn run() -> Result<()> {
    let variable = |name: &str, usual: &str| PathBuf::from(std::env::var_os(name).unwrap_or_else(|| usual.into()));
    let port = std::env::var("NAS_SFTP_PORT").ok().and_then(|value| value.parse().ok()).unwrap_or(PORT);
    let days = std::env::var("NAS_SMB_RECYCLE_DAYS").ok().and_then(|value| value.parse::<i64>().ok()).unwrap_or(30);
    let (keys, run) = (variable("NAS_SFTP_KEYS", "/var/lib/shnas-sftp"), variable("NAS_SFTP_RUN", "/run/sftp"));
    let (control, status) = (sftp::directory(), sftp::status_directory());
    let supervisor = Arc::new(Supervisor {
        data: variable("NAS_SFTP_DATA", "/shares"),
        program: std::env::current_exe()?,
        run: run.clone(),
        state: Mutex::new(State { known: BTreeMap::new(), working: HashMap::new(), last_id: FIRST }),
        waiting: Mutex::default(),
    });
    let etc = Path::new("/etc");
    let write_accounts = |supervisor: &Supervisor| -> Result<()> {
        let state = locked(&supervisor.state);
        // Before the new user ids, for the same reason as the passwords.
        write_keys(Path::new(KEYS_OF_PEOPLE), &state.known)?;
        for (name, mode, text) in accounts(&state.known) {
            put(&etc.join(name), mode, &text)?;
        }
        Ok(())
    };
    write_accounts(&supervisor)?;
    fs::create_dir_all(etc.join("ssh"))?;
    put(Path::new(SETTINGS), 0o644, &settings(&keys))?;
    let keys = host_keys(&keys)?;
    let tested = Command::new(SSHD).args(["-t", "-f", SETTINGS]).env_clear().status()?.success();
    supervisor.listen(&run.join("attach.sock"))?;

    let (mut seen, mut listener) = (None, None::<TcpListener>);
    let (mut serving, mut connections) = (JoinSet::<u64>::new(), HashMap::<u64, Connection>::new());
    // The number of a process can come back, this one does not.
    let (mut arrivals, mut quiet) = (0u64, true);
    let (mut told, mut reported, mut cleaned) = (None, Instant::now(), None::<Instant>);
    let mut in_step = Instant::now();
    let mut second = tokio::time::interval(Duration::from_secs(1));
    let mut end = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        let accepted = async {
            match &listener {
                Some(listener) => listener.accept().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = end.recv() => {
                supervisor.finish().await;
                return Ok(());
            }
            Some(ended) = serving.join_next(), if !serving.is_empty() => {
                if let Some(mut connection) = ended.ok().and_then(|number| connections.remove(&number)) {
                    connection.end(); // also for a process that may still have it
                }
                continue;
            }
            arrived = accepted => {
                let Ok((stream, from)) = arrived else {
                    // Out of descriptors, for example. Trying again at once would only burn time.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let from = from.ip().to_canonical();
                // Before a single byte is read: strangers from outside do not even meet sshd.
                if !nfs::private(from) || !admit(&mut connections, from) {
                    continue;
                }
                match greet(stream, from) {
                    Ok((mut child, connection)) => {
                        arrivals += 1;
                        quiet = false;
                        let number = arrivals;
                        connections.insert(number, connection);
                        serving.spawn(async move {
                            let _ = child.wait().await;
                            number
                        });
                    }
                    Err(error) => eprintln!("sftp: sshd not started: {error}"),
                }
                continue;
            }
            _ = second.tick() => {}
        }
        let file = control.join("access.json");
        let stamp = fs::metadata(&file).ok().map(|now| (now.ino(), now.mtime(), now.mtime_nsec(), now.len()));
        if stamp != seen {
            match fs::read(&file) {
                // Out of descriptors or memory, for example. That says nothing about who may come in.
                Err(error) if stamp.is_some() && error.kind() != std::io::ErrorKind::NotFound => {
                    eprintln!("sftp: access.json not read: {error}");
                }
                raw => {
                    seen = stamp;
                    // Anything but the exact form lets nobody in.
                    let access = raw.ok().and_then(|raw| Access::checked(&raw)).unwrap_or_default();
                    let changed = locked(&supervisor.state).take(access);
                    if changed {
                        write_accounts(&supervisor)?;
                    }
                }
            }
        }
        if in_step.elapsed() > Duration::from_secs(600) {
            in_step = Instant::now();
            locked(&supervisor.state).tell_rooms();
        }
        locked(&supervisor.state).working.values().filter(|one| one.late()).for_each(Working::kill);
        let ids = locked(&supervisor.state).known.values().map(|known| known.id).collect::<HashSet<_>>();
        if !quiet {
            let processes = processes();
            for stray in look_after(&mut connections, &processes, &ids) {
                // Looked at again: the number may belong to another one by now.
                if process(stray).is_some_and(|(id, _)| id >= FIRST) {
                    let _ = kill(Pid::from_raw(stray as i32), Signal::SIGKILL);
                }
            }
            quiet = connections.is_empty() && !processes.values().any(|(id, _)| *id >= FIRST);
        }
        let mut problem = "";
        if !tested {
            problem = "sshd-config";
        } else if ids.is_empty() {
            listener = None;
            connections.values_mut().for_each(Connection::end);
        } else if listener.is_none() {
            match TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)).await {
                Ok(bound) => listener = Some(bound),
                Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => problem = "port-in-use",
                Err(_) => match TcpListener::bind(("0.0.0.0", port)).await {
                    Ok(bound) => listener = Some(bound),
                    Err(error) => {
                        eprintln!("sftp: port {port} cannot be opened: {error}");
                        problem = "port-unavailable";
                    }
                },
            }
        }
        let now = Some((listener.is_some(), problem));
        if now != told || reported.elapsed() >= Duration::from_secs(30) {
            if nfs_server::replaced(&supervisor.data) {
                // Docker starts it again, and then it has the new folder.
                bail!("a folder was replaced on the host")
            }
            (told, reported) = (now, Instant::now());
            // Also before the port is open: the first password is made then, and shown only once.
            let more =
                json!({"port":port,"host_keys":keys,"addresses":nfs_server::addresses(),"rsync":sftp_rsync::state()});
            if let Err(error) = nfs_server::report(&status, listener.is_some(), problem, more) {
                eprintln!("sftp: status not written: {error}");
            }
        }
        if days > 0 && !ids.is_empty() && cleaned.is_none_or(|at| at.elapsed() > Duration::from_secs(86_400)) {
            cleaned = Some(Instant::now());
            let folders = locked(&supervisor.state)
                .known
                .values()
                .flat_map(|known| &known.account.grant.folders)
                .filter(|folder| folder.write)
                .map(|folder| supervisor.data.join(&folder.path))
                .collect::<HashSet<_>>();
            let mut command = Command::new(&supervisor.program);
            command.arg("sftp-clean").arg(days.to_string()).args(folders).uid(NAS).gid(NAS).env_clear();
            let _ = std::thread::Builder::new().spawn(move || drop(command.status()));
        }
    }
}

#[cfg(test)]
#[path = "sftp_server_tests.rs"]
mod tests;
