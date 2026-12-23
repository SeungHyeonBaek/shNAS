//! Brings a lost NAS back from its backup location on a new, empty server.
//!
//! The ordinary restore needs the schedules in the database of the old server. Here the backup
//! location itself is the only source: it says which backups exist, the keys come from the
//! recovery kit, and the accounts come out of the system backup. Everything is put together in
//! a private folder first. The database is moved last, so an interrupted recovery never looks
//! like a working NAS and can simply be started again.
use crate::{
    backup::{self, BackupTarget},
    config::Config,
    db,
};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

const WORK: &str = ".recovering";
const DATABASE: &str = ".shnas.db";
/// What a data folder may hold before a recovery: the connection to the backup location, the keys of
/// encrypted pools, our own work and what a new filesystem comes with.
const ALLOWED: [&str; 4] = [".shnas-rclone", crate::recovery_kit::POOL_KEYS, WORK, "lost+found"];
type Keys = (BTreeMap<i64, Vec<u8>>, i64, Vec<u8>);

/// One saved state of one part of the NAS, such as the home folder of one person.
#[derive(Clone, Debug)]
struct Saved {
    scope: String,
    owner: String,
    repository: String,
    snapshot: String,
    time: i64,
    files: i64,
    bytes: i64,
}

impl Saved {
    /// A schedule that was deleted and made again leaves two repositories of the same part.
    fn part(&self) -> (String, String) {
        (self.scope.clone(), if self.scope == "home" { self.owner.clone() } else { String::new() })
    }
    fn folder(&self) -> String {
        format!("{}-{}", self.scope.replace(':', "-"), self.owner)
    }
}

fn plain(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.starts_with('.')
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
fn scope_known(scope: &str) -> bool {
    matches!(scope, "system" | "vaults" | "shared" | "home") || scope.strip_prefix("team:").is_some_and(plain)
}

/// The newest backup of every part that is not younger than `until`.
async fn newest(target: &BackupTarget, keys: &Keys, until: i64) -> Result<Vec<Saved>> {
    let mut parts = BTreeMap::<(String, String), Saved>::new();
    let (mut seen, mut unreadable) = (0usize, None);
    for (repository, _) in target.names("repositories").await? {
        if !plain(&repository) {
            continue;
        }
        let mut snapshots = target.names(&format!("repositories/{repository}/manifests")).await?;
        snapshots.retain(|(name, time)| plain(name) && *time <= until);
        snapshots.sort_by(|a, b| b.1.cmp(&a.1).then(b.0.cmp(&a.0)));
        for (snapshot, time) in snapshots {
            seen += 1;
            let manifest = match backup::read_repository_manifest(target, &repository, &snapshot, &keys.0).await {
                Ok(manifest) => manifest,
                // One damaged backup must not hide the older one before it.
                Err(error) => {
                    eprintln!("skipped {repository}/{snapshot}: {error}");
                    unreadable = Some(error);
                    continue;
                }
            };
            // Another NAS may save to the same place.
            if !backup::made_with(&manifest, &keys.2) {
                unreadable = Some(anyhow::anyhow!("unknown-or-invalid-backup-key"));
                break;
            }
            let source = &manifest["source"];
            let (Some(scope), Some(owner)) = (source["scope"].as_str(), source["owner_id"].as_str()) else { continue };
            if !scope_known(scope) || !plain(owner) {
                continue;
            }
            let (files, bytes, _) = backup::manifest_stats(&manifest)?;
            let found = Saved {
                scope: scope.into(),
                owner: owner.into(),
                repository: repository.clone(),
                snapshot,
                time,
                files,
                bytes,
            };
            if parts.get(&found.part()).is_none_or(|known| known.time < found.time) {
                parts.insert(found.part(), found);
            }
            break;
        }
    }
    if parts.is_empty() {
        if seen == 0 {
            bail!("recovery-no-backups-found")
        }
        bail!(match unreadable {
            Some(error)
                if matches!(
                    error.to_string().as_str(),
                    "backup-authentication-failed" | "unknown-or-invalid-backup-key"
                ) =>
                "recovery-keys-do-not-match",
            _ => "recovery-no-readable-backup",
        })
    }
    Ok(parts.into_values().collect())
}

fn require_empty(root: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(root).context("recovery-data-folder-missing")?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        bail!("recovery-data-folder-missing")
    }
    for entry in fs::read_dir(root)? {
        let name = entry?.file_name();
        if !name.to_str().is_some_and(|name| ALLOWED.contains(&name)) {
            bail!("recovery-data-folder-not-empty:{}", name.to_string_lossy())
        }
    }
    Ok(())
}
fn private_dir(path: &Path) -> Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && fs::symlink_metadata(path)?.is_dir() => {
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}
fn sync_dir(path: &Path) -> Result<()> {
    fs::File::open(path)?.sync_all()?;
    Ok(())
}

