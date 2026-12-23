//! How long deleted files, earlier versions and files with a date in Shared are kept, and removing
//! them when that time is over.
//!
//! The catalog worker does it every hour when `retention:auto` is on. A new installation starts with
//! it on. One that already had files keeps it off until an administrator turns it on and has seen how
//! much would go, because nothing here can be brought back except what goes from Shared to the trash.
use crate::{auth, config::Config, control, db, lifecycle, mutations, paths, scheduler};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    time::Duration,
};

const DAY: i64 = 86_400;
const EVERY: Duration = Duration::from_secs(3600);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Policy {
    pub automatic: bool,
    /// 0 in any of these keeps everything.
    pub trash_days: i64,
    pub version_keep: i64,
    pub version_days: i64,
}

impl Policy {
    pub fn json(self) -> Value {
        json!({"automatic":self.automatic,"trash_days":self.trash_days,"version_keep":self.version_keep,"version_days":self.version_days})
    }
}

pub fn policy(config: &Config) -> Result<Policy> {
    let conn = db::open_readonly(&config.db)?;
    policy_in(config, &conn)
}

pub fn policy_in(config: &Config, conn: &Connection) -> Result<Policy> {
    let number = |name: &str, fallback: i64| -> Result<i64> {
        let saved = conn
            .query_row("SELECT value FROM settings WHERE name=?", params![format!("retention:{name}")], |row| {
                row.get::<_, String>(0)
            })
            .optional()?;
        Ok(saved.and_then(|value| value.parse::<i64>().ok()).unwrap_or(fallback).max(0))
    };
    Ok(Policy {
        automatic: number("auto", 0)? != 0,
        trash_days: number("trash_days", config.trash_ttl_days)?,
        version_keep: number("version_keep", config.version_keep)?,
        version_days: number("version_days", config.version_ttl_days)?,
    })
}

struct Version {
    id: String,
    storage: String,
    owner: String,
    scope: String,
}

struct Dated {
    path: String,
    owner: String,
    expires: i64,
    created: i64,
}

/// What the policy no longer keeps at `now`.
struct Overdue {
    trash: Vec<mutations::TrashRow>,
    versions: Vec<Version>,
    shared: Vec<Dated>,
}

