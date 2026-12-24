//! Folders shared over NFS: which computers may use which folder.
//!
//! Made for Linux computers, servers and players at home. NFS has no sign-in, so an administrator
//! names the addresses of the computers, and only the shared folder and team folders can be shared:
//! nobody opens somebody else's own files to a whole computer.
//!
//! The server runs in its own container without the database (`nfs_server.rs`). As for the network
//! drive (`smb.rs`), it learns everything from one file, `nfs.json`, and answers with `status.json`.
use crate::{auth, config::Config, control, db, files, lifecycle, security, smb};
use anyhow::{Context, Result, bail};
use ipnet::IpNet;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    net::{IpAddr, Ipv6Addr},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

pub const FEATURE: &str = "nfs";
/// The server reports at least this often.
pub const STATUS_MAX_AGE: i64 = 90;
const MOST_CLIENTS: usize = 32;

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    v: u8,
    /// Whether the server answers at all.
    pub network: bool,
    pub exports: Vec<Shared>,
}
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Shared {
    /// Part of every file handle, so it must stay the same: 16 hexadecimal digits.
    id: String,
    /// What a computer mounts, without the slash.
    pub name: String,
    /// Below the data folder, always `shared` or inside `teams`.
    pub path: String,
    clients: Vec<String>,
    pub write: bool,
    pub any_port: bool,
}
impl Shared {
    pub fn number(&self) -> u64 {
        u64::from_str_radix(&self.id, 16).unwrap_or(0)
    }
    pub fn nets(&self) -> Vec<IpNet> {
        self.clients.iter().filter_map(|text| client(text).ok()).collect()
    }
}
impl Access {
    /// Reads the file. The server believes nothing in it that shNAS would not have written.
    pub fn checked(raw: &[u8]) -> Option<Self> {
        let mut access = serde_json::from_slice::<Self>(raw).ok().filter(|access| access.v == 1)?;
        let (mut ids, mut names) = (BTreeSet::new(), BTreeSet::new());
        // One folder that is not as it should be does not take the others with it.
        access.exports.retain(|one| {
            let fine = place(&one.path)
                && one.id.len() == 16
                && one.number() != 0
                && one.name == plain(&one.name)
                && !one.clients.is_empty()
                && one.clients.iter().all(|text| client(text).is_ok())
                && ids.insert(one.number())
                && names.insert(one.name.to_lowercase());
            if !fine {
                eprintln!("nfs: a shared folder is left out, its entry is not valid");
            }
            fine
        });
        Some(access)
    }
}

/// `shared`, a team folder, or one on a storage pool, which is a few folders deeper.
pub(crate) fn place(path: &str) -> bool {
    let mut parts = Path::new(path).components();
    let below = |part: Component| matches!(part, Component::Normal(name) if !name.as_encoded_bytes().starts_with(b"."));
    path == "shared"
        || parts.next() == Some(Component::Normal("teams".as_ref()))
            && (1..=4).contains(&parts.clone().count())
            && parts.all(below)
}

pub fn directory() -> PathBuf {
    std::env::var_os("NAS_NFS_CONTROL").map(PathBuf::from).unwrap_or_else(|| "/run/shnas-nfs".into())
}

/// Addresses of a home network, a VPN such as Tailscale, or this machine. The same as for SMB.
fn private_nets() -> [IpNet; 9] {
    [
        "10.0.0.0/8",
        "172.16.0.0/12",
        "192.168.0.0/16",
        "169.254.0.0/16",
        "100.64.0.0/10",
        "127.0.0.0/8",
        "fc00::/7",
        "fe80::/10",
        "::1/128",
    ]
    .map(|text| text.parse().expect("a fixed network"))
}
pub fn private(ip: IpAddr) -> bool {
    private_nets().iter().any(|net| net.contains(&ip.to_canonical()))
}
/// One address or a network, all of it private.
fn client(text: &str) -> Result<IpNet> {
    let net = match text.parse::<IpAddr>() {
        Ok(ip) => IpNet::from(ip.to_canonical()),
        Err(_) => text.parse::<IpNet>().ok().context("invalid-nfs-client")?.trunc(),
    };
    let mapped =
        matches!(net, IpNet::V6(v6) if v6.addr() == Ipv6Addr::UNSPECIFIED || v6.addr().to_ipv4_mapped().is_some());
    if mapped || !private_nets().iter().any(|home| home.contains(&net)) {
        bail!("invalid-nfs-client")
    }
    Ok(net)
}

/// A name that can be typed after `mount` without quotes.
pub(crate) fn plain(name: &str) -> String {
    let name = name
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' })
        .take(60)
        .collect::<String>();
    if name.trim_matches(['.', '_']).is_empty() { "folder".into() } else { name }
}

