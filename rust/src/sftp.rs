//! SFTP: who may sign in and what each person finds there.
//!
//! The server runs in its own container without the database or the keys (`sftp_server.rs`). As for the
//! network drive (`smb.rs`), it learns everything from one file, `access.json`, and answers with
//! `status.json`. They are in different places: only the server reads the first, which has the
//! passwords in it, though only in a form that opens nothing.
//!
//! People get a random password for this. It is never the one of the web page, which would then be
//! open to everybody who can reach the port, without a second step.
use crate::{auth, config::Config, control, lifecycle, nfs, security, smb};
use anyhow::{Context, Result};
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};

pub const FEATURE: &str = "sftp";
/// The name of an account inside the server that people cannot have there.
pub const TAKEN: &str = "sshd";
const MIB: u64 = 1 << 20;

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    v: u8,
    /// Whether the server answers at all.
    pub on: bool,
    pub accounts: Vec<Account>,
}
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub name: String,
    /// As in the `shadow` file of a Linux system.
    pub password: String,
    pub grant: Grant,
}
/// What somebody who signed in may do.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    /// Whether what is deleted in the own folder goes to `#recycle`.
    pub keep_deleted: bool,
    pub folders: Vec<Folder>,
}
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    pub name: String,
    /// Below the data folder, always inside `shared`, `homes` or `teams`.
    pub path: String,
    pub write: bool,
    /// Bytes that may still be stored there, where there is a limit.
    pub room: Option<u64>,
}

impl Access {
    #[cfg(test)]
    pub fn of(accounts: &[Account]) -> Self {
        Self { v: 1, on: true, accounts: accounts.to_vec() }
    }
    /// Reads the file. The server believes nothing in it that shNAS would not have written.
    pub fn checked(raw: &[u8]) -> Option<Self> {
        static NAME: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$").unwrap());
        static PASSWORD: Lazy<Regex> =
            Lazy::new(|| Regex::new(r"^\$6\$[./0-9A-Za-z]{8,16}\$[./0-9A-Za-z]{86}$").unwrap());
        let mut access = serde_json::from_slice::<Self>(raw).ok().filter(|access| access.v == 1)?;
        let mut names = BTreeSet::new();
        // One account that is not as it should be does not take the others with it.
        access.accounts.retain(|one| {
            let mut folders = BTreeSet::new();
            let fine = NAME.is_match(&one.name)
                && one.name != TAKEN
                && PASSWORD.is_match(&one.password)
                && one.grant.folders.iter().all(|folder| {
                    place(&folder.path)
                        && folder.name == nfs::plain(&folder.name)
                        && folders.insert(folder.name.clone())
                })
                && names.insert(one.name.to_lowercase());
            if !fine {
                eprintln!("sftp: an account is left out, its entry is not valid");
            }
            fine
        });
        Some(access)
    }
}
/// `shared`, or a folder in `homes` or `teams`; one on a storage pool is a few folders deeper.
fn place(path: &str) -> bool {
    let mut parts = Path::new(path).components();
    let below = |part: Component| matches!(part, Component::Normal(name) if !name.as_encoded_bytes().starts_with(b"."));
    path == "shared"
        || matches!(parts.next(), Some(Component::Normal(name)) if name == "homes" || name == "teams")
            && (1..=4).contains(&parts.clone().count())
            && parts.all(below)
}

pub fn directory() -> PathBuf {
    std::env::var_os("NAS_SFTP_CONTROL").map(PathBuf::from).unwrap_or_else(|| "/run/shnas-sftp".into())
}
pub fn status_directory() -> PathBuf {
    std::env::var_os("NAS_SFTP_STATUS").map(PathBuf::from).unwrap_or_else(|| "/run/shnas-sftp-status".into())
}

/// A new password replaces the old one. It is shown once. What is stored cannot be used to sign in, and
/// a random password of this length cannot be found from it.
pub fn issue(tx: &Connection, user_id: &str, keep_deleted: bool) -> Result<String> {
    let secret = smb::random_password();
    let salt = security::random_token(32).chars().filter(char::is_ascii_alphanumeric).take(16).collect::<String>();
    let stored = crypt(&secret, &salt)?;
    tx.execute(
        "INSERT INTO sftp_logins(owner_id,password,keep_deleted,created) VALUES(?,?,?,?) ON CONFLICT(owner_id)
         DO UPDATE SET password=excluded.password,keep_deleted=excluded.keep_deleted,created=excluded.created",
        params![user_id, stored, keep_deleted, auth::now()],
    )?;
    Ok(secret)
}
fn crypt(password: &str, salt: &str) -> Result<String> {
    // The number everybody uses. It is left out of the text because it is the usual one.
    let rounds = sha_crypt::Sha512Params::new(5000).ok().context("sftp-password-failed")?;
    let hash = sha_crypt::sha512_crypt_b64(password.as_bytes(), salt.as_bytes(), &rounds).ok();
    Ok(format!("$6${salt}${}", hash.context("sftp-password-failed")?))
}
pub fn revoke(tx: &Connection, user_id: &str) -> Result<()> {
    tx.execute("DELETE FROM sftp_logins WHERE owner_id=?", params![user_id])?;
    Ok(())
}