/// Restores one part into its own folder below `work`. A finished part is not fetched again.
async fn fetch(location: &str, saved: &Saved, work: &Path, keys: &Keys) -> Result<PathBuf> {
    let folder = work.join(saved.folder());
    let done = work.join(format!("{}.done", saved.folder()));
    if fs::read_to_string(&done).is_ok_and(|snapshot| snapshot == saved.snapshot) && folder.is_dir() {
        return Ok(folder);
    }
    if folder.exists() {
        let _ = backup::recover_and_finalize_restore(&folder, || Ok(()));
        fs::remove_dir_all(&folder)?;
    }
    private_dir(&folder)?;
    let state = backup::restore_repository_backup(
        location,
        &saved.repository,
        &saved.snapshot,
        &folder,
        &keys.0,
        &keys.2,
        false,
        || Ok(()),
    )
    .await?;
    if state != "committed" {
        bail!("unexpected-restore-state:{state}")
    }
    backup::finalize_restore(&folder, || Ok(()))?;
    let mut file = fs::File::create(&done)?;
    file.write_all(saved.snapshot.as_bytes())?;
    file.sync_all()?;
    Ok(folder)
}

struct Accounts {
    users: BTreeMap<String, String>,
    teams: BTreeMap<String, (String, String)>,
    second_factor_lost: Vec<String>,
}

/// Takes out of the database what was only true on the old server.
fn prepare_database(config: &Config, path: &Path) -> Result<Accounts> {
    let mut conn = Connection::open(path)?;
    if conn.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))? != "ok" {
        bail!("recovery-database-damaged")
    }
    db::require_known_schema(&conn)?;
    let tx = conn.transaction()?;
    let now = crate::auth::now();
    // Somebody who signed out after the backup must stay signed out.
    tx.execute("UPDATE sessions SET revoked=1", [])?;
    // Folders on extra disks of the old server come back below the data folder.
    tx.execute("DELETE FROM namespace_write_barriers", [])?;
    tx.execute("DELETE FROM namespace_locations", [])?;
    tx.execute("UPDATE team_folders SET pool_id=NULL", [])?;
    // Sync apps may know a later state than this one. A new epoch makes them compare everything
    // again instead of taking files that are missing here for deleted ones.
    tx.execute("UPDATE sync_namespace_state SET epoch=lower(hex(randomblob(16))),updated=?", params![now])?;
    let pairs = |sql: &str| -> Result<Vec<(String, String, String)>> {
        Ok(tx
            .prepare(sql)?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?)
    };
    let users = pairs("SELECT id,username,state FROM users WHERE state<>'retired' AND guest=0")?
        .into_iter()
        .map(|(id, name, _)| (id, name))
        .collect::<BTreeMap<_, _>>();
    let teams = pairs("SELECT id,name,storage FROM team_folders")?
        .into_iter()
        .map(|(id, name, storage)| (id, (name, storage)))
        .collect();
    let mut second_factor_lost = Vec::new();
    for (user, secret, version) in tx
        .prepare("SELECT user_id,totp_secret,totp_key_version FROM security_credentials WHERE totp_secret IS NOT NULL")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Option<i64>>(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?
    {
        if crate::auth::unprotect_totp(config, &secret, version).is_err() {
            if let Some(name) = users.get(&user) {
                second_factor_lost.push(name.clone())
            }
        }
    }
    tx.commit()?;
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    conn.pragma_update(None, "journal_mode", "DELETE")?;
    Ok(Accounts { users, teams, second_factor_lost })
}

fn own_like(path: &Path, meta: &fs::Metadata) -> Result<()> {
    if fs::symlink_metadata(path)?.uid() != meta.uid() || fs::symlink_metadata(path)?.gid() != meta.gid() {
        std::os::unix::fs::lchown(path, Some(meta.uid()), Some(meta.gid()))?;
    }
    Ok(())
}

