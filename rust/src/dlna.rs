//! Photos, videos and music for televisions and players at home (DLNA): which folders they see.
//!
//! A television cannot sign in, so everybody on the home network sees what is shown here, and only
//! an administrator chooses it. The shared folder and team folders can be shown, never somebody's
//! own files. As for NFS, the server runs in its own container without the database
//! (`dlna_server.rs`): it learns everything from `dlna.json` and answers with `status.json`.
use crate::{config::Config, control, nfs, security, smb};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::PathBuf};

pub const FEATURE: &str = "dlna";
const FOLDERS: &str = "dlna:folders";
const ID: &str = "dlna:id";

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    v: u8,
    pub network: bool,
    /// By this televisions know the server again: 32 hexadecimal digits.
    pub id: String,
    pub folders: Vec<Folder>,
}
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    /// Part of every address a television remembers, so it must stay the same.
    pub key: String,
    pub name: String,
    /// Below the data folder, always `shared` or inside `teams`.
    pub path: String,
}
impl Access {
    /// Reads the file. The server believes nothing in it that shNAS would not have written.
    pub fn checked(raw: &[u8]) -> Option<Self> {
        let hex = |text: &str, length| text.len() == length && text.bytes().all(|byte| byte.is_ascii_hexdigit());
        let mut access = serde_json::from_slice::<Self>(raw).ok()?;
        let mut keys = BTreeSet::new();
        access.folders.retain(|one| nfs::place(&one.path) && hex(&one.key, 16) && keys.insert(one.key.clone()));
        (access.v == 1 && hex(&access.id, 32)).then_some(access)
    }
}

pub fn directory() -> PathBuf {
    std::env::var_os("NAS_DLNA_CONTROL").map(PathBuf::from).unwrap_or_else(|| "/run/shnas-dlna".into())
}

fn setting(conn: &Connection, name: &str) -> Result<Option<String>> {
    Ok(conn.query_row("SELECT value FROM settings WHERE name=?", params![name], |r| r.get(0)).optional()?)
}
fn shown(conn: &Connection) -> Result<BTreeSet<String>> {
    Ok(setting(conn, FOLDERS)?.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default())
}
/// Every folder that can be shown: namespace and name.
fn folders(conn: &Connection) -> Result<Vec<(String, String)>> {
    let mut out = vec![("shared".to_owned(), "shared".to_owned())];
    let mut teams = conn.prepare("SELECT 'team:'||id,name FROM team_folders ORDER BY created,id")?;
    for team in teams.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
        out.push(team?)
    }
    Ok(out)
}

fn access(conn: &Connection, config: &Config) -> Result<Access> {
    let network = control::feature_enabled(config, FEATURE)?;
    let id = setting(conn, ID)?.unwrap_or_else(|| "0".repeat(32));
    let (shown, mut chosen) = (shown(conn)?, Vec::new());
    for (scope, name) in folders(conn)?.into_iter().filter(|folder| network && shown.contains(&folder.0)) {
        if let Some(path) = smb::location(conn, config, &scope) {
            let key = hex::encode(&security::sha256(format!("shnas/dlna/{id}/{scope}").as_bytes())[..8]);
            chosen.push(Folder { key, name, path })
        }
    }
    Ok(Access { v: 1, network, id, folders: chosen })
}

/// Keeps `dlna.json` in step with the database.
pub fn keep_published(config: &Config) -> Result<()> {
    nfs::keep_file(config, &directory(), "dlna.json", |conn| Ok(serde_json::to_string(&access(conn, config)?)?))
}

/// Whether turning it on opens folders at once: those that were shown when it was turned off.
pub fn remembers(conn: &Connection) -> Result<bool> {
    Ok(!shown(conn)?.is_empty())
}