/// What a person's folders are called: `home`, `shared` and the names of the teams, without anything that
/// needs quotes in a command. Where two would be the same, all of them say which one they are, so that a
/// backup never goes on in another folder than before.
fn named(folders: Vec<smb::Folder>) -> Vec<(String, smb::Folder)> {
    let plain = |folder: &smb::Folder| match folder.namespace.split_once(':') {
        Some(("team", _)) => nfs::plain(&folder.name),
        Some(_) => "home".into(),
        None => "shared".into(),
    };
    let mut same = BTreeMap::from([("home".to_owned(), 1), ("shared".to_owned(), 1)]);
    for folder in folders.iter().filter(|folder| folder.namespace.starts_with("team:")) {
        *same.entry(plain(folder).to_lowercase()).or_insert(0) += 1;
    }
    folders
        .into_iter()
        .map(|folder| {
            let name = plain(&folder);
            if folder.namespace.starts_with("team:") && same[&name.to_lowercase()] > 1 {
                let which = hex::encode(security::sha256(folder.namespace.as_bytes()));
                let short = name.chars().take(50).collect::<String>();
                return (format!("{short}-{}", &which[..6]), folder);
            }
            (name, folder)
        })
        .collect()
}
/// The folders of one person.
fn grant(conn: &Connection, config: &Config, person: smb::Person, keep_deleted: bool) -> Result<Grant> {
    let stopped = lifecycle::is_read_only(config);
    let id = person.id.clone();
    let folders = smb::folders(conn, config, &[person])?.into_iter().filter(|folder| folder.path.is_some()).collect();
    let folders = named(folders)
        .into_iter()
        .map(|(name, folder)| Folder {
            name,
            write: folder.write.contains(&id) && !stopped,
            room: smb::room(config, &folder.namespace, folder.quota).map(|room| room / MIB * MIB),
            path: folder.path.unwrap_or_default(),
        })
        .collect();
    Ok(Grant { keep_deleted, folders })
}
fn access(conn: &Connection, config: &Config) -> Result<Access> {
    let on = control::feature_enabled(config, FEATURE)?;
    let mut accounts = Vec::new();
    for person in if on { smb::people(conn)? } else { Vec::new() } {
        let login = conn
            .query_row("SELECT password,keep_deleted FROM sftp_logins WHERE owner_id=?", params![person.id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
            })
            .optional()?;
        let Some((password, keep_deleted)) = login.filter(|_| person.name != TAKEN) else { continue };
        accounts.push(Account {
            name: person.name.clone(),
            password,
            grant: grant(conn, config, person, keep_deleted)?,
        });
    }
    Ok(Access { v: 1, on, accounts })
}

/// Keeps `access.json` in step with the database. A change of rights arrives within two seconds.
pub fn keep_published(config: &Config) -> Result<()> {
    nfs::keep_file(config, &directory(), "access.json", |conn| Ok(serde_json::to_string(&access(conn, config)?)?))
}

/// What a person sees on the settings page.
pub fn status(conn: &Connection, config: &Config, user: &auth::SessionUser) -> Result<Value> {
    let login = conn
        .query_row("SELECT created,keep_deleted FROM sftp_logins WHERE owner_id=?", params![user.id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?))
        })
        .optional()?;
    let me = smb::people(conn)?.into_iter().find(|person| person.id == user.id);
    let folders = me.map(|me| grant(conn, config, me, true)).transpose()?.unwrap_or_default().folders;
    let folders = folders
        .into_iter()
        .map(|folder| json!({"name":folder.name,"write":folder.write,"full":folder.room == Some(0)}))
        .collect::<Vec<_>>();
    let mut value = nfs::server_status(&status_directory());
    let server = smb::recent_report(&status_directory().join("status.json")).unwrap_or_default();
    value["port"] = json!(server["port"].as_u64().unwrap_or(2222));
    value["host_keys"] = Some(server["host_keys"].clone()).filter(Value::is_array).unwrap_or_else(|| json!([]));
    value["v"] = json!(1);
    value["enabled"] = json!(control::feature_enabled(config, FEATURE)?);
    value["installed"] = json!(crate::components::has("sftp"));
    value["usable"] = json!(user.username != TAKEN);
    value["issued"] = json!(login.is_some());
    value["created"] = json!(login.map_or(0, |login| login.0));
    value["keep_deleted"] = json!(login.is_none_or(|login| login.1));
    value["username"] = json!(user.username);
    value["folders"] = json!(folders);
    Ok(value)
}

#[cfg(test)]
#[path = "sftp_tests.rs"]
mod tests;