async fn restore(config: &Config, location: &str, until: i64, keys: &Keys) -> Result<Value> {
    let root = config.root.canonicalize().context("recovery-data-folder-missing")?;
    if config.db.file_name().is_none_or(|name| name != DATABASE)
        || config.db.parent().and_then(|parent| parent.canonicalize().ok()).as_ref() != Some(&root)
    {
        bail!("recovery-database-outside-data-folder")
    }
    let (work, moving) = (root.join(WORK), root.join(WORK).join("moving"));
    // Only what the last steps of an interrupted recovery had put in place is taken back.
    if !root.join(DATABASE).exists() && moving.is_file() {
        for name in fs::read_to_string(&moving)?
            .lines()
            .filter(|name| !name.is_empty() && !name.contains('/') && !ALLOWED.contains(name) && *name != "..")
        {
            let path = root.join(name);
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => fs::remove_dir_all(&path)?,
                Ok(_) => fs::remove_file(&path)?,
                Err(_) => {}
            }
        }
        fs::remove_file(&moving)?;
    }
    require_empty(&root)?;
    let found = newest(&BackupTarget::new(location)?, keys, until).await?;
    let system = found.iter().find(|saved| saved.scope == "system").context("recovery-no-system-backup")?;
    let bytes = found.iter().map(|saved| saved.bytes.max(0) as u64).fold(0u64, u64::saturating_add);
    private_dir(&work)?;
    crate::mutations::require_disk_capacity(&root, bytes, 0)?;

    eprintln!("[1/{}] accounts and settings", found.len());
    let state = fetch(location, system, &work, keys).await?;
    let accounts = prepare_database(config, &state.join(DATABASE))?;
    let database = fs::metadata(state.join(DATABASE))?;

    let (mut moves, mut restored, mut left_out) = (Vec::<(PathBuf, PathBuf)>::new(), BTreeSet::new(), Vec::new());
    for (index, saved) in found.iter().filter(|saved| saved.scope != "system").enumerate() {
        let (place, name) = if saved.scope == "home" {
            // The backups of a removed account stay at the location; they do not come back.
            let Some(name) = accounts.users.get(&saved.owner) else {
                left_out.push(json!({"scope": saved.scope, "owner_id": saved.owner, "reason": "account-removed"}));
                continue;
            };
            (root.join("homes").join(&saved.owner), format!("home folder of {name}"))
        } else if let Some(team) = saved.scope.strip_prefix("team:") {
            let Some((name, storage)) = accounts.teams.get(team) else {
                left_out.push(json!({"scope": saved.scope, "reason": "team-folder-removed"}));
                continue;
            };
            if !plain(storage) {
                bail!("backup-team-storage-invalid")
            }
            (root.join("teams").join(storage), format!("team folder {name}"))
        } else {
            (
                root.join(if saved.scope == "vaults" { ".vaults" } else { "shared" }),
                if saved.scope == "vaults" { "encrypted folders".into() } else { "shared folder".to_owned() },
            )
        };
        eprintln!("[{}/{}] {name}: {} files, {} MB", index + 2, found.len(), saved.files, saved.bytes / 1_000_000);
        moves.push((fetch(location, saved, &work, keys).await?, place));
        restored.insert(saved.part());
    }
    let mut missing = Vec::new();
    for (id, name) in &accounts.users {
        if !restored.contains(&("home".into(), id.clone())) {
            missing.push(format!("home:{name}"))
        }
    }
    for (id, (name, _)) in &accounts.teams {
        if !restored.contains(&(format!("team:{id}"), String::new())) {
            missing.push(format!("team:{name}"))
        }
    }
    for scope in ["shared", "vaults"] {
        if !restored.contains(&(scope.into(), String::new())) {
            missing.push(scope.into())
        }
    }
    missing.sort();

    for parent in ["homes", "teams"] {
        let path = work.join(parent);
        private_dir(&path)?;
        own_like(&path, &database)?;
    }
    // An account or folder without a backup gets an empty folder, so that it can be used.
    for (id, _) in &accounts.users {
        if plain(id) && !restored.contains(&("home".into(), id.clone())) {
            let path = work.join("homes").join(id);
            private_dir(&path)?;
            own_like(&path, &database)?;
        }
    }
    for (_, storage) in accounts.teams.values() {
        let path = work.join("teams").join(storage);
        if plain(storage) && !moves.iter().any(|(_, place)| place.ends_with(Path::new("teams").join(storage))) {
            private_dir(&path)?;
            own_like(&path, &database)?;
        }
    }
    // Folders below homes/ and teams/ are gathered there first, so each step from here on is one rename.
    for (from, place) in &mut moves {
        if let Ok(relative) = place.strip_prefix(&root) {
            if relative.components().count() == 2 {
                let gathered = work.join(relative);
                fs::rename(&*from, &gathered)?;
                *from = PathBuf::new();
            }
        }
    }
    moves.retain(|(from, _)| !from.as_os_str().is_empty());
    moves.extend(["homes", "teams"].map(|parent| (work.join(parent), root.join(parent))));
    for entry in fs::read_dir(&state)? {
        let name = entry?.file_name();
        if name != DATABASE {
            moves.push((state.join(&name), root.join(&name)));
        }
    }
    let names = moves.iter().filter_map(|(_, place)| place.file_name()?.to_str()).collect::<Vec<_>>().join("\n");
    fs::write(&moving, names)?;
    fs::File::open(&moving)?.sync_all()?;
    sync_dir(&work)?;
    for (from, place) in &moves {
        fs::rename(from, place)?;
    }
    sync_dir(&root)?;
    fs::rename(state.join(DATABASE), root.join(DATABASE))?;
    sync_dir(&root)?;
    fs::remove_dir_all(&work)?;
    Ok(
        json!({"v": 1, "state": "recovered", "accounts": accounts.users.len(), "parts": restored.len() + 1, "backup_time": system.time,
        "without_backup": missing, "left_out": left_out, "second_factor_lost": accounts.second_factor_lost}),
    )
}