/// What the administrator sees.
pub fn status(conn: &Connection, config: &Config) -> Result<Value> {
    let shown = shown(conn)?;
    let folders = folders(conn)?
        .into_iter()
        .map(|(scope, name)| {
            json!({"scope":scope,"name":name,"shown":shown.contains(&scope),
                "available":smb::location(conn, config, &scope).is_some_and(|path| nfs::place(&path))})
        })
        .collect::<Vec<_>>();
    let mut value = nfs::server_status(&directory());
    value["v"] = json!(1);
    value["enabled"] = json!(control::feature_enabled(config, FEATURE)?);
    value["installed"] = json!(crate::components::has("tv"));
    value["folders"] = json!(folders);
    Ok(value)
}

/// Shows a folder, which also turns it on, or hides it again. The caller has checked who asks.
pub fn save(tx: &Connection, body: &Value) -> Result<()> {
    let scope = body["scope"].as_str().context("invalid-dlna-folder")?;
    let mut chosen = shown(tx)?;
    let known = folders(tx)?.into_iter().map(|folder| folder.0).collect::<BTreeSet<_>>();
    if !known.contains(scope) {
        bail!("invalid-dlna-folder")
    }
    if body["show"].as_bool().context("invalid-dlna-folder")? {
        chosen.insert(scope.into());
        tx.execute(
            "INSERT INTO feature_flags(name,enabled) VALUES(?,1) ON CONFLICT(name) DO UPDATE SET enabled=1",
            params![FEATURE],
        )?;
    } else {
        chosen.remove(scope);
    }
    chosen.retain(|scope| known.contains(scope));
    let id = hex::encode(&security::sha256(security::random_token(32).as_bytes())[..16]);
    tx.execute("INSERT OR IGNORE INTO settings(name,value) VALUES(?,?)", params![ID, id])?;
    tx.execute(
        "INSERT INTO settings(name,value) VALUES(?,?) ON CONFLICT(name) DO UPDATE SET value=excluded.value",
        params![FOLDERS, serde_json::to_string(&chosen)?],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    #[test]
    fn only_what_an_administrator_chose_is_shown_and_only_while_it_is_on() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        db::initialize(&config).unwrap();
        let conn = Connection::open(&config.db).unwrap();
        conn.execute_batch("INSERT INTO team_folders(id,name,storage,created) VALUES('t1','영화 & 음악','t1',1)")
            .unwrap();
        for folder in ["shared", "teams/t1"] {
            std::fs::create_dir_all(config.root.join(folder)).unwrap();
        }
        assert!(save(&conn, &json!({"scope":"home","show":true})).is_err());
        assert!(save(&conn, &json!({"scope":"team:t2","show":true})).is_err());
        save(&conn, &json!({"scope":"team:t1","show":true})).unwrap();
        let first = access(&conn, &config).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=0 WHERE name='dlna'", []).unwrap();
        assert!(access(&conn, &config).unwrap().folders.is_empty(), "it is off");
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='dlna'", []).unwrap();
        assert_eq!(
            (first.folders.len(), first.folders[0].name.as_str(), first.folders[0].path.as_str()),
            (1, "영화 & 음악", "teams/t1")
        );
        assert_eq!(Access::checked(&serde_json::to_vec(&first).unwrap()), Some(first.clone()));
        save(&conn, &json!({"scope":"shared","show":true})).unwrap();
        let second = access(&conn, &config).unwrap();
        assert_eq!(
            (second.id.as_str(), &second.folders[1]),
            (first.id.as_str(), &first.folders[0]),
            "televisions know it again"
        );
        save(&conn, &json!({"scope":"team:t1","show":false})).unwrap();
        assert_eq!(access(&conn, &config).unwrap().folders.len(), 1);
        let mut wrong = second.clone();
        wrong.folders[0].path = "homes/ann".into();
        assert_eq!(Access::checked(&serde_json::to_vec(&wrong).unwrap()).unwrap().folders.len(), 1);
        assert!(Access::checked(b"{}").is_none());
    }
}
