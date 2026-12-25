use crate::{
    auth::{self, SessionUser},
    comments,
    config::Config,
    content_identity, db, files, paths, perf, security,
};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs,
    io::{self, Read},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct TrashRow {
    pub id: String,
    pub owner_id: String,
    pub scope: String,
    pub path: String,
    pub storage: String,
}

#[derive(Clone, Debug)]
struct MutationJournal {
    id: String,
    actor_id: String,
    scope: String,
    operation: String,
    source_path: String,
    target_path: String,
    source_device: i64,
    source_inode: i64,
    source_mode: i64,
    source_sha256: String,
}

fn audit_tx(conn: &Connection, actor: &str, action: &str, path: &str, detail: Value) -> Result<()> {
    let text = serde_json::to_string(&detail).unwrap_or_else(|_| "{}".into());
    conn.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)",
        params![actor, action, path, text, auth::now()],
    )?;
    Ok(())
}

pub fn audit_event(config: &Config, actor: &str, action: &str, path: &str, detail: Value) -> Result<()> {
    let conn = db::open(&config.db)?;
    audit_tx(&conn, actor, action, path, detail)
}

/// Rows of ?3 in the folder ?4, or of everyone when it is not a home folder.
const KNOWN_BY: &str = "scope=?4 AND (owner_id=?3 OR ?4='shared' OR ?4 LIKE 'team:%')";

fn metadata_rename_tx(conn: &Connection, owner: &str, scope: &str, old_path: &str, new_path: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM file_metadata WHERE owner_id=? AND scope=? AND (path=? OR instr(path,?)=1)",
        params![owner, scope, new_path, format!("{new_path}/")],
    )?;
    // In a folder used by several people, everyone's tags and stars go along.
    conn.execute(
        &format!("UPDATE OR REPLACE file_metadata SET path=?1||substr(path,length(?2)+1) WHERE {KNOWN_BY} AND instr(path,?2||'/')=1"),
        params![new_path, old_path, owner, scope],
    )?;
    conn.execute(
        &format!("UPDATE OR REPLACE file_metadata SET path=?1 WHERE {KNOWN_BY} AND path=?2"),
        params![new_path, old_path, owner, scope],
    )?;
    Ok(())
}

/// What a program has left in the hidden `.uploads` folders under a name it made up: a word and a token.
pub fn unfinished(data: &Path, word: &'static str, token: usize) -> impl Iterator<Item = PathBuf> {
    let folders = ["homes", "teams"].into_iter().filter_map(|kind| fs::read_dir(data.join(kind)).ok()).flatten();
    let places: Vec<_> = folders.flatten().map(|entry| entry.path()).chain([data.join("shared")]).collect();
    let entries = places.into_iter().filter_map(|place| fs::read_dir(place.join(".uploads")).ok()).flatten().flatten();
    entries.filter_map(move |entry| {
        let name = entry.file_name();
        let made_up = name.to_str()?.strip_prefix(word)?;
        let ours = made_up.len() == token && made_up.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
        ours.then(|| entry.path())
    })
}
pub fn internal_dir(root: &Path, name: &str) -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let path = root.join(name);
    let created = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => bail!("internal-storage-invalid"),
        Ok(_) => false,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => true,
                // Parallel upload parts may create the same directory. Accept
                // the race only after the same no-symlink/type checks below.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
                Err(e) => return Err(e.into()),
            }
        }
        Err(e) => return Err(e.into()),
    };
    if created {
        // Change permissions on an opened directory, never on a possibly
        // retargeted path. Existing directories keep their original mode.
        let dir = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        dir.set_permissions(fs::Permissions::from_mode(0o770))?;
    }
    let meta = fs::symlink_metadata(&path)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        bail!("internal-storage-invalid")
    }
    Ok(path)
}

pub fn require_scope_write(config: &Config, user: &SessionUser, scope: &str) -> Result<()> {
    auth::scope_write_root(config, user, scope).map(|_| ())
}

pub fn quota_owner_id(user: &SessionUser, scope: &str) -> Option<String> {
    // Shared/team uploads still need an actor-owned reservation when the
    // appliance quota is enabled. The scope itself decides whether a
    // personal quota is applied inside `check_quota`.
    if scope == "shared" || scope.starts_with("team:") {
        Some(user.id.clone())
    } else if scope == "home" {
        Some(user.id.clone())
    } else {
        scope.strip_prefix("home:").map(ToOwned::to_owned)
    }
}

pub fn mutation_boundary(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    raw_path: &str,
    allow_root: bool,
) -> Result<(PathBuf, PathBuf, Option<String>)> {
    let root = auth::scope_write_root(config, user, scope)?;
    let target = paths::user_path(&root, raw_path)?;
    if !allow_root && fs::canonicalize(&target).ok().as_ref() == fs::canonicalize(&root).ok().as_ref() {
        bail!("scope-root-mutation-forbidden")
    }
    Ok((root, target, quota_owner_id(user, scope)))
}

fn reservation_token() -> String {
    hex::encode(rand::random::<[u8; 16]>())
}

const QUOTA_RESERVATION_TTL: i64 = 7 * 24 * 60 * 60;

pub fn check_quota(
    config: &Config,
    owner_id: Option<&str>,
    root: &Path,
    scope: &str,
    increase: u64,
) -> Result<Option<String>> {
    check_quota_inner(config, owner_id, root, scope, increase)
}

/// Direct uploads use the same durable reservation policy as other writers.
pub fn check_quota_fast(
    config: &Config,
    owner_id: Option<&str>,
    root: &Path,
    scope: &str,
    increase: u64,
) -> Result<Option<String>> {
    check_quota_inner(config, owner_id, root, scope, increase)
}

/// A separate physical guard covers operational staging and external writers.
/// Existing staged bytes may also have reservations: conservative rejection is
/// preferable to accepting a payload that cannot fit on the target filesystem.
pub(crate) fn disk_admits(available: u64, increase: u64, reserved: u64, floor: u64) -> bool {
    increase.checked_add(reserved).and_then(|v| v.checked_add(floor)).is_some_and(|needed| needed <= available)
}
pub(crate) fn require_disk_capacity(root: &Path, increase: u64, reserved: u64) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(root.as_os_str().as_bytes())?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        bail!("storage-capacity-unavailable")
    }
    let stat = unsafe { stat.assume_init() };
    let available = (stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64);
    let floor =
        std::env::var("NAS_MIN_FREE_BYTES").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(512 * 1024 * 1024);
    if !disk_admits(available, increase, reserved, floor) {
        bail!("storage-space-low")
    }
    Ok(())
}

/// Seconds a personal usage ledger may be reused before a full rescan. Writers
/// that bypass admission become visible at the latest after this window.
fn quota_ledger_ttl() -> i64 {
    std::env::var("NAS_QUOTA_LEDGER_TTL")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|v| *v >= 0)
        .unwrap_or(30)
}

fn check_quota_inner(
    config: &Config,
    owner_id: Option<&str>,
    root: &Path,
    scope: &str,
    increase: u64,
) -> Result<Option<String>> {
    let shared = scope == "shared";
    if shared && increase == 0 {
        return Ok(None);
    };
    let team = scope.strip_prefix("team:");
    let team_limit = if let Some(folder) = team {
        let conn = db::open(&config.db)?;
        conn.query_row("SELECT quota_bytes FROM team_folders WHERE id=?", params![folder], |r| r.get::<_, i64>(0))
            .optional()?
            .unwrap_or(0)
            .max(0) as u64
    } else {
        0
    };
    let personal = !shared && team.is_none();
    let needs_reservation = config.total_quota_bytes > 0 || team_limit > 0 || personal || shared;
    if !needs_reservation {
        return Ok(None);
    }
    let Some(owner_id) = owner_id else { return Ok(None) };

    let mut conn = db::open(&config.db)?;
    without_waiting(&mut conn, |conn| {
        reserve_quota_in(config, conn, owner_id, root, scope, increase, team_limit, personal, shared)
    })
}
/// A reservation only guards bytes that are still in flight. If power is lost the upload is lost with it,
/// and a row that comes back ends by itself. So these commits do not wait for the disk; the next one that
/// does makes them durable as well. This saves two waits per upload.
fn without_waiting<T>(conn: &mut Connection, work: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    let result = work(conn);
    conn.pragma_update(None, "synchronous", "FULL")?;
    result
}