struct Row {
    namespace: String,
    id: String,
    /// Given when the folder was shared. It stays when folders are renamed or deleted, so nobody
    /// mounts another folder than before under the same name.
    name: String,
    clients: Vec<String>,
    write: bool,
    any_port: bool,
}
/// A name to mount that no other folder has. Names that differ only in case count as the same.
fn free_mount(name: &str, taken: &mut BTreeSet<String>) -> String {
    let first = plain(name);
    let short = first.chars().take(54).collect::<String>();
    let mut mount = first;
    let mut number = 2;
    while !taken.insert(mount.to_lowercase()) {
        mount = format!("{short}_{number}");
        number += 1;
    }
    mount
}
fn rows(conn: &Connection) -> Result<Vec<Row>> {
    Ok(conn
        .prepare("SELECT namespace,id,clients,write,any_port,name FROM nfs_exports ORDER BY created,namespace")?
        .query_map([], |r| {
            Ok(Row {
                namespace: r.get(0)?,
                id: r.get(1)?,
                clients: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default(),
                write: r.get(3)?,
                any_port: r.get(4)?,
                name: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}
/// Every folder that can be shared: namespace, name as people know it, name to mount, space limit.
fn folders(conn: &Connection) -> Result<Vec<(String, String, String, i64)>> {
    let given = rows(conn)?.into_iter().map(|row| (row.namespace, row.name)).collect::<HashMap<_, _>>();
    let mut taken = given.values().map(|name| name.to_lowercase()).collect::<BTreeSet<_>>();
    taken.insert("shared".into());
    let mut out = vec![(
        "shared".to_owned(),
        "shared".to_owned(),
        "shared".to_owned(),
        files::shared_quota_limit_with_connection(conn)? as i64,
    )];
    let teams = conn
        .prepare("SELECT id,name,quota_bytes FROM team_folders ORDER BY created,id")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, name, quota) in teams {
        let scope = format!("team:{id}");
        let mount = given.get(&scope).cloned().unwrap_or_else(|| free_mount(&name, &mut taken));
        out.push((scope, name, mount, quota));
    }
    Ok(out)
}

fn access(conn: &Connection, config: &Config) -> Result<Access> {
    let network = control::feature_enabled(config, FEATURE)?;
    let mut exports = Vec::new();
    if network {
        let folders = folders(conn)?;
        let stopped = lifecycle::is_read_only(config);
        for row in rows(conn)? {
            let Some((_, _, name, quota)) = folders.iter().find(|folder| folder.0 == row.namespace) else { continue };
            let Some(path) = smb::location(conn, config, &row.namespace) else { continue };
            exports.push(Shared {
                id: row.id,
                name: name.clone(),
                path,
                clients: row.clients,
                // As for SMB, a full folder can only be read: a single file cannot be refused.
                write: row.write && !stopped && !smb::full(config, &row.namespace, *quota),
                any_port: row.any_port,
            });
        }
    }
    Ok(Access { v: 1, network, exports })
}

/// Keeps a file for a server without the database in step with it. A change arrives within two seconds.
pub(crate) fn keep_file(
    config: &Config,
    directory: &Path,
    name: &str,
    text: impl Fn(&Connection) -> Result<String>,
) -> Result<()> {
    if !directory.is_dir() {
        return Ok(());
    }
    let conn = db::open_readonly(&config.db)?;
    let (mut seen, mut written, mut checked) = (None, String::new(), Instant::now());
    loop {
        // Costs next to nothing while no one writes to the database.
        let version = conn.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))?;
        // Space used and folders on other disks change without a word in the database.
        if seen != Some(version) || checked.elapsed() >= Duration::from_secs(60) {
            checked = Instant::now();
            let text = text(&conn)?;
            if text != written {
                smb::publish(directory, name, &text).context("settings-publish-failed")?;
                written = text;
            }
            seen = Some(version);
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}
pub fn keep_published(config: &Config) -> Result<()> {
    keep_file(config, &directory(), "nfs.json", |conn| Ok(serde_json::to_string(&access(conn, config)?)?))
}

/// What such a server said about itself last.
pub(crate) fn server_status(directory: &Path) -> Value {
    let server = smb::recent_report(&directory.join("status.json"));
    let told = |name: &str| server.as_ref().map_or(Value::Null, |value| value[name].clone());
    json!({"running":server.is_some(),"listening":told("listening") == json!(true),
        "problem":told("problem").as_str().unwrap_or(""),
        "addresses":Some(told("addresses")).filter(Value::is_array).unwrap_or_else(|| json!([]))})
}

/// What the administrator sees.
pub fn status(conn: &Connection, config: &Config) -> Result<Value> {
    let rows = rows(conn)?;
    let folders = folders(conn)?
        .into_iter()
        .map(|(scope, name, mount, _)| {
            let row = rows.iter().find(|row| row.namespace == scope);
            json!({"scope":scope,"name":name,"mount":format!("/{mount}"),"shared":row.is_some(),
                "clients":row.map(|row| row.clients.clone()).unwrap_or_default(),
                "write":row.is_some_and(|row| row.write),"any_port":row.is_some_and(|row| row.any_port),
                "available":smb::location(conn, config, &scope).is_some_and(|path| place(&path))})
        })
        .collect::<Vec<_>>();
    let mut value = server_status(&directory());
    value["v"] = json!(1);
    value["enabled"] = json!(control::feature_enabled(config, FEATURE)?);
    value["installed"] = json!(crate::components::has("nfs"));
    value["folders"] = json!(folders);
    Ok(value)
}

/// Shares a folder with the named computers, or stops sharing it. The caller has checked who asks.
pub fn save(tx: &Connection, user_id: &str, body: &Value) -> Result<()> {
    let scope = body["scope"].as_str().context("invalid-nfs-share")?;
    if body["remove"].as_bool().unwrap_or(false) {
        tx.execute("DELETE FROM nfs_exports WHERE namespace=?", params![scope])?;
        return Ok(());
    }
    let folders = folders(tx)?;
    let (_, _, name, _) = folders.iter().find(|folder| folder.0 == scope).context("invalid-nfs-share")?;
    let asked = body["clients"].as_array().filter(|all| !all.is_empty() && all.len() <= MOST_CLIENTS);
    let clients = asked
        .context("invalid-nfs-client")?
        .iter()
        .map(|text| {
            let net = client(text.as_str().context("invalid-nfs-client")?.trim())?;
            // One address reads better without its length.
            Ok(if net.prefix_len() == net.max_prefix_len() { net.addr().to_string() } else { net.to_string() })
        })
        .collect::<Result<BTreeSet<_>>>()?;
    let write = body["write"].as_bool().context("invalid-nfs-share")?;
    let any_port = body["any_port"].as_bool().unwrap_or(false);
    let known = tx
        .query_row("SELECT id FROM nfs_exports WHERE namespace=?", params![scope], |r| r.get::<_, String>(0))
        .optional()?;
    let id = known.unwrap_or_else(|| hex::encode(&security::sha256(security::random_token(32).as_bytes())[..8]));
    tx.execute(
        "INSERT INTO nfs_exports(namespace,id,clients,write,any_port,created,updated_by,name) VALUES(?,?,?,?,?,?,?,?)
         ON CONFLICT(namespace) DO UPDATE SET clients=excluded.clients,write=excluded.write,any_port=excluded.any_port,updated_by=excluded.updated_by",
        params![scope, id, serde_json::to_string(&clients)?, write, any_port, auth::now(), user_id, name],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Config, Connection) {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        db::initialize(&config).unwrap();
        let conn = Connection::open(&config.db).unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES('boss','boss','admin','x',0,'active',1,0,0);
            INSERT INTO team_folders(id,name,storage,created_by,created) VALUES('t1','가족 사진','t1','boss',1),('t2','가족/사진','t2','boss',2);").unwrap();
        std::fs::create_dir_all(config.root.join("shared")).unwrap();
        std::fs::create_dir_all(config.root.join("teams/t1")).unwrap();
        std::fs::create_dir_all(config.root.join("teams/t2")).unwrap();
        (temp, config, conn)
    }

    #[test]
    fn only_private_addresses_can_be_named() {
        for good in
            ["192.168.0.10", "192.168.0.0/24", "10.0.0.0/8", "100.100.1.2", "fd00::1", "fd12:3456::/48", "127.0.0.1"]
        {
            assert!(client(good).is_ok(), "{good}");
        }
        for bad in [
            "0.0.0.0/0",
            "::/0",
            "8.8.8.8",
            "192.0.0.0/8",
            "10.0.0.0/7",
            "2001:db8::1",
            "::ffff:8.8.8.8",
            "::ffff:0:0/96",
            "*",
            "nas",
            "",
        ] {
            assert!(client(bad).is_err(), "{bad}");
        }
        assert_eq!(client("::ffff:192.168.0.1").unwrap(), client("192.168.0.1").unwrap());
        assert_eq!(client("192.168.0.77/24").unwrap().to_string(), "192.168.0.0/24");
        assert!(private("::ffff:192.168.1.1".parse().unwrap()) && !private("::ffff:1.1.1.1".parse().unwrap()));
    }

    #[test]
    fn a_shared_folder_arrives_in_the_file_with_a_name_of_its_own_and_an_id_that_stays() {
        let (_temp, config, conn) = fixture();
        let share = |body: Value| save(&conn, "boss", &body);
        share(json!({"scope":"team:t1","clients":["192.168.0.5","192.168.0.5"],"write":true})).unwrap();
        share(json!({"scope":"team:t2","clients":["192.168.0.0/24"],"write":false,"any_port":true})).unwrap();
        assert!(access(&conn, &config).unwrap().exports.is_empty(), "nothing while the feature is off");
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='nfs'", []).unwrap();
        let first = access(&conn, &config).unwrap();
        assert_eq!(first.exports.iter().map(|one| one.name.as_str()).collect::<Vec<_>>(), ["가족_사진", "가족_사진_2"]);
        assert_eq!((first.exports[0].path.as_str(), first.exports[0].write), ("teams/t1", true));
        assert_eq!(first.exports[0].clients, ["192.168.0.5"]);
        assert_eq!(Access::checked(serde_json::to_string(&first).unwrap().as_bytes()), Some(first.clone()));
        share(json!({"scope":"team:t1","clients":["192.168.0.6"],"write":false})).unwrap();
        let second = access(&conn, &config).unwrap();
        assert_eq!(first.exports[0].id, second.exports[0].id);
        assert!(!second.exports[0].write);
        conn.execute("DELETE FROM team_folders WHERE id='t1'", []).unwrap();
        assert_eq!(rows(&conn).unwrap().len(), 1, "a deleted folder is not shared any more");
        conn.execute("UPDATE team_folders SET name='여행' WHERE id='t2'", []).unwrap();
        assert_eq!(access(&conn, &config).unwrap().exports[0].name, "가족_사진_2", "what is mounted stays");
        share(json!({"scope":"team:t2","remove":true})).unwrap();
        assert!(access(&conn, &config).unwrap().exports.is_empty());
    }

    #[test]
    fn homes_unknown_folders_and_missing_computers_are_refused() {
        let (_temp, _config, conn) = fixture();
        for body in [
            json!({"scope":"home:boss","clients":["10.0.0.1"],"write":true}),
            json!({"scope":"team:none","clients":["10.0.0.1"],"write":true}),
            json!({"scope":"shared","clients":[],"write":true}),
            json!({"scope":"shared","write":true}),
            json!({"scope":"shared","clients":["10.0.0.1"]}),
            json!({"scope":"shared","clients":["1.1.1.1"],"write":true}),
        ] {
            assert!(save(&conn, "boss", &body).is_err(), "{body}");
        }
    }

    #[test]
    fn the_server_accepts_only_the_exact_form_of_the_file() {
        let good = json!({"v":1,"network":true,"exports":[{"id":"00000000000000ff","name":"shared","path":"shared","clients":["10.0.0.0/8"],"write":true,"any_port":false}]});
        assert!(Access::checked(good.to_string().as_bytes()).is_some());
        for (place, value) in [
            ("path", json!("homes/boss")),
            ("path", json!("teams")),
            ("path", json!("teams/../homes")),
            ("path", json!("/shared")),
            ("path", json!("teams/a/../../homes")),
            ("path", json!("teams/a/b/c/d/e")),
            ("path", json!("teams/.a")),
            ("path", json!("")),
            ("name", json!("a/b")),
            ("name", json!("")),
            ("clients", json!([])),
            ("clients", json!(["0.0.0.0/0"])),
            ("id", json!("ff")),
            ("id", json!("0000000000000000")),
        ] {
            let (mut bad, mut other) = (good.clone(), good["exports"][0].clone());
            bad["exports"][0][place] = value.clone();
            (other["id"], other["name"]) = (json!("00000000000000ee"), json!("other"));
            other["path"] = json!("teams/pool-1/t1");
            bad["exports"].as_array_mut().unwrap().push(other);
            let left = Access::checked(bad.to_string().as_bytes()).unwrap().exports;
            assert_eq!(left.len(), 1, "{place}={value}");
            assert_eq!(left[0].path, "teams/pool-1/t1", "the other folder stays");
        }
        let mut unknown = good.clone();
        unknown["exports"][0]["more"] = json!(1);
        assert!(Access::checked(unknown.to_string().as_bytes()).is_none());
        let mut twice = good.clone();
        twice["exports"] = json!([good["exports"][0], good["exports"][0]]);
        assert_eq!(Access::checked(twice.to_string().as_bytes()).unwrap().exports.len(), 1);
    }

    #[test]
    fn long_and_similar_names_never_become_the_same() {
        let mut taken = BTreeSet::new();
        let long = "가".repeat(80);
        let names = ["a b", "a/b", "a_b_2", "A_B", &long, &long, "..", "__"].map(|name| free_mount(name, &mut taken));
        assert_eq!(
            names.iter().map(|name| name.to_lowercase()).collect::<BTreeSet<_>>().len(),
            names.len(),
            "{names:?}"
        );
        assert!(names.iter().all(|name| *name == plain(name)), "{names:?}");
    }
}