fn list_view(found: &[Saved]) -> Value {
    json!({"v": 1, "backups": found.iter().map(|saved| json!({"scope": saved.scope, "owner_id": saved.owner, "time": saved.time, "files": saved.files, "bytes": saved.bytes})).collect::<Vec<_>>()})
}

pub async fn run_cli(args: Vec<String>) -> Result<()> {
    let usage = "usage: shnas recover list|restore TARGET [--until UNIX_TIME]";
    let (Some(action), Some(location)) = (args.first(), args.get(1)) else { bail!(usage) };
    let until = match args.get(2).map(String::as_str) {
        None => i64::MAX,
        Some("--until") if args.len() == 4 => args[3].parse().context(usage)?,
        Some(_) => bail!(usage),
    };
    let keys = backup::keyring_from_env()?;
    let result = match action.as_str() {
        "list" => list_view(&newest(&BackupTarget::new(location)?, &keys, until).await?),
        "restore" => restore(&Config::load()?, location, until, &keys).await?,
        _ => bail!(usage),
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(seed: u8) -> Keys {
        (BTreeMap::from([(1, vec![seed; 32])]), 1, vec![seed + 1; 32])
    }
    async fn save(root: &Path, target: &Path, scope: &str, owner: &str, repository: &str, keys: &Keys) {
        backup::create_scoped_repository_backup(
            root,
            target.to_str().unwrap(),
            repository,
            scope,
            owner,
            &keys.0,
            keys.1,
            &keys.2,
            None,
            64 * 1024,
            || Ok(()),
        )
        .await
        .unwrap();
    }
    /// A NAS with two people, one shared file and a team folder, saved except for the team folder.
    async fn saved_nas(keys: &Keys) -> (tempfile::TempDir, PathBuf, Config) {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("old");
        fs::create_dir(&root).unwrap();
        let mut old = Config::test(&root);
        old.root = root.clone();
        old.db = root.join(DATABASE);
        db::initialize(&old).unwrap();
        let conn = db::open(&old.db).unwrap();
        for (id, state) in [("ann", "active"), ("ben", "active"), ("gone", "retired")] {
            conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,'user','x',1000000,?,1)", params![id, format!("{id}-name"), state]).unwrap();
            fs::create_dir_all(root.join("homes").join(id)).unwrap();
            fs::write(root.join("homes").join(id).join("own.txt"), format!("of {id}")).unwrap();
        }
        conn.execute("INSERT INTO team_folders(id,name,storage,created) VALUES('t1','Family','family-1',1)", [])
            .unwrap();
        conn.execute(
            "INSERT INTO sessions(id,user_id,csrf,expires,epoch,created) VALUES('s','ann','c',9999999999,0,1)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO sync_namespace_state(namespace,epoch,updated) VALUES('home:ann','old-epoch',1)", [])
            .unwrap();
        drop(conn);
        fs::create_dir_all(root.join("shared/photos")).unwrap();
        fs::write(root.join("shared/photos/a.jpg"), b"picture").unwrap();
        let target = temporary.path().join("usb");
        fs::create_dir(&target).unwrap();
        for (path, scope, owner, repository) in [
            (root.clone(), "system", "ann", "r-system"),
            (root.join("shared"), "shared", "ann", "r-shared"),
            (root.join("homes/ann"), "home", "ann", "r-ann"),
            (root.join("homes/gone"), "home", "gone", "r-gone"),
        ] {
            save(&path, &target, scope, owner, repository, keys).await;
        }
        (temporary, target, old)
    }
    fn empty_nas(temporary: &Path, name: &str) -> Config {
        let root = temporary.join(name);
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join(".shnas-rclone")).unwrap();
        let mut config = Config::test(&root);
        config.root = root.clone();
        config.db = root.join(DATABASE);
        config
    }

    #[tokio::test]
    async fn a_lost_nas_comes_back_on_an_empty_server() {
        let keys = keys(1);
        let (temporary, target, old) = saved_nas(&keys).await;
        let location = target.to_str().unwrap();
        // The old server is gone. Nothing but the location and the keys is left.
        fs::rename(&old.root, temporary.path().join("burnt")).unwrap();
        let config = empty_nas(temporary.path(), "new");
        let result = restore(&config, location, i64::MAX, &keys).await.unwrap();
        assert_eq!(
            (result["accounts"].as_u64(), result["parts"].as_u64()),
            (Some(3), Some(3)),
            "ann, ben and the first administrator"
        );
        assert_eq!(
            result["without_backup"],
            json!(["home:admin", "home:ben-name", "team:Family", "vaults"]),
            "what is lost has to be said"
        );
        assert_eq!(result["left_out"][0]["owner_id"], "gone");
        assert_eq!(fs::read(config.root.join("homes/ann/own.txt")).unwrap(), b"of ann");
        assert_eq!(fs::read(config.root.join("shared/photos/a.jpg")).unwrap(), b"picture");
        assert!(
            config.root.join("homes/ben").is_dir()
                && config.root.join("teams/family-1").is_dir()
                && !config.root.join("homes/gone").exists()
                && !config.root.join(WORK).exists()
        );
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        assert_eq!(conn.query_row("SELECT revoked FROM sessions WHERE id='s'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_ne!(
            conn.query_row("SELECT epoch FROM sync_namespace_state WHERE namespace='home:ann'", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "old-epoch"
        );
        drop(conn);
        // Never over existing data.
        assert_eq!(
            restore(&config, location, i64::MAX, &keys).await.unwrap_err().to_string().split(':').next().unwrap(),
            "recovery-data-folder-not-empty"
        );
        assert_eq!(fs::read(config.root.join("homes/ann/own.txt")).unwrap(), b"of ann");
    }

    #[tokio::test]
    async fn wrong_keys_and_a_wrong_place_are_told_apart() {
        let right = keys(1);
        let (temporary, target, _old) = saved_nas(&right).await;
        let config = empty_nas(temporary.path(), "new");
        assert_eq!(
            restore(&config, target.to_str().unwrap(), i64::MAX, &keys(5)).await.unwrap_err().to_string(),
            "recovery-keys-do-not-match"
        );
        let nothing = temporary.path().join("nothing");
        fs::create_dir(&nothing).unwrap();
        assert_eq!(
            restore(&config, nothing.to_str().unwrap(), i64::MAX, &right).await.unwrap_err().to_string(),
            "recovery-no-backups-found"
        );
        assert_eq!(
            restore(&config, target.to_str().unwrap(), 5, &right).await.unwrap_err().to_string(),
            "recovery-no-backups-found"
        );
        assert!(!config.db.exists());
    }

    #[tokio::test]
    async fn an_interrupted_recovery_can_be_started_again() {
        let keys = keys(1);
        let (temporary, target, _old) = saved_nas(&keys).await;
        let config = empty_nas(temporary.path(), "new");
        // Stopped between the last steps: a folder is in place, the database is not.
        let work = config.root.join(WORK);
        fs::create_dir(&work).unwrap();
        fs::write(work.join("moving"), "shared\nhomes").unwrap();
        fs::create_dir(config.root.join("shared")).unwrap();
        fs::write(config.root.join("shared/half"), b"x").unwrap();
        restore(&config, target.to_str().unwrap(), i64::MAX, &keys).await.unwrap();
        assert!(
            config.root.join("shared/photos/a.jpg").is_file()
                && !config.root.join("shared/half").exists()
                && config.db.is_file()
        );
    }
}
