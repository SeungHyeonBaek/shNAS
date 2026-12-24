//! Network drive (SMB): who may open which folder.
//!
//! The SMB server runs in its own container and never sees the database or the keys. This module
//! writes one file for it, `access.json`, with the accounts and the folders each may read or
//! change. The server checks that file and builds its own settings from it
//! (`deploy/samba/network_drive.py`). It answers with `status.json`.
//!
//! People get a random password for this, separate from the one of the web page: SMB needs a
//! hash that works like the password itself, and nobody should have to store that of the account.
use crate::{auth, config::Config, files, namespace_move, nfs, security};
use anyhow::Result;
use md4::{Digest, Md4};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub const FEATURE: &str = "network_drive";
/// Names Windows, macOS or Samba use for something else.
const RESERVED: [&str; 7] = ["global", "homes", "printers", "print$", "ipc$", "admin$", "c$"];
/// The SMB server reports at least this often.
const STATUS_MAX_AGE: i64 = 90;

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Account {
    name: String,
    nt: String,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Share {
    name: String,
    /// Below the data folder, always inside `shared`, `homes` or `teams`.
    path: String,
    write: BTreeSet<String>,
    read: BTreeSet<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Access {
    v: u8,
    /// Whether computers in the home network may connect at all.
    network: bool,
    accounts: Vec<Account>,
    shares: Vec<Share>,
}
pub(crate) struct Person {
    pub id: String,
    pub name: String,
    pub admin: bool,
    pub quota: i64,
}
/// A folder and the ids of the people who may open it.
pub(crate) struct Folder {
    pub namespace: String,
    /// As people know it. Another folder may be called the same.
    pub name: String,
    /// Below the data folder, always inside `shared`, `homes` or `teams`. None while nobody can open it.
    pub path: Option<String>,
    pub quota: i64,
    pub write: BTreeSet<String>,
    pub read: BTreeSet<String>,
}

pub fn directory() -> PathBuf {
    std::env::var_os("NAS_SMB_CONTROL").map(PathBuf::from).unwrap_or_else(|| "/run/shnas-smb".into())
}

/// The form of a password SMB signs in with: MD4 of its UTF-16 text.
fn nt_hash(password: &str) -> String {
    let text = password.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
    hex::encode_upper(Md4::digest(text))
}
fn key(config: &Config) -> [u8; 32] {
    security::hmac_sha256(&config.secret, b"shnas/network-drive-password/v1")
}

/// Typed by hand on a television or another computer now and then: no look-alikes, in groups.
pub(crate) fn random_password() -> String {
    const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let random = security::sha256(security::random_token(32).as_bytes());
    random[..20]
        .chunks(5)
        .map(|group| group.iter().map(|byte| LETTERS[(byte % 32) as usize] as char).collect::<String>())
        .collect::<Vec<_>>()
        .join("-")
}
/// A new password replaces the old one. It is shown once and kept only as an encrypted hash.
pub fn issue(tx: &Connection, config: &Config, user_id: &str) -> Result<String> {
    revoke(tx, user_id)?;
    let secret = random_password();
    let (sealed, nonce) = security::aes_gcm_encrypt(&key(config), user_id.as_bytes(), nt_hash(&secret).as_bytes())?;
    tx.execute(
        "INSERT INTO smb_passwords(owner_id,sealed,nonce,created) VALUES(?,?,?,?)",
        params![user_id, sealed, nonce.as_slice(), auth::now()],
    )?;
    Ok(secret)
}
pub fn revoke(tx: &Connection, user_id: &str) -> Result<()> {
    tx.execute("DELETE FROM smb_passwords WHERE owner_id=?", params![user_id])?;
    Ok(())
}

pub fn enabled(conn: &Connection) -> Result<bool> {
    Ok(conn
        .query_row("SELECT enabled FROM feature_flags WHERE name=?", params![FEATURE], |r| r.get::<_, bool>(0))
        .optional()?
        .unwrap_or(false))
}

pub(crate) fn people(conn: &Connection) -> Result<Vec<Person>> {
    Ok(conn
        .prepare("SELECT id,username,role,quota_bytes FROM users WHERE guest=0 AND state='active' AND must_change_password=0 ORDER BY created,id")?
        .query_map([], |r| {
            Ok(Person { id: r.get(0)?, name: r.get(1)?, admin: r.get::<_, String>(2)? == "admin", quota: r.get(3)? })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// How many bytes may still be stored in a folder. None without a limit, or while nobody has counted.
pub(crate) fn room(config: &Config, namespace: &str, quota: i64) -> Option<u64> {
    let quota = u64::try_from(quota).ok().filter(|quota| *quota > 0)?;
    let used = files::display_namespace_usage(config, namespace)["bytes"].as_u64()?;
    Some(quota.saturating_sub(used))
}
/// SMB cannot refuse a single file for lack of space, so a full folder becomes read-only.
pub(crate) fn full(config: &Config, namespace: &str, quota: i64) -> bool {
    room(config, namespace, quota) == Some(0)
}

/// Where a folder is now. None while it is being moved, or when it is not within reach of the SMB server.
pub(crate) fn location(conn: &Connection, config: &Config, namespace: &str) -> Option<String> {
    let moving = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM namespace_moves WHERE namespace=? AND phase NOT IN ('committed','cancelled'))",
            params![namespace],
            |r| r.get::<_, bool>(0),
        )
        .unwrap_or(true);
    if moving {
        return None;
    }
    let root = namespace_move::namespace_root_in(conn, config, namespace, true).ok()?;
    let path = root.strip_prefix(&config.root).ok()?.to_str()?.to_owned();
    (path == "shared" || path.starts_with("homes/") || path.starts_with("teams/")).then_some(path)
}

/// Share names are the same for everyone, so two folders of the same name need different ones.
pub(crate) fn free_name(wanted: &str, taken: &mut BTreeSet<String>) -> String {
    let mut name = wanted.to_owned();
    let mut number = 2;
    while !taken.insert(name.to_lowercase()) {
        name = format!("{wanted} {number}");
        number += 1;
    }
    name
}

/// Every folder with the people who may open it. The rules are those of the web page.
pub(crate) fn folders(conn: &Connection, config: &Config, people: &[Person]) -> Result<Vec<Folder>> {
    let folder = |namespace: String, name: String, quota: i64, write: BTreeSet<String>, read: BTreeSet<String>| {
        let nobody = write.is_empty() && read.is_empty();
        let path = if nobody { None } else { location(conn, config, &namespace) };
        Folder { namespace, name, path, quota, write, read }
    };
    // Everyone sees the common folder but changes only their own files there. These services do not
    // know whose file it is, so only administrators, who may change all of them, can write.
    let ids = |admin: bool| people.iter().filter(|one| one.admin == admin).map(|one| one.id.clone()).collect();
    let quota = files::shared_quota_limit_with_connection(conn)? as i64;
    let mut out = vec![folder("shared".into(), "shared".into(), quota, ids(true), ids(false))];
    let teams = conn
        .prepare("SELECT id,name,quota_bytes FROM team_folders ORDER BY created,id")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, name, quota) in teams {
        let (mut write, mut read) = (BTreeSet::new(), BTreeSet::new());
        for person in people {
            match auth::team_access(conn, &id, &person.id)?.as_deref() {
                Some("write" | "manage") => write.insert(person.id.clone()),
                Some("read") => read.insert(person.id.clone()),
                _ => false,
            };
        }
        out.push(folder(format!("team:{id}"), name, quota, write, read));
    }
    for person in people {
        let only = BTreeSet::from([person.id.clone()]);
        out.push(folder(format!("home:{}", person.id), person.name.clone(), person.quota, only, BTreeSet::new()));
    }
    Ok(out)
}

fn shares(conn: &Connection, config: &Config, people: &[Person]) -> Result<Vec<Share>> {
    let mut taken = RESERVED.iter().map(|name| (*name).to_owned()).collect::<BTreeSet<_>>();
    let names = |ids: &BTreeSet<String>| {
        people.iter().filter(|one| ids.contains(&one.id)).map(|one| one.name.clone()).collect::<BTreeSet<_>>()
    };
    let mut out = Vec::new();
    for folder in folders(conn, config, people)? {
        // A name stays the same, whether or not somebody may open the folder now.
        let name = free_name(&folder.name, &mut taken);
        let Some(path) = folder.path else { continue };
        let (mut write, mut read) = (names(&folder.write), names(&folder.read));
        if !write.is_empty() && full(config, &folder.namespace, folder.quota) {
            read.append(&mut write);
        }
        out.push(Share { name, path, write, read });
    }
    Ok(out)
}

/// The account of installations from before people had their own. It opens the common folder only.
fn old_account() -> Option<Account> {
    let name = std::env::var("NAS_SMB_USER").ok().filter(|value| !value.is_empty())?;
    let password = std::env::var("NAS_SMB_PASSWORD").ok().filter(|value| !value.is_empty())?;
    Some(Account { name, nt: nt_hash(&password) })
}

fn access(conn: &Connection, config: &Config, old: Option<Account>) -> Result<Access> {
    let network = enabled(conn)?;
    let mut accounts = Vec::new();
    let mut members = Vec::new();
    for person in if network { people(conn)? } else { Vec::new() } {
        let row = conn
            .query_row("SELECT sealed,nonce FROM smb_passwords WHERE owner_id=?", params![person.id], |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .optional()?;
        let Some((sealed, nonce)) = row else { continue };
        // A secret that was replaced makes the hash unreadable: that person needs a new password.
        let Ok(nt) = security::aes_gcm_decrypt(&key(config), &nonce, person.id.as_bytes(), &sealed) else { continue };
        accounts.push(Account { name: person.name.clone(), nt: String::from_utf8(nt)? });
        members.push(person);
    }
    let mut shares = if members.is_empty() { Vec::new() } else { shares(conn, config, &members)? };
    if let Some(old) = old
        && !accounts.iter().any(|account| account.name.eq_ignore_ascii_case(&old.name))
        && let Some(path) = location(conn, config, "shared")
    {
        match shares.iter_mut().find(|share| share.path == "shared") {
            Some(share) => drop(share.write.insert(old.name.clone())),
            None => shares.push(Share {
                name: "shared".into(),
                path,
                write: BTreeSet::from([old.name.clone()]),
                read: BTreeSet::new(),
            }),
        }
        accounts.push(old);
    }
    Ok(Access { v: 1, network, accounts, shares })
}

/// Replaces a file for another container in one step. That container can write here too, and must not be
/// able to lead the text into another file with a link.
pub(crate) fn publish(directory: &Path, name: &str, text: &str) -> Result<()> {
    let staged = directory.join(format!(".{name}.new"));
    if let Err(error) = fs::remove_file(&staged)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(error.into());
    }
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o640).open(&staged)?;
    file.write_all(text.as_bytes())?;
    fs::rename(staged, directory.join(name))?;
    Ok(())
}

/// What a service in another container, or on the host, says about itself. Null when it says nothing: only
/// an ordinary file is read, and only its beginning.
pub(crate) fn report(path: &Path) -> Value {
    let open = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path);
    let Some(file) = open.ok().filter(|file| file.metadata().is_ok_and(|meta| meta.is_file())) else {
        return Value::Null;
    };
    let mut raw = Vec::new();
    if file.take(64 * 1024).read_to_end(&mut raw).is_err() {
        return Value::Null;
    }
    serde_json::from_slice(&raw).unwrap_or(Value::Null)
}
/// The same, as long as it is not older than a running service lets it get.
pub(crate) fn recent_report(path: &Path) -> Option<Value> {
    Some(report(path))
        .filter(|value| value["time"].as_i64().is_some_and(|time| (auth::now() - time).abs() <= STATUS_MAX_AGE))
}

/// Keeps `access.json` in step with the database. A change of rights arrives within two seconds.
pub fn keep_published(config: &Config) -> Result<()> {
    let old = old_account();
    nfs::keep_file(config, &directory(), "access.json", |conn| {
        Ok(serde_json::to_string(&access(conn, config, old.clone())?)?)
    })
}

/// What a person sees on the settings page.
pub fn status(conn: &Connection, config: &Config, user: &auth::SessionUser) -> Result<Value> {
    let created = conn
        .query_row("SELECT created FROM smb_passwords WHERE owner_id=?", params![user.id], |r| r.get::<_, i64>(0))
        .optional()?;
    let me = people(conn)?.into_iter().filter(|person| person.id == user.id).collect::<Vec<_>>();
    let folders = shares(conn, config, &me)?
        .into_iter()
        .filter_map(|share| {
            let write = share.write.contains(&user.username);
            (write || share.read.contains(&user.username)).then(|| json!({"name":share.name,"write":write}))
        })
        .collect::<Vec<_>>();
    let server = recent_report(&directory().join("status.json"));
    Ok(json!({
        "v":1,"enabled":enabled(conn)?,"issued":created.is_some(),"created":created.unwrap_or(0),
        "username":user.username,"folders":folders,"running":server.is_some(),"installed":crate::components::has("smb"),
        "addresses":server.map(|value| value["addresses"].clone()).filter(Value::is_array).unwrap_or_else(|| json!([])),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn fixture() -> (tempfile::TempDir, Config, db::DbConnection) {
        let root = tempfile::tempdir().unwrap();
        let config = Config::test(root.path());
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT OR REPLACE INTO feature_flags(name,enabled) VALUES(?,1)", params![FEATURE]).unwrap();
        for (id, name, role) in [("id-ann", "Ann", "admin"), ("id-bob", "bob.k", "user"), ("id-cy", "cy", "user")] {
            conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,'x',0,'active',1)", params![id, name, role]).unwrap();
            fs::create_dir_all(config.root.join("homes").join(id)).unwrap();
        }
        fs::create_dir_all(config.root.join("shared")).unwrap();
        (root, config, conn)
    }
    fn team(conn: &Connection, id: &str, name: &str, owner: &str) {
        conn.execute(
            "INSERT INTO team_folders(id,name,storage,created,created_by) VALUES(?,?,?,1,?)",
            params![id, name, id, owner],
        )
        .unwrap();
    }
    fn grant(conn: &Connection, folder: &str, kind: &str, subject: &str, access: &str) {
        conn.execute(
            "INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES(?,?,?,?,1)",
            params![folder, kind, subject, access],
        )
        .unwrap();
    }
    fn names(set: &BTreeSet<String>) -> Vec<&str> {
        set.iter().map(String::as_str).collect()
    }

    #[test]
    fn the_hash_is_the_one_windows_uses() {
        assert_eq!(nt_hash("password"), "8846F7EAEE8FB117AD06BDD830B7586C");
        assert_eq!(nt_hash(""), "31D6CFE0D16AE931B73C59D7E0C089C0");
    }

    #[test]
    fn everyone_gets_their_own_folder_and_what_the_web_page_allows() {
        let (_root, config, conn) = fixture();
        for id in ["id-ann", "id-bob"] {
            issue(&conn, &config, id).unwrap();
        }
        team(&conn, "t-photos", "Photos", "id-ann");
        grant(&conn, "t-photos", "user", "id-bob", "read");
        team(&conn, "t-private", "Private", "id-ann");
        // The better of two rights counts, and a team may be named like a person.
        team(&conn, "t-bob", "BOB.K", "id-cy");
        conn.execute("INSERT INTO groups(id,name,created) VALUES('g','G',1)", []).unwrap();
        conn.execute("INSERT INTO group_members(group_id,user_id,added) VALUES('g','id-bob',1)", []).unwrap();
        grant(&conn, "t-bob", "user", "id-bob", "read");
        grant(&conn, "t-bob", "group", "g", "write");

        let found = access(&conn, &config, None).unwrap();
        // cy never asked for a password.
        assert_eq!(found.accounts.iter().map(|account| account.name.as_str()).collect::<Vec<_>>(), ["Ann", "bob.k"]);
        let rows = found
            .shares
            .iter()
            .map(|share| (share.name.as_str(), share.path.as_str(), names(&share.write), names(&share.read)))
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            [
                ("shared", "shared", vec!["Ann"], vec!["bob.k"]),
                ("BOB.K", "teams/t-bob", vec!["bob.k"], vec![]),
                ("Photos", "teams/t-photos", vec!["Ann"], vec!["bob.k"]),
                ("Private", "teams/t-private", vec!["Ann"], vec![]),
                ("Ann", "homes/id-ann", vec!["Ann"], vec![]),
                ("bob.k 2", "homes/id-bob", vec!["bob.k"], vec![]),
            ]
        );
    }

    #[test]
    fn access_ends_with_the_password_the_account_and_the_switch() {
        let (_root, config, conn) = fixture();
        let first = issue(&conn, &config, "id-bob").unwrap();
        assert_eq!((first.len(), first.matches('-').count()), (23, 3));
        let accounts = |conn: &Connection| access(conn, &config, None).unwrap().accounts;
        assert_eq!(accounts(&conn)[0].nt, nt_hash(&first));
        let second = issue(&conn, &config, "id-bob").unwrap();
        assert_ne!(first, second);
        assert_eq!(accounts(&conn), [Account { name: "bob.k".into(), nt: nt_hash(&second) }]);
        for (stop, resume) in [
            (
                "UPDATE users SET state='disabled' WHERE id='id-bob'",
                "UPDATE users SET state='active' WHERE id='id-bob'",
            ),
            (
                "UPDATE users SET must_change_password=1 WHERE id='id-bob'",
                "UPDATE users SET must_change_password=0 WHERE id='id-bob'",
            ),
            (
                "UPDATE feature_flags SET enabled=0 WHERE name='network_drive'",
                "UPDATE feature_flags SET enabled=1 WHERE name='network_drive'",
            ),
        ] {
            conn.execute(stop, []).unwrap();
            let closed = access(&conn, &config, None).unwrap();
            assert!(closed.accounts.is_empty() && closed.shares.is_empty(), "{stop}");
            conn.execute(resume, []).unwrap();
            assert_eq!(accounts(&conn).len(), 1, "{resume}");
        }
        revoke(&conn, "id-bob").unwrap();
        assert!(accounts(&conn).is_empty());
    }

    #[test]
    fn a_full_or_moving_folder_cannot_be_written() {
        let (_root, config, conn) = fixture();
        issue(&conn, &config, "id-bob").unwrap();
        let home = |conn: &Connection| {
            access(conn, &config, None).unwrap().shares.into_iter().find(|share| share.path == "homes/id-bob")
        };
        assert_eq!(names(&home(&conn).unwrap().write), ["bob.k"]);
        conn.execute("INSERT INTO namespace_moves(id,namespace,scope,submitter_id,source_generation,target_generation,source_relative,target_relative,source_identity_json,target_identity_json,policy_sha256,contract_json,prepared_json,phase,retained_until,created,updated) VALUES('m','home:id-bob','home','id-bob',0,1,'a','b','{}','{}',?,'{}','{}','copying',0,1,1)", params!["0".repeat(64)]).unwrap();
        assert!(home(&conn).is_none());
        conn.execute("DELETE FROM namespace_moves", []).unwrap();

        fs::write(config.root.join("homes/id-bob/file"), vec![0u8; 4096]).unwrap();
        conn.execute("UPDATE users SET quota_bytes=2048 WHERE id='id-bob'", []).unwrap();
        let _ = home(&conn); // asks for a count
        files::process_usage_observations(&config, "test", 8).unwrap();
        let share = home(&conn).unwrap();
        assert_eq!((names(&share.write), names(&share.read)), (vec![], vec!["bob.k"]));
    }

    #[test]
    fn the_old_account_still_opens_the_common_folder_only() {
        let (_root, config, conn) = fixture();
        let old = || Some(Account { name: "shnasadmin".into(), nt: nt_hash("x") });
        conn.execute("UPDATE feature_flags SET enabled=0 WHERE name=?", params![FEATURE]).unwrap();
        let found = access(&conn, &config, old()).unwrap();
        assert!(!found.network);
        assert_eq!((found.accounts.len(), found.shares.len(), found.shares[0].path.as_str()), (1, 1, "shared"));
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name=?", params![FEATURE]).unwrap();
        issue(&conn, &config, "id-ann").unwrap();
        let found = access(&conn, &config, old()).unwrap();
        assert_eq!(names(&found.shares[0].write), ["Ann", "shnasadmin"]);
        assert!(found.shares[1..].iter().all(|share| !share.write.contains("shnasadmin")));
        // A person of that name wins.
        conn.execute("UPDATE users SET username='SHNASADMIN' WHERE id='id-ann'", []).unwrap();
        assert_eq!(access(&conn, &config, old()).unwrap().accounts.len(), 1);
    }

    #[test]
    fn the_file_for_the_server_is_private_and_replaced_in_one_step() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        publish(root.path(), "access.json", "{\"a\":1}").unwrap();
        publish(root.path(), "access.json", "{}").unwrap();
        let file = root.path().join("access.json");
        assert_eq!(fs::read_to_string(&file).unwrap(), "{}");
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}