fn with_reservations(tx: &Connection, scope: &str, used: u64) -> Result<u64> {
    let reserved: i64 =
        tx.query_row("SELECT COALESCE(SUM(bytes),0) FROM quota_reservations WHERE scope=?", params![scope], |r| {
            r.get(0)
        })?;
    Ok(used.saturating_add(reserved.max(0) as u64))
}
/// For whoever changes a limit: writes made while there was none are missing from the old count.
pub fn forget_quota_ledger(conn: &Connection, scope: &str) -> Result<()> {
    conn.execute("DELETE FROM settings WHERE name=?", params![format!("quota:{scope}_ledger")])?;
    Ok(())
}
/// Same rule as the personal ledger: a count of the whole tree is reused for a short time and
/// every admitted write is added to it, so it can only be too high. A refusal always counts
/// again first. Without a limit there is nothing to count.
fn admit_against_ledger(
    tx: &Connection,
    name: &str,
    limit: u64,
    increase: u64,
    timestamp: i64,
    refusal: &'static str,
    count: impl FnOnce() -> Result<u64>,
) -> Result<()> {
    if limit == 0 {
        return Ok(());
    }
    let recorded = tx
        .prepare_cached("SELECT value FROM settings WHERE name=?")?
        .query_row(params![name], |r| r.get::<_, String>(0))
        .optional()?
        .and_then(|raw| {
            let (bytes, calculated) = raw.split_once(':')?;
            Some((bytes.parse::<u64>().ok()?, calculated.parse::<i64>().ok()?))
        })
        .filter(|(_, calculated)| *calculated <= timestamp && timestamp - *calculated < quota_ledger_ttl());
    let (used, calculated) = match recorded {
        Some((bytes, calculated)) if bytes.saturating_add(increase) <= limit => (bytes, calculated),
        _ => (count()?, timestamp),
    };
    if used.saturating_add(increase) > limit {
        bail!(refusal)
    }
    tx.prepare_cached("INSERT OR REPLACE INTO settings(name,value) VALUES(?,?)")?
        .execute(params![name, format!("{}:{calculated}", used.saturating_add(increase))])?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn reserve_quota_in(
    config: &Config,
    conn: &mut rusqlite::Connection,
    owner_id: &str,
    root: &Path,
    scope: &str,
    increase: u64,
    team_limit: u64,
    personal: bool,
    shared: bool,
) -> Result<Option<String>> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let current_root = mutation_root(config, owner_id, scope, &tx)?;
    if fs::canonicalize(root)? != fs::canonicalize(&current_root)? {
        bail!("namespace-location-changed")
    }
    let timestamp = auth::now();
    tx.execute("DELETE FROM quota_reservations WHERE expires>0 AND expires<=?", params![timestamp])?;

    let reserved_disk: i64 = tx.query_row("SELECT COALESCE(SUM(bytes),0) FROM quota_reservations", [], |r| r.get(0))?;
    require_disk_capacity(root, increase, reserved_disk.max(0) as u64)?;

    if config.total_quota_bytes > 0 {
        admit_against_ledger(
            &tx,
            "quota:appliance_ledger",
            config.total_quota_bytes,
            increase,
            timestamp,
            "appliance-quota-exceeded",
            || files::enforcement_total_usage_with_connection(config, &tx),
        )?;
    }

    let personal_used = if shared {
        let limit = files::shared_quota_limit_with_connection(&tx)?;
        admit_against_ledger(&tx, "quota:shared_ledger", limit, increase, timestamp, "shared-quota-exceeded", || {
            with_reservations(&tx, scope, files::checked_shared_usage(root)?)
        })?;
        None
    } else if personal {
        let state = tx
            .query_row("SELECT quota_bytes,state FROM users WHERE id=?", params![owner_id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .optional()?
            .context("user-not-found")?;
        if state.1 != "active" {
            bail!("account-not-active")
        }
        let limit = state.0.max(0) as u64;
        // Ledger: user_usage.bytes = last full scan + pending reservations at that
        // moment + every increase admitted since. It only over-counts (deletes,
        // failed uploads) until the next scan, so a fresh value is safe to admit
        // against; a would-be refusal always rescans so freed space is honoured.
        let ledger: Option<(i64, i64)> = tx
            .query_row("SELECT bytes,calculated FROM user_usage WHERE user_id=?", params![owner_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let fresh = ledger
            .filter(|(_, calculated)| {
                timestamp.saturating_sub(*calculated) < quota_ledger_ttl() && *calculated <= timestamp
            })
            .map(|(bytes, _)| bytes.max(0) as u64);
        let (value, calculated) = match fresh {
            // The ledger skips the tree scan, not the source check: a vault root that
            // became unreadable must still fail closed instead of admitting the write.
            Some(bytes) if bytes.saturating_add(increase) <= limit => {
                files::require_vault_source(config, owner_id)?;
                perf::quota_usage_reused();
                (bytes, None)
            }
            _ => {
                let mut value = files::checked_enforcement_usage(root)?;
                value = value.saturating_add(files::checked_enforcement_vault_usage(config, owner_id)?);
                let reserved: i64 = tx.query_row(
                    "SELECT COALESCE(SUM(bytes),0) FROM quota_reservations WHERE user_id=?",
                    params![owner_id],
                    |r| r.get(0),
                )?;
                (value.saturating_add(reserved.max(0) as u64), Some(timestamp))
            }
        };
        if value.saturating_add(increase) > limit {
            bail!("quota-exceeded")
        }
        require_group_quota(config, &tx, owner_id, value, increase)?;
        Some((value.saturating_add(increase), calculated))
    } else if team_limit > 0 {
        admit_against_ledger(
            &tx,
            &format!("quota:{scope}_ledger"),
            team_limit,
            increase,
            timestamp,
            "folder-quota-exceeded",
            || with_reservations(&tx, scope, files::checked_enforcement_usage(root)?),
        )?;
        None
    } else {
        None
    };

    let rid = reservation_token();
    match personal_used {
        Some((used, Some(calculated))) => {
            tx.execute(
                "INSERT OR REPLACE INTO user_usage VALUES(?,?,?)",
                params![owner_id, used.min(i64::MAX as u64) as i64, calculated],
            )?;
        }
        Some((used, None)) => {
            tx.execute(
                "UPDATE user_usage SET bytes=? WHERE user_id=?",
                params![used.min(i64::MAX as u64) as i64, owner_id],
            )?;
        }
        None => {}
    }
    tx.execute(
        "INSERT INTO quota_reservations(id,user_id,scope,bytes,created,expires) VALUES(?,?,?,?,?,?)",
        params![rid, owner_id, scope, increase as i64, timestamp, timestamp + QUOTA_RESERVATION_TTL],
    )?;
    tx.commit()?;
    Ok(Some(rid))
}

/// Every group the owner belongs to with a non-zero ceiling must still fit the
/// members' combined personal storage (home + vault + pending personal reservations).
/// The members' own ledgers can only be too high, so their sum may admit; a refusal counts
/// everyone again first, the owner included, so that freed space is honoured.
fn require_group_quota(config: &Config, tx: &Connection, owner_id: &str, owner_used: u64, increase: u64) -> Result<()> {
    let groups = {
        let mut s=tx.prepare("SELECT g.id,g.quota_bytes FROM groups g JOIN group_members m ON m.group_id=g.id WHERE m.user_id=? AND g.quota_bytes>0")?;
        s.query_map(params![owner_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (group, limit) in groups {
        let limit = limit.max(0) as u64;
        let mut used = owner_used;
        for member in group_members(tx, &group)? {
            if member != owner_id {
                used = used.saturating_add(member_ledger(config, tx, &member)?);
            }
        }
        if used.saturating_add(increase) > limit
            && group_member_usage(config, tx, &group)?.saturating_add(increase) > limit
        {
            bail!("group-quota-exceeded")
        }
    }
    Ok(())
}
/// The ledger of a member who is not uploading right now, counted anew once it is too old.
fn member_ledger(config: &Config, tx: &Connection, member: &str) -> Result<u64> {
    let timestamp = auth::now();
    let recorded = tx
        .prepare_cached("SELECT bytes FROM user_usage WHERE user_id=? AND calculated<=? AND calculated>?")?
        .query_row(params![member, timestamp, timestamp - quota_ledger_ttl()], |r| r.get::<_, i64>(0))
        .optional()?;
    if let Some(bytes) = recorded {
        mutation_root(config, member, "home", tx)?;
        files::require_vault_source(config, member)?;
        perf::quota_usage_reused();
        return Ok(bytes.max(0) as u64);
    }
    let reserved: i64 =
        tx.query_row("SELECT COALESCE(SUM(bytes),0) FROM quota_reservations WHERE user_id=?", params![member], |r| {
            r.get(0)
        })?;
    let used = personal_usage(config, tx, member)?.saturating_add(reserved.max(0) as u64);
    tx.execute(
        "INSERT OR REPLACE INTO user_usage VALUES(?,?,?)",
        params![member, used.min(i64::MAX as u64) as i64, timestamp],
    )?;
    Ok(used)
}
/// Bytes of a home folder that may not exist yet and of the vault.
fn personal_usage(config: &Config, conn: &Connection, member: &str) -> Result<u64> {
    let root = mutation_root(config, member, "home", conn)?;
    let home = match fs::symlink_metadata(&root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        _ => files::checked_enforcement_usage(&root)?,
    };
    Ok(home.saturating_add(files::checked_enforcement_vault_usage(config, member)?))
}
fn group_members(conn: &Connection, group: &str) -> Result<Vec<String>> {
    Ok(conn
        .prepare_cached("SELECT user_id FROM group_members WHERE group_id=?")?
        .query_map(params![group], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}
/// Combined personal usage of a group's members, counted exactly as admission
/// counts it, so the admin view and enforcement never disagree.
pub fn group_usage(config: &Config, group_id: &str) -> Result<u64> {
    let conn = db::open_readonly(&config.db)?;
    group_member_usage(config, &conn, group_id)
}
fn group_member_usage(config: &Config, conn: &Connection, group: &str) -> Result<u64> {
    let mut used = 0u64;
    for member in &group_members(conn, group)? {
        let reserved:i64=conn.query_row("SELECT COALESCE(SUM(bytes),0) FROM quota_reservations WHERE user_id=? AND (scope='home' OR scope LIKE 'home:%')",params![member],|r|r.get(0))?;
        used = used.saturating_add(personal_usage(config, conn, member)?).saturating_add(reserved.max(0) as u64);
    }
    Ok(used)
}

pub fn release_quota(config: &Config, reservation: Option<&str>) {
    if let Some(rid) = reservation {
        if let Ok(mut conn) = db::open(&config.db) {
            let _ = without_waiting(&mut conn, |conn| {
                Ok(conn.execute("DELETE FROM quota_reservations WHERE id=?", params![rid])?)
            });
        }
    }
}

/// Release a reservation and fold the bytes that actually landed into the
/// cached enforcement total for `root`.
///
/// Callers pass the signed byte delta the completed operation applied to the
/// tree, so the next quota check sees the new size without walking it again.
pub fn release_quota_committed(config: &Config, reservation: Option<&str>, root: &Path, delta: i64) {
    release_quota(config, reservation);
    files::note_enforcement_usage_delta(root, delta);
    // The appliance-wide total is cached under the appliance root, so a write
    // that lands inside a scope has to be folded in there too. Without this the
    // cached appliance total would drift low until the TTL forced a rescan.
    if root != config.root {
        files::note_enforcement_usage_delta(&config.root, delta);
    }
}

pub fn growth_size(path: &Path) -> u64 {
    if path.is_dir() { files::usage(path) } else { path.metadata().map(|m| m.len()).unwrap_or(0) }
}

pub fn cooperative_permissions(path: &Path) -> Result<()> {
    let mut entries = vec![path.to_path_buf()];
    if path.is_dir() {
        for entry in walkdir::WalkDir::new(path).follow_links(false).into_iter().filter_map(Result::ok).skip(1) {
            entries.push(entry.path().to_path_buf());
        }
    }
    for entry in entries {
        let Ok(meta) = fs::symlink_metadata(&entry) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        let mode = meta.permissions().mode();
        let wanted = mode | 0o060 | if meta.is_dir() { 0o010 } else { 0 };
        if wanted != mode {
            let _ = fs::set_permissions(&entry, fs::Permissions::from_mode(wanted));
        }
    }
    Ok(())
}

pub fn rename_noreplace(src: &Path, dst: &Path) -> Result<()> {
    let source = CString::new(src.as_os_str().as_bytes())?;
    let target = CString::new(dst.as_os_str().as_bytes())?;
    #[cfg(target_os = "linux")]
    {
        let rc = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                source.as_ptr(),
                libc::AT_FDCWD,
                target.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        Err(error.into())
    }
    #[cfg(not(target_os = "linux"))]
    bail!("atomic-no-replace-unsupported")
}

pub fn is_exists_error(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<io::Error>()
        .is_some_and(|e| e.kind() == io::ErrorKind::AlreadyExists || e.raw_os_error() == Some(libc::EEXIST))
}

fn has_symlink(path: &Path) -> bool {
    if fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
        return true;
    }
    if path.is_dir() {
        return walkdir::WalkDir::new(path)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
            .any(|e| e.file_type().is_symlink());
    }
    false
}

pub fn copy_noreplace(src: &Path, dst: &Path) -> Result<()> {
    copy_noreplace_verified(src, dst, &mut || Ok(()))
}

/// Same as [`copy_noreplace`] but runs `verify` after the payload is staged and
/// immediately before the destination is published. Callers use this to assert
/// the source did not change while the copy ran without paying for a second
/// staging directory around the whole operation.
pub fn copy_noreplace_verified(src: &Path, dst: &Path, verify: &mut dyn FnMut() -> Result<()>) -> Result<()> {
    if has_symlink(src) {
        bail!("symlink-copy-forbidden")
    }
    let parent = dst.parent().context("invalid-destination")?;
    // Single-file copies are the common case and do not need a staging
    // directory. Creating and removing one costs two extra directory metadata
    // updates on the destination parent per copy, which dominated the cost of
    // copying a small file. Stage into a sibling temp file instead and keep the
    // same publish step: the destination only ever appears via the atomic
    // no-replace rename, and a crash leaves a hidden temp file rather than a
    // partially written destination.
    if !src.is_dir() {
        let name = dst.file_name().and_then(|value| value.to_str()).context("invalid-destination")?;
        let temp = loop {
            let candidate = parent.join(format!(".{}.{}.copy", name, hex::encode(rand::random::<[u8; 16]>())));
            match fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&candidate) {
                Ok(_) => break candidate,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        };
        let staged = (|| -> Result<()> {
            fs::copy(src, &temp)?;
            fs::set_permissions(&temp, src.metadata()?.permissions())?;
            if has_symlink(&temp) {
                bail!("symlink-copy-forbidden")
            }
            cooperative_permissions(&temp)?;
            Ok(())
        })();
        if let Err(error) = staged {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        if let Err(error) = verify() {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        if let Err(error) = rename_noreplace(&temp, dst) {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        return Ok(());
    }
    let staging = tempfile::Builder::new().prefix(".shnas-copy-").tempdir_in(parent)?;
    let payload = staging.path().join("payload");
    {
        fs::create_dir(&payload)?;
        fs::set_permissions(&payload, src.metadata()?.permissions())?;
        for entry in walkdir::WalkDir::new(src).follow_links(false).min_depth(1).into_iter() {
            let entry = entry?;
            if entry.file_type().is_symlink() {
                bail!("symlink-copy-forbidden")
            }
            let rel = entry.path().strip_prefix(src)?;
            let target = payload.join(rel);
            if entry.file_type().is_dir() {
                fs::create_dir(&target)?;
                fs::set_permissions(&target, entry.metadata()?.permissions())?;
            } else if entry.file_type().is_file() {
                fs::copy(entry.path(), &target)?;
                fs::set_permissions(&target, entry.metadata()?.permissions())?;
            }
        }
    }
    if has_symlink(&payload) {
        bail!("symlink-copy-forbidden")
    }
    cooperative_permissions(&payload)?;
    verify()?;
    rename_noreplace(&payload, dst)
}

pub(crate) fn sha256_file(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hex::encode(hash.finalize()))
}

fn mutation_identity(path: &Path) -> Result<(i64, i64, i64, i64, i64, String)> {
    let meta = fs::symlink_metadata(path)?;
    let digest = if meta.is_file() { sha256_file(path)? } else { String::new() };
    let ctime_ns = meta.ctime().saturating_mul(1_000_000_000).saturating_add(meta.ctime_nsec());
    Ok((
        meta.dev() as i64,
        meta.ino() as i64,
        (meta.mode() & libc::S_IFMT) as i64,
        ctime_ns,
        meta.size() as i64,
        digest,
    ))
}

fn mutation_root(config: &Config, actor: &str, scope: &str, conn: &Connection) -> Result<PathBuf> {
    let namespace = if scope == "home" {
        format!("home:{actor}")
    } else if scope == "shared" || scope.starts_with("home:") || scope.starts_with("team:") {
        scope.to_owned()
    } else {
        bail!("forbidden")
    };
    crate::namespace_move::namespace_root_in(conn, config, &namespace, true)
}

fn journal_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MutationJournal> {
    Ok(MutationJournal {
        id: row.get("id")?,
        actor_id: row.get("actor_id")?,
        scope: row.get("scope")?,
        operation: row.get("operation")?,
        source_path: row.get("source_path")?,
        target_path: row.get("target_path")?,
        source_device: row.get("source_device")?,
        source_inode: row.get("source_inode")?,
        source_mode: row.get("source_mode")?,
        source_sha256: row.get::<_, Option<String>>("source_sha256")?.unwrap_or_default(),
    })
}

fn journal_identity_matches(journal: &MutationJournal, path: &Path) -> bool {
    mutation_identity(path)
        .map(|i| {
            i.0 == journal.source_device
                && i.1 == journal.source_inode
                && i.2 == journal.source_mode
                && i.5 == journal.source_sha256
        })
        .unwrap_or(false)
}

pub fn prepare_mutation(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    operation: &str,
    old_path: &str,
    new_path: &str,
    root: &Path,
) -> Result<String> {
    require_scope_write(config, user, scope)?;
    paths::user_path(root, new_path)?;
    let ident = security::random_token(24);
    let now = auth::now();
    let identity = mutation_identity(&paths::user_path(root, old_path)?)?;
    let conn = db::open(&config.db)?;
    conn.execute("INSERT INTO mutation_journal(id,actor_id,scope,operation,source_path,target_path,state,created,updated,source_device,source_inode,source_mode,source_ctime_ns,source_size,source_sha256) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",params![ident,user.id,scope,operation,old_path,new_path,"prepared",now,now,identity.0,identity.1,identity.2,identity.3,identity.4,identity.5])?;
    Ok(ident)
}

pub fn discard_mutation(config: &Config, ident: &str) {
    if let Ok(conn) = db::open(&config.db) {
        let _ = conn.execute("DELETE FROM mutation_journal WHERE id=? AND state='prepared'", params![ident]);
    }
}

fn finalize_mutation_tx(config: &Config, conn: &Connection, journal: &MutationJournal) -> Result<()> {
    let root = mutation_root(config, &journal.actor_id, &journal.scope, conn)?;
    let target = paths::safe_path(&root, &&journal.target_path)?;
    if !journal_identity_matches(journal, &target) {
        bail!("mutation-identity-conflict")
    }
    metadata_rename_tx(conn, &journal.actor_id, &journal.scope, &journal.source_path, &journal.target_path)?;
    let known = params![journal.target_path, journal.source_path, journal.actor_id, journal.scope];
    conn.execute(
        &format!("UPDATE OR REPLACE media_assets SET path=?1||substr(path,length(?2)+1) WHERE {KNOWN_BY} AND instr(path,?2||'/')=1"),
        known,
    )?;
    conn.execute(&format!("UPDATE OR REPLACE media_assets SET path=?1 WHERE {KNOWN_BY} AND path=?2"), known)?;
    if journal.scope == "shared" {
        for table in ["shared_path_owners", "guest_file_credentials", "shared_expiries"] {
            let descendant = format!("UPDATE OR REPLACE {table} SET path=?||substr(path,?) WHERE instr(path,?)=1");
            conn.execute(
                &descendant,
                params![
                    journal.target_path,
                    (journal.source_path.chars().count() + 1) as i64,
                    format!("{}/", journal.source_path)
                ],
            )?;
            let exact = format!("UPDATE OR REPLACE {table} SET path=? WHERE path=?");
            conn.execute(&exact, params![journal.target_path, journal.source_path])?;
        }
    }
    let namespace = content_identity::namespace(&journal.actor_id, &journal.scope);
    let now = auth::now();
    comments::rename_tx(conn, &namespace, &journal.source_path, &journal.target_path)?;
    conn.execute(
        "UPDATE OR REPLACE content_identities SET path=?||substr(path,?) WHERE namespace=? AND instr(path,?)=1",
        params![
            journal.target_path,
            (journal.source_path.chars().count() + 1) as i64,
            namespace,
            format!("{}/", journal.source_path)
        ],
    )?;
    conn.execute(
        "UPDATE OR REPLACE content_identities SET path=?,updated=? WHERE namespace=? AND path=?",
        params![journal.target_path, now, namespace, journal.source_path],
    )?;
    conn.execute("INSERT INTO catalog_state(namespace,generation,last_scan,dirty,updated) VALUES(?,0,0,1,?) ON CONFLICT(namespace) DO UPDATE SET dirty=1,updated=excluded.updated",params![namespace,now])?;
    conn.execute(
        "INSERT INTO core_events(namespace,kind,path,old_path,detail,created) VALUES(?,?,?,?,?,?)",
        params![
            namespace,
            format!("file.{}", journal.operation),
            journal.target_path,
            journal.source_path,
            json!({"mutation_id":journal.id}).to_string(),
            now
        ],
    )?;
    perf::core_event();
    audit_tx(
        conn,
        &journal.actor_id,
        &format!("file.{}", journal.operation),
        &journal.target_path,
        json!({"mutation_id":journal.id}),
    )?;
    conn.execute(
        "UPDATE mutation_journal SET state='committed',updated=? WHERE id=? AND state='prepared'",
        params![now, journal.id],
    )?;
    Ok(())
}

pub fn finalize_mutation(config: &Config, ident: &str) -> Result<()> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let journal = tx
        .query_row("SELECT * FROM mutation_journal WHERE id=? AND state='prepared'", params![ident], journal_from_row)
        .optional()?;
    if let Some(journal) = journal {
        finalize_mutation_tx(config, &tx, &journal)?;
    }
    tx.commit()?;
    Ok(())
}

fn reconcile_mutation(config: &Config, conn: &Connection, journal: &MutationJournal) -> Result<bool> {
    let root = mutation_root(config, &journal.actor_id, &journal.scope, conn)?;
    let source = paths::safe_path(&root, &&journal.source_path)?;
    let target = paths::safe_path(&root, &&journal.target_path)?;
    let source_exists = fs::symlink_metadata(&source).is_ok();
    let target_exists = fs::symlink_metadata(&target).is_ok();
    if target_exists && !source_exists && journal_identity_matches(journal, &target) {
        finalize_mutation_tx(config, conn, journal)?;
        return Ok(true);
    }
    if source_exists && !target_exists && journal_identity_matches(journal, &source) {
        conn.execute("DELETE FROM mutation_journal WHERE id=?", params![journal.id])?;
        return Ok(true);
    }
    Ok(false)
}

pub fn reconcile_mutation_journal(config: &Config) -> Result<()> {
    let mut conn = db::open(&config.db)?;
    let mut tx = conn.transaction()?;
    let journals = {
        let mut stmt = tx.prepare("SELECT * FROM mutation_journal WHERE state='prepared' ORDER BY created,id")?;
        stmt.query_map([], journal_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for journal in journals {
        // One entry that cannot be finished must not keep the whole server from starting.
        let step = tx.savepoint()?;
        match reconcile_mutation(config, &step, &journal) {
            Ok(true) => step.commit()?,
            outcome => {
                drop(step);
                if let Err(error) = outcome {
                    eprintln!("mutation {} could not be finished: {error:#}", journal.id);
                }
                audit_tx(
                    &tx,
                    &journal.actor_id,
                    &format!("file.{}.recovery_failed", journal.operation),
                    &journal.target_path,
                    json!({"mutation_id":journal.id}),
                )?;
                tx.execute(
                    "UPDATE mutation_journal SET state='failed',updated=? WHERE id=?",
                    params![auth::now(), journal.id],
                )?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

pub fn require_shared_owner(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    path: &str,
    recursive: bool,
) -> Result<()> {
    if scope != "shared" || user.role == "admin" || user.guest {
        return Ok(());
    }
    let conn = db::open_readonly(&config.db)?;
    let owner = conn
        .query_row("SELECT owner_id FROM shared_path_owners WHERE path=?", params![path], |r| r.get::<_, String>(0))
        .optional()?;
    if owner.as_deref() != Some(&user.id) {
        bail!("shared-owner-required")
    }
    if recursive {
        let foreign: i64 = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM shared_path_owners WHERE instr(path,?)=1 AND owner_id<>? LIMIT 1)",
            params![format!("{path}/"), user.id],
            |r| r.get(0),
        )?;
        if foreign != 0 {
            bail!("shared-owner-required")
        }
    }
    Ok(())
}

pub fn register_shared_owner(config: &Config, owner: &str, path: &str) -> Result<()> {
    let conn = db::open(&config.db)?;
    conn.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,?) ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id,created=excluded.created",params![path,owner,auth::now()])?;
    Ok(())
}

/// Whoever makes a copy owns it, with everything in it. An administrator may copy what others own.
pub fn register_shared_copy_owners(config: &Config, user: &SessionUser, source: &str, destination: &str) -> Result<()> {
    let owner = user.id.as_str();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let owned = "SELECT EXISTS(SELECT 1 FROM shared_path_owners WHERE path=? AND owner_id=?)";
    if user.role != "admin" && !tx.query_row(owned, params![source, owner], |r| r.get::<_, bool>(0))? {
        bail!("shared-owner-required")
    }
    tx.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,?) ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id,created=excluded.created",params![destination,owner,auth::now()])?;
    let descendants = {
        let mut stmt = tx.prepare("SELECT path,created FROM shared_path_owners WHERE instr(path,?)=1")?;
        stmt.query_map(params![format!("{source}/")], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (path, stamp) in descendants {
        let suffix = &path[source.len()..];
        let target = format!("{destination}{suffix}");
        tx.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,?) ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id,created=excluded.created",params![target,owner,stamp])?;
    }
    tx.commit()?;
    Ok(())
}

fn prepare_trash_journal(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    operation: &str,
    trash_id: &str,
    source: &str,
    target: &str,
) -> Result<String> {
    let ident = security::random_token(24);
    let now = auth::now();
    let conn = db::open(&config.db)?;
    conn.execute("INSERT INTO trash_journal(id,actor_id,scope,operation,trash_id,source_path,target_path,state,created,updated) VALUES(?,?,?,?,?,?,?,?,?,?)",params![ident,user.id,scope,operation,trash_id,source,target,"prepared",now,now])?;
    Ok(ident)
}
fn commit_trash_journal_tx(conn: &Connection, ident: &str) -> Result<()> {
    conn.execute(
        "UPDATE trash_journal SET state='committed',updated=? WHERE id=? AND state='prepared'",
        params![auth::now(), ident],
    )?;
    Ok(())
}
fn discard_trash_journal(config: &Config, ident: &str) {
    if let Ok(conn) = db::open(&config.db) {
        let _ = conn.execute("DELETE FROM trash_journal WHERE id=? AND state='prepared'", params![ident]);
    }
}

/// Takes what is known about `path` along into the trash: everyone's tags and stars in a folder that
/// several people use, the photos, and who put which file into Shared.
fn remember_tx(conn: &Connection, trash: &str, owner: &str, scope: &str, path: &str) -> Result<()> {
    let here = format!("{KNOWN_BY} AND (path=?2 OR instr(path,?2||'/')=1)");
    let known = params![trash, path, owner, scope];
    conn.execute(&format!("INSERT INTO trash_file_metadata(trash_id,owner_id,path,tags,favorite,accessed) SELECT ?1,owner_id,path,tags,favorite,accessed FROM file_metadata WHERE {here}"), known)?;
    conn.execute(&format!("INSERT OR IGNORE INTO trash_media_assets(trash_id,id,owner_id,path,kind,size,modified,created,content_sha256,captured_at,mime,dated,latitude,longitude,place) SELECT ?1,id,owner_id,path,kind,size,modified,created,content_sha256,captured_at,mime,dated,latitude,longitude,place FROM media_assets WHERE {here}"), known)?;
    forget_tx(conn, owner, scope, path)?;
    if scope == "shared" {
        conn.execute("INSERT INTO trash_shared_owners(trash_id,path,owner_id,created) SELECT ?1,path,owner_id,created FROM shared_path_owners WHERE path=?2 OR instr(path,?2||'/')=1", params![trash, path])?;
        forget_shared_tx(conn, path)?;
    }
    Ok(())
}

/// Puts it back, except for accounts that are gone.
fn recall_tx(conn: &Connection, owner: &str, scope: &str, row: &TrashRow) -> Result<()> {
    forget_tx(conn, owner, scope, &row.path)?;
    conn.execute("INSERT INTO file_metadata(owner_id,scope,path,tags,favorite,accessed) SELECT owner_id,?2,path,tags,favorite,accessed FROM trash_file_metadata WHERE trash_id=?1 AND owner_id IN (SELECT id FROM users)", params![row.id, scope])?;
    // Without its row a photo is found again by the library; the file must come back either way.
    conn.execute("INSERT OR IGNORE INTO media_assets(id,owner_id,scope,path,kind,size,modified,created,content_sha256,captured_at,mime,dated,latitude,longitude,place) SELECT id,owner_id,?2,path,kind,size,modified,created,content_sha256,captured_at,mime,dated,latitude,longitude,place FROM trash_media_assets WHERE trash_id=?1 AND owner_id IN (SELECT id FROM users)", params![row.id, scope])?;
    if scope == "shared" {
        forget_shared_tx(conn, &row.path)?;
        conn.execute("INSERT INTO shared_path_owners(path,owner_id,created) SELECT path,owner_id,created FROM trash_shared_owners WHERE trash_id=? AND owner_id IN (SELECT id FROM users)", params![row.id])?;
    }
    Ok(())
}

fn forget_tx(conn: &Connection, owner: &str, scope: &str, path: &str) -> Result<()> {
    for table in ["file_metadata", "media_assets"] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE {KNOWN_BY} AND (path=?2 OR instr(path,?1)=1)"),
            params![format!("{path}/"), path, owner, scope],
        )?;
    }
    Ok(())
}

fn forget_shared_tx(conn: &Connection, path: &str) -> Result<()> {
    for table in ["shared_path_owners", "shared_expiries", "guest_file_credentials"] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE path=? OR instr(path,?)=1"),
            params![path, format!("{path}/")],
        )?;
    }
    Ok(())
}

pub fn move_to_trash(config: &Config, user: &SessionUser, scope: &str, root: &Path, source: &Path) -> Result<String> {
    if fs::symlink_metadata(source)?.file_type().is_symlink() {
        bail!("symlink-mutation-forbidden")
    }
    let original = files::rel(source, root)?;
    let tid = security::random_token(24);
    let storage = internal_dir(root, ".trash")?.join(&tid);
    let storage_rel = files::rel(&storage, root)?;
    let journal = prepare_trash_journal(config, user, scope, "move", &tid, &original, &storage_rel)?;
    if let Err(e) = rename_noreplace(source, &storage) {
        discard_trash_journal(config, &journal);
        return Err(e);
    }
    let noted = db::open(&config.db).and_then(|mut conn| {
        let tx = conn.transaction()?;
        trashed_tx(&tx, &tid, &user.id, scope, &original, &storage_rel, growth_size(&storage))?;
        commit_trash_journal_tx(&tx, &journal)?;
        Ok(tx.commit()?)
    });
    if let Err(error) = noted {
        // Nobody could find it in the trash without its row.
        if rename_noreplace(&storage, source).is_ok() {
            discard_trash_journal(config, &journal);
        }
        return Err(error);
    }
    Ok(tid)
}

fn trashed_tx(
    tx: &Connection,
    tid: &str,
    owner: &str,
    scope: &str,
    original: &str,
    storage: &str,
    size: u64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO trash VALUES(?,?,?,?,?,?,?)",
        params![tid, owner, scope, original, storage, size as i64, auth::now()],
    )?;
    remember_tx(tx, tid, owner, scope, original)?;
    audit_tx(tx, owner, "trash.move", original, json!({"trash_id":tid}))
}

fn trash_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TrashRow> {
    Ok(TrashRow {
        id: row.get("id")?,
        owner_id: row.get("owner_id")?,
        scope: row.get("scope")?,
        path: row.get("path")?,
        storage: row.get("storage")?,
    })
}

pub fn owned_trash(config: &Config, user: &SessionUser, scope: &str, ident: &str) -> Result<TrashRow> {
    let conn = db::open_readonly(&config.db)?;
    conn.query_row(
        "SELECT * FROM trash WHERE id=? AND owner_id=? AND scope=?",
        params![ident, user.id, scope],
        trash_from_row,
    )
    .optional()?
    .context("not-found")
}

pub fn restore_from_trash(config: &Config, user: &SessionUser, scope: &str, root: &Path, row: &TrashRow) -> Result<()> {
    if root != auth::scope_write_root(config, user, scope)? || row.owner_id != user.id || row.scope != scope {
        bail!("forbidden")
    }
    let storage = paths::safe_path(root, &row.storage)?;
    let destination = paths::user_path(root, &row.path)?;
    if fs::symlink_metadata(&destination).is_ok() {
        bail!("destination-exists")
    }
    let journal = prepare_trash_journal(config, user, scope, "restore", &row.id, &row.storage, &row.path)?;
    if let Err(e) = rename_noreplace(&storage, &destination) {
        discard_trash_journal(config, &journal);
        return Err(e);
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    recall_tx(&tx, &user.id, scope, row)?;
    audit_tx(&tx, &user.id, "trash.restore", &row.path, json!({"trash_id":row.id}))?;
    tx.execute("DELETE FROM trash WHERE id=? AND owner_id=? AND scope=?", params![row.id, user.id, scope])?;
    commit_trash_journal_tx(&tx, &journal)?;
    tx.commit()?;
    Ok(())
}

pub fn purge_from_trash(config: &Config, user: &SessionUser, scope: &str, root: &Path, row: &TrashRow) -> Result<()> {
    if root != auth::scope_write_root(config, user, scope)? || row.owner_id != user.id || row.scope != scope {
        bail!("forbidden")
    }
    let payload = paths::safe_path(root, &row.storage)?;
    let journal = prepare_trash_journal(config, user, scope, "purge", &row.id, &row.path, &row.storage)?;
    let remove = match fs::symlink_metadata(&payload) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => fs::remove_dir_all(&payload),
        Ok(_) => fs::remove_file(&payload),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    };
    if let Err(e) = remove {
        discard_trash_journal(config, &journal);
        return Err(e.into());
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM trash WHERE id=? AND owner_id=? AND scope=?", params![row.id, user.id, scope])?;
    audit_tx(&tx, &user.id, "trash.purged", &row.path, json!({"trash_id":row.id}))?;
    commit_trash_journal_tx(&tx, &journal)?;
    tx.commit()?;
    Ok(())
}

/// Deletes what somebody asked to delete. It goes to their trash, but guests have none: they share one
/// account, so what one of them deleted would be there for all of them.
pub fn delete(config: &Config, user: &SessionUser, scope: &str, root: &Path, source: &Path) -> Result<Value> {
    if user.guest {
        delete_shared_permanently(config, user, root, source)
    } else {
        Ok(json!({"trash_id":move_to_trash(config, user, scope, root, source)?}))
    }
}

fn delete_shared_permanently(config: &Config, user: &SessionUser, root: &Path, source: &Path) -> Result<Value> {
    files::invalidate_enforcement_usage(root);
    let meta = fs::symlink_metadata(source)?;
    if meta.file_type().is_symlink() {
        bail!("symlink-mutation-forbidden")
    };
    let original = files::rel(source, root)?;
    if meta.is_dir() {
        fs::remove_dir_all(source)?
    } else {
        fs::remove_file(source)?
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let pattern = format!("{original}/");
    tx.execute("DELETE FROM album_photos WHERE asset_id IN (SELECT id FROM media_assets WHERE scope='shared' AND (path=? OR instr(path,?)=1))",params![original,pattern])?;
    forget_tx(&tx, &user.id, "shared", &original)?;
    forget_shared_tx(&tx, &original)?;
    audit_tx(&tx, &user.id, "trash.purged", &original, json!({"permanent":true,"scope":"shared"}))?;
    tx.commit()?;
    Ok(json!({"permanent":true}))
}

pub fn list_trash(config: &Config, user: &SessionUser, scope: &str) -> Result<Value> {
    auth::scope_root(config, user, scope)?;
    let conn = db::open_readonly(&config.db)?;
    let rows = {
        let mut stmt =
            conn.prepare("SELECT id,path,size,created FROM trash WHERE owner_id=? AND scope=? ORDER BY created DESC")?;
        stmt.query_map(params![user.id,scope],|r|Ok(json!({"id":r.get::<_,String>(0)?,"path":r.get::<_,String>(1)?,"size":r.get::<_,i64>(2)?,"created":r.get::<_,i64>(3)?})))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let policy = crate::retention::policy_in(config, &conn)?;
    let days = if policy.automatic { policy.trash_days } else { 0 };
    let trash = rows
        .into_iter()
        .map(|mut v| {
            let created = v["created"].as_i64().unwrap_or(0);
            v.as_object_mut()
                .unwrap()
                .insert("expires".into(), json!(if days > 0 { created + days * 86400 } else { 0 }));
            v
        })
        .collect::<Vec<_>>();
    Ok(json!({"trash":trash,"retain_days":days}))
}

pub fn capture_version(config: &Config, user: &SessionUser, scope: &str, root: &Path, source: &Path) -> Result<String> {
    if root != auth::scope_write_root(config, user, scope)? {
        bail!("forbidden")
    }
    paths::user_path(root, &files::rel(source, root)?)?;
    let meta = fs::symlink_metadata(source)?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        bail!("version-file-required")
    };
    require_shared_owner(config, user, scope, &files::rel(source, root)?, false)?;
    let owner = quota_owner_id(user, scope);
    let reservation = check_quota(config, owner.as_deref(), root, scope, meta.len())?;
    let result = (|| {
        let vid = security::random_token(24);
        let storage = internal_dir(root, ".versions")?.join(&vid);
        copy_noreplace(source, &storage)?;
        let conn = db::open(&config.db)?;
        version_tx(&conn, user, scope, &vid, &files::rel(source, root)?, meta.len())?;
        audit_tx(&conn, &user.id, "version.capture", &files::rel(source, root)?, json!({}))?;
        Ok::<_, anyhow::Error>(vid)
    })();
    release_quota(config, reservation.as_deref());
    result
}

fn version_tx(conn: &Connection, user: &SessionUser, scope: &str, vid: &str, path: &str, size: u64) -> Result<()> {
    let name = Path::new(path).file_name().and_then(|v| v.to_str()).unwrap_or("");
    conn.execute(
        "INSERT INTO versions(id,path,storage,size,created,owner_id,scope,original_name) VALUES(?,?,?,?,?,?,?,?)",
        params![vid, path, format!(".versions/{vid}"), size as i64, auth::now(), user.id, scope, name],
    )?;
    Ok(())
}

/// Whether this person already has a version of the file that is not older than `since`.
pub fn version_since(config: &Config, user: &SessionUser, scope: &str, path: &str, since: i64) -> Result<bool> {
    let conn = db::open_readonly(&config.db)?;
    let there = "SELECT EXISTS(SELECT 1 FROM versions WHERE owner_id=? AND scope=? AND path=? AND created>=?)";
    Ok(conn.query_row(there, params![user.id, scope, path, since], |r| r.get(0))?)
}

/// Content that was just replaced becomes an earlier version of the file `path`. It is not copied: `displaced`
/// is where it is now, and it stays there when this fails.
pub fn keep_replaced(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    root: &Path,
    path: &str,
    displaced: &Path,
) -> Result<()> {
    let size = fs::symlink_metadata(displaced)?.len();
    let vid = security::random_token(24);
    let storage = internal_dir(root, ".versions")?.join(&vid);
    rename_noreplace(displaced, &storage)?;
    let noted = db::open(&config.db).and_then(|mut conn| {
        let tx = conn.transaction()?;
        version_tx(&tx, user, scope, &vid, path, size)?;
        audit_tx(&tx, &user.id, "version.capture", path, json!({}))?;
        Ok(tx.commit()?)
    });
    if noted.is_err() {
        rename_noreplace(&storage, displaced)?;
    }
    noted
}

/// The file `from` was moved over the file `to`, which goes on with everything that was known about it.
pub fn moved_over(config: &Config, user: &SessionUser, scope: &str, from: &str, to: &str) -> Result<()> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    forget_tx(&tx, &user.id, scope, from)?;
    if scope == "shared" {
        forget_shared_tx(&tx, from)?;
    }
    let namespace = content_identity::namespace(&user.id, scope);
    let now = auth::now();
    tx.execute("INSERT INTO catalog_state(namespace,generation,last_scan,dirty,updated) VALUES(?,0,0,1,?) ON CONFLICT(namespace) DO UPDATE SET dirty=1,updated=excluded.updated",params![namespace,now])?;
    tx.execute(
        "INSERT INTO core_events(namespace,kind,path,old_path,detail,created) VALUES(?,'file.move',?,?,'{}',?)",
        params![namespace, to, from, now],
    )?;
    audit_tx(&tx, &user.id, "file.move", to, json!({"replaced":true}))?;
    tx.commit()?;
    perf::core_event();
    Ok(())
}

pub fn list_versions(config: &Config, user: &SessionUser, scope: &str) -> Result<Value> {
    auth::scope_root(config, user, scope)?;
    let conn = db::open_readonly(&config.db)?;
    let rows = {
        let mut stmt=conn.prepare("SELECT id,path,size,created,EXISTS(SELECT 1 FROM sync_replacements replacement WHERE replacement.version_id=versions.id) FROM versions WHERE owner_id=? AND scope=? ORDER BY created DESC,rowid DESC")?;
        stmt.query_map(params![user.id,scope],|r|Ok(json!({"id":r.get::<_,String>(0)?,"path":r.get::<_,String>(1)?,"size":r.get::<_,i64>(2)?,"created":r.get::<_,i64>(3)?,"retained_inode":r.get::<_,bool>(4)?,"mutable":r.get::<_,bool>(4)?,"automatic_retention":!r.get::<_,bool>(4)?})))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    Ok(json!({"versions":rows}))
}

pub fn restore_version(config: &Config, user: &SessionUser, scope: &str, ident: &str) -> Result<()> {
    let root = auth::scope_write_root(config, user, scope)?;
    let conn = db::open_readonly(&config.db)?;
    let row = conn
        .query_row(
            "SELECT path,storage FROM versions WHERE id=? AND owner_id=? AND scope=?",
            params![ident, user.id, scope],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
        .context("not-found")?;
    drop(conn);
    let destination = paths::user_path(&root, &row.0)?;
    let storage = paths::safe_path(&root, &row.1)?;
    let size = fs::symlink_metadata(&storage)?.len();
    let old = fs::symlink_metadata(&destination).ok();
    let present = old.is_some();
    if present {
        // What is there now becomes a version itself, so this can be taken back.
        capture_version(config, user, scope, &root, &destination)?;
    }
    let reservation = check_quota(config, quota_owner_id(user, scope).as_deref(), &root, scope, size)?;
    let staging = internal_dir(&root, ".uploads")?.join(format!("restore-{}", security::random_token(18)));
    // The version itself stays in the list until its time is over.
    let restored = copy_noreplace(&storage, &staging).and_then(|()| {
        if present { Ok(fs::rename(&staging, &destination)?) } else { rename_noreplace(&staging, &destination) }
    });
    release_quota(config, reservation.as_deref());
    if let Err(error) = restored {
        let _ = fs::remove_file(&staging);
        return Err(error);
    }
    cooperative_permissions(&destination)?;
    if scope == "shared" && !present {
        register_shared_owner(config, &user.id, &row.0)?;
    }
    let namespace = content_identity::namespace(&user.id, scope);
    if let Some(old) = old {
        let new = fs::symlink_metadata(&destination)?;
        comments::replaced(config, &namespace, &row.0, (old.dev(), old.ino()), (new.dev(), new.ino()));
    }
    let _ = crate::antivirus::enqueue(config, &namespace, &row.0, "upload");
    let _ = crate::catalog::mark_dirty(config, &namespace, &row.0, "file.version-restored", None);
    audit_event(config, &user.id, "version.restored", &row.0, json!({}))
}

pub fn reconcile_trash_journal(config: &Config) -> Result<()> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let rows = {
        let mut stmt=tx.prepare("SELECT id,actor_id,scope,operation,trash_id,source_path,target_path FROM trash_journal WHERE state='prepared' ORDER BY created,id")?;
        stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, actor, scope, operation, trash_id, source_path, target_path) in rows {
        // One entry whose folder cannot be reached must not keep the whole server from starting.
        let places = mutation_root(config, &actor, &scope, &tx)
            .and_then(|root| Ok((paths::safe_path(&root, &&source_path)?, paths::safe_path(&root, &&target_path)?)));
        let (source, target) = match places {
            Ok(places) => places,
            Err(error) => {
                eprintln!("trash {id} could not be finished: {error:#}");
                continue;
            }
        };
        let source_exists = fs::symlink_metadata(&source).is_ok();
        let target_exists = fs::symlink_metadata(&target).is_ok();
        let tracked: i64 = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM trash WHERE id=? AND owner_id=? AND scope=?)",
            params![trash_id, actor, scope],
            |r| r.get(0),
        )?;
        let settled = if operation == "purge" {
            !target_exists
        } else if source_exists && !target_exists {
            tx.execute("DELETE FROM trash_journal WHERE id=?", params![id])?;
            continue;
        } else {
            target_exists && !source_exists
        };
        if !settled {
            audit_tx(
                &tx,
                &actor,
                &format!("trash.{operation}.recovery_failed"),
                &target_path,
                json!({"trash_journal_id":id}),
            )?;
            tx.execute("UPDATE trash_journal SET state='failed',updated=? WHERE id=?", params![auth::now(), id])?;
            continue;
        }
        if operation == "purge" && tracked != 0 {
            tx.execute("DELETE FROM trash WHERE id=? AND owner_id=? AND scope=?", params![trash_id, actor, scope])?;
            audit_tx(&tx, &actor, "trash.purged", &source_path, json!({"trash_journal_id":id}))?;
        } else if operation == "restore" && tracked != 0 {
            tx.execute("DELETE FROM trash WHERE id=? AND owner_id=? AND scope=?", params![trash_id, actor, scope])?;
            audit_tx(&tx, &actor, "trash.restore", &target_path, json!({"trash_journal_id":id}))?;
        } else if operation == "move" && tracked == 0 {
            // The server stopped between moving it and writing it down.
            trashed_tx(&tx, &trash_id, &actor, &scope, &source_path, &target_path, growth_size(&target))?;
        }
        tx.execute("UPDATE trash_journal SET state='committed',updated=? WHERE id=?", params![auth::now(), id])?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod authorization_tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Config, SessionUser, String, PathBuf, TrashRow) {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('history-user','history-user','user','x',0,'active',1)",[]).unwrap();
        conn.execute("INSERT INTO team_folders(id,name,storage,created,created_by) SELECT 'history-team','History Team','history-team',1,id FROM users WHERE role='admin' LIMIT 1",[]).unwrap();
        conn.execute("INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES('history-team','user','history-user','write',1)",[]).unwrap();
        let scope = "team:history-team".to_owned();
        let root = config.root.join("teams/history-team");
        fs::create_dir_all(root.join(".versions")).unwrap();
        fs::create_dir_all(root.join(".trash")).unwrap();
        fs::write(root.join(".versions/version-one"), b"historical bytes").unwrap();
        fs::write(root.join(".trash/trash-one"), b"trashed bytes").unwrap();
        fs::write(root.join("present.txt"), b"current bytes").unwrap();
        conn.execute("INSERT INTO versions(id,path,storage,size,created,owner_id,scope,original_name) VALUES('version-one','restored.txt','.versions/version-one',16,1,'history-user',?,'restored.txt')",params![scope]).unwrap();
        conn.execute("INSERT INTO trash(id,owner_id,scope,path,storage,size,created) VALUES('trash-one','history-user',?,'from-trash.txt','.trash/trash-one',13,1)",params![scope]).unwrap();
        let row = TrashRow {
            id: "trash-one".into(),
            owner_id: "history-user".into(),
            scope: scope.clone(),
            path: "from-trash.txt".into(),
            storage: ".trash/trash-one".into(),
        };
        let user = SessionUser {
            id: "history-user".into(),
            username: "history-user".into(),
            role: "user".into(),
            state: "active".into(),
            quota_bytes: 0,
            must_change_password: false,
            session_epoch: 0,
            guest: false,
            created: 1,
            password_changed: 1,
            privacy_mode: false,
            csrf: String::new(),
            sid: String::new(),
            restricted: false,
            device_id: String::new(),
            display_name: String::new(),
            email: String::new(),
            timezone: String::new(),
            locale: String::new(),
        };
        (temp, config, user, scope, root, row)
    }

    #[test]
    fn nothing_is_in_the_trash_without_being_listed_there() {
        let (_temp, config, user, scope, root, _) = setup();
        let conn = db::open(&config.db).unwrap();
        conn.execute_batch("CREATE TRIGGER full BEFORE INSERT ON trash BEGIN SELECT RAISE(ABORT,'full'); END").unwrap();
        assert!(move_to_trash(&config, &user, &scope, &root, &root.join("present.txt")).is_err());
        assert_eq!(fs::read(root.join("present.txt")).unwrap(), b"current bytes");
        conn.execute_batch("DROP TRIGGER full").unwrap();
        // The server stops right after the file was moved, and the name has a % in it.
        fs::rename(root.join("present.txt"), root.join("100%25.txt")).unwrap();
        prepare_trash_journal(&config, &user, &scope, "move", "stopped", "100%25.txt", ".trash/stopped").unwrap();
        fs::rename(root.join("100%25.txt"), root.join(".trash/stopped")).unwrap();
        reconcile_trash_journal(&config).unwrap();
        let row = owned_trash(&config, &user, &scope, "stopped").unwrap();
        restore_from_trash(&config, &user, &scope, &root, &row).unwrap();
        assert_eq!(fs::read(root.join("100%25.txt")).unwrap(), b"current bytes");
    }

    #[test]
    fn history_mutations_recheck_write_grant_and_preserve_bytes_when_downgraded() {
        let (_temp, config, user, scope, root, row) = setup();
        db::open(&config.db)
            .unwrap()
            .execute("UPDATE folder_grants SET access='read' WHERE folder_id='history-team'", [])
            .unwrap();
        assert!(auth::scope_root(&config, &user, &scope).is_ok());
        assert!(capture_version(&config, &user, &scope, &root, &root.join("present.txt")).is_err());
        assert!(restore_version(&config, &user, &scope, "version-one").is_err());
        assert!(restore_from_trash(&config, &user, &scope, &root, &row).is_err());
        assert!(purge_from_trash(&config, &user, &scope, &root, &row).is_err());
        assert_eq!(fs::read(root.join(".versions/version-one")).unwrap(), b"historical bytes");
        assert_eq!(fs::read(root.join(".trash/trash-one")).unwrap(), b"trashed bytes");
        assert!(!root.join("restored.txt").exists());
        assert!(!root.join("from-trash.txt").exists());
        db::open(&config.db)
            .unwrap()
            .execute("UPDATE folder_grants SET access='write' WHERE folder_id='history-team'", [])
            .unwrap();
        restore_version(&config, &user, &scope, "version-one").unwrap();
        assert_eq!(fs::read(root.join("restored.txt")).unwrap(), b"historical bytes");
        // Over a newer file, which can then be brought back in the same way.
        fs::write(root.join("restored.txt"), b"newer bytes").unwrap();
        restore_version(&config, &user, &scope, "version-one").unwrap();
        assert_eq!(fs::read(root.join("restored.txt")).unwrap(), b"historical bytes");
        let newer: String = db::open(&config.db)
            .unwrap()
            .query_row("SELECT id FROM versions WHERE path='restored.txt' AND id<>'version-one'", [], |r| r.get(0))
            .unwrap();
        restore_version(&config, &user, &scope, &newer).unwrap();
        assert_eq!(fs::read(root.join("restored.txt")).unwrap(), b"newer bytes");
    }

    #[test]
    fn history_restore_does_not_publish_reserved_paths_or_accept_wrong_owner() {
        let (_temp, config, user, scope, root, mut row) = setup();
        db::open(&config.db)
            .unwrap()
            .execute("UPDATE versions SET path='.uploads/leak' WHERE id='version-one'", [])
            .unwrap();
        assert!(
            restore_version(&config, &user, &scope, "version-one").unwrap_err().to_string().contains("reserved-path")
        );
        row.path = ".uploads/leak".into();
        assert!(
            restore_from_trash(&config, &user, &scope, &root, &row).unwrap_err().to_string().contains("reserved-path")
        );
        row.path = "from-trash.txt".into();
        row.owner_id = "somebody-else".into();
        assert!(restore_from_trash(&config, &user, &scope, &root, &row).is_err());
        assert!(purge_from_trash(&config, &user, &scope, &root, &row).is_err());
        assert!(root.join(".versions/version-one").exists());
        assert!(root.join(".trash/trash-one").exists());
    }
}

#[cfg(test)]
#[path = "trash_tests.rs"]
mod trash_tests;

#[cfg(test)]
mod folder_rename_tests {
    use super::*;
    #[test]
    fn what_is_known_about_files_follows_a_folder_with_a_korean_name() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE file_metadata(owner_id TEXT,scope TEXT,path TEXT,UNIQUE(owner_id,scope,path));
             INSERT INTO file_metadata VALUES('u','team:t','a/b.jpg'),('v','team:t','a/b.jpg'),('v','home','a/b.jpg'),('u','home','사진'),('u','home','사진/a.jpg'),('u','home','사진/여름/b.jpg'),
               ('u','home','사진첩/c.jpg'),('u','home','a_b/d.jpg'),('u','home','axb/e.jpg');",
        )
        .unwrap();
        metadata_rename_tx(&conn, "u", "home", "사진", "가족 모임").unwrap();
        metadata_rename_tx(&conn, "u", "home", "a_b", "new").unwrap();
        metadata_rename_tx(&conn, "u", "team:t", "a", "c").unwrap();
        let count = |path: &str| {
            conn.query_row("SELECT count(*) FROM file_metadata WHERE path=?", params![path], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!(
            (count("c/b.jpg"), count("a/b.jpg")),
            (2, 1),
            "for everyone in the team folder, not in a home folder"
        );
        let mut stmt =
            conn.prepare("SELECT path FROM file_metadata WHERE owner_id='u' AND scope='home' ORDER BY path").unwrap();
        let paths =
            stmt.query_map([], |r| r.get::<_, String>(0)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
        let mut want =
            vec!["가족 모임", "가족 모임/a.jpg", "가족 모임/여름/b.jpg", "사진첩/c.jpg", "new/d.jpg", "axb/e.jpg"];
        want.sort();
        assert_eq!(paths, want);
    }
}