fn overdue(conn: &Connection, policy: Policy, now: i64) -> Result<Overdue> {
    let trash = if policy.trash_days == 0 {
        Vec::new()
    } else {
        conn.prepare("SELECT id,owner_id,scope,path,storage,created FROM trash WHERE created<=? ORDER BY created")?
            .query_map([now - policy.trash_days * DAY], |row| {
                Ok(mutations::TrashRow {
                    id: row.get(0)?,
                    owner_id: row.get(1)?,
                    scope: row.get(2)?,
                    path: row.get(3)?,
                    storage: row.get(4)?,
                    created: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut seen: HashMap<(String, String, String), i64> = HashMap::new();
    let mut versions = Vec::new();
    // What a sync replacement set aside may still be written to by another program, so it stays.
    let mut statement = conn.prepare("SELECT id,path,storage,owner_id,scope,created FROM versions WHERE NOT EXISTS (SELECT 1 FROM sync_replacements replacement WHERE replacement.version_id=versions.id) ORDER BY owner_id,scope,path,created DESC,rowid DESC")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let version = Version { id: row.get(0)?, storage: row.get(2)?, owner: row.get(3)?, scope: row.get(4)? };
        let newer = seen.entry((version.owner.clone(), version.scope.clone(), row.get(1)?)).or_default();
        *newer += 1;
        let too_many = policy.version_keep > 0 && *newer > policy.version_keep;
        let too_old = policy.version_days > 0 && row.get::<_, i64>(5)? <= now - policy.version_days * DAY;
        if too_many || too_old {
            versions.push(version);
        }
    }
    let shared = conn
        .prepare("SELECT path,owner_id,expires,created FROM shared_expiries WHERE expires<=? ORDER BY expires")?
        .query_map([now], |row| {
            Ok(Dated { path: row.get(0)?, owner: row.get(1)?, expires: row.get(2)?, created: row.get(3)? })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Overdue { trash, versions, shared })
}

/// How much the next clean-up would take, so that an administrator sees it first.
pub fn preview(config: &Config) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let found = overdue(&conn, policy_in(config, &conn)?, auth::now())?;
    let root = config.root.join("shared");
    let shared =
        found.shared.iter().filter(|row| paths::user_path(&root, &row.path).is_ok_and(|path| path.is_file())).count();
    Ok(json!({"trash":found.trash.len(),"versions":found.versions.len(),"shared":shared}))
}

#[derive(Default, Debug, PartialEq)]
pub struct Swept {
    pub trash: usize,
    pub versions: usize,
    pub shared: usize,
    pub failed: usize,
}

pub fn sweep(config: &Config) -> Result<Swept> {
    let now = auth::now();
    let found = {
        let conn = db::open_readonly(&config.db)?;
        overdue(&conn, policy_in(config, &conn)?, now)?
    };
    let mut done = Swept::default();
    // First the trash, so that what comes from Shared below stays in it for the whole time.
    for row in found.trash {
        let result = control::sessionless_user(config, &row.owner_id).and_then(|user| {
            let root = auth::scope_write_root(config, &user, &row.scope)?;
            mutations::purge_from_trash(config, &user, &row.scope, &root, &row)
        });
        done.count("trash", result.map(|()| true), |done| &mut done.trash);
    }
    for version in found.versions {
        let result = control::sessionless_user(config, &version.owner)
            .and_then(|user| purge_version(config, &user, &version.scope, &version.id, &version.storage));
        done.count("version", result, |done| &mut done.versions);
    }
    for row in found.shared {
        done.count("shared", expire(config, &row), |done| &mut done.shared);
    }
    Ok(done)
}

impl Swept {
    fn count(&mut self, what: &str, result: Result<bool>, of: impl Fn(&mut Self) -> &mut usize) {
        match result {
            Ok(true) => *of(self) += 1,
            Ok(false) => {}
            Err(error) => {
                eprintln!("retention-{what}-error: {error:#}");
                self.failed += 1;
            }
        }
    }
}

/// Moves a file whose date in Shared has passed to the trash of the person who put it there.
fn expire(config: &Config, row: &Dated) -> Result<bool> {
    let conn = db::open(&config.db)?;
    // Someone may have put a newer file there, with another date or with none, since this row was read.
    let still = conn.query_row("SELECT EXISTS(SELECT 1 FROM shared_expiries e JOIN shared_path_owners o ON o.path=e.path AND o.owner_id=e.owner_id AND o.created<=e.created WHERE e.path=? AND e.owner_id=? AND e.expires=? AND e.created=?)", params![row.path, row.owner, row.expires, row.created], |found| found.get::<_, bool>(0))?;
    let root = config.root.join("shared");
    let source = paths::user_path(&root, &row.path)?;
    let moved = still && fs::symlink_metadata(&source).is_ok_and(|meta| meta.is_file());
    if moved {
        let user = control::sessionless_user(config, &row.owner)?;
        mutations::move_to_trash(config, &user, "shared", &root, &source)?;
        conn.execute("DELETE FROM guest_file_credentials WHERE path=? AND owner_id=?", params![row.path, row.owner])?;
    }
    conn.execute(
        "DELETE FROM shared_expiries WHERE path=? AND owner_id=? AND expires=? AND created=?",
        params![row.path, row.owner, row.expires, row.created],
    )?;
    Ok(moved)
}

fn purge_version(config: &Config, user: &auth::SessionUser, scope: &str, id: &str, storage: &str) -> Result<bool> {
    // Serialize the one-file deletion with a namespace cutover. Root selection
    // and the sync preservation check belong to the same writer transaction.
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let eligible:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM versions WHERE id=? AND owner_id=? AND scope=? AND storage=? AND NOT EXISTS(SELECT 1 FROM sync_replacements replacement WHERE replacement.version_id=versions.id))",params![id,user.id,scope,storage],|row|row.get(0))?;
    if !eligible {
        return Ok(false);
    }
    let root = auth::scope_root_checked(&tx, config, user, scope, true)?;
    let payload = paths::safe_path(&root, storage)?;
    match fs::remove_file(payload) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let removed = tx.execute(
        "DELETE FROM versions WHERE id=? AND owner_id=? AND scope=? AND storage=?",
        params![id, user.id, scope, storage],
    )?;
    tx.commit()?;
    Ok(removed == 1)
}

/// Adds the date to the files of a listing of Shared. Without the clean-up no date means anything.
pub fn add_dates(config: &Config, items: &mut [Value]) -> Result<()> {
    let conn = db::open_readonly(&config.db)?;
    if items.is_empty() || !policy_in(config, &conn)?.automatic {
        return Ok(());
    }
    let mut statement = conn.prepare_cached("SELECT expires FROM shared_expiries WHERE path=?")?;
    for item in items {
        let Some(path) = item["path"].as_str() else { continue };
        if let Some(expires) = statement.query_row([path], |row| row.get::<_, i64>(0)).optional()? {
            item["expires"] = json!(expires);
        }
    }
    Ok(())
}

/// The clean-up of the catalog worker: soon after the start and then every hour.
pub async fn run(config: Config) {
    let mut warned = HashSet::new();
    loop {
        if let Err(error) = turn(&config).await
            && warned.insert(error.to_string())
        {
            eprintln!("retention-error: {error:#}");
        }
        tokio::time::sleep(EVERY).await;
    }
}

async fn turn(config: &Config) -> Result<()> {
    if lifecycle::is_read_only(config) || !policy(config)?.automatic {
        return Ok(());
    }
    let cfg = config.clone();
    let done =
        scheduler::run_blocking(config, "catalog.reconcile", Duration::from_secs(600), move || sweep(&cfg)).await?;
    if done != Swept::default() {
        eprintln!(
            "retention: {} from the trash, {} versions, {} files in Shared, {} failed",
            done.trash, done.versions, done.shared, done.failed
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "retention_tests.rs"]
mod tests;
