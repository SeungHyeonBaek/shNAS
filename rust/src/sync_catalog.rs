use crate::{
    auth::{self, SessionUser},
    catalog,
    config::Config,
    db, mutations, paths, sync_feed, sync_tokens,
};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct FsState {
    size: i64,
    mtime_ns: i64,
    ctime_ns: i64,
    device: i64,
    inode: i64,
}
fn timestamp_ns(sec: i64, nsec: i64) -> i64 {
    sec.saturating_mul(1_000_000_000).saturating_add(nsec)
}
fn fs_state(meta: &fs::Metadata) -> FsState {
    FsState {
        size: meta.len().min(i64::MAX as u64) as i64,
        mtime_ns: timestamp_ns(meta.mtime(), meta.mtime_nsec()),
        ctime_ns: timestamp_ns(meta.ctime(), meta.ctime_nsec()),
        device: meta.dev() as i64,
        inode: meta.ino() as i64,
    }
}
pub(crate) fn metadata_etag(meta: &fs::Metadata) -> String {
    let s = fs_state(meta);
    sync_feed::etag(s.size, s.mtime_ns, s.ctime_ns)
}
fn open(config: &Config) -> Result<db::DbConnection> {
    db::open_readonly(&config.db)
}

/// API namespace authorization is checked against current DB policy on every
/// call. A qualified file ID or a valid cursor does not replace this check.
pub fn require_scope(config: &Config, user: &SessionUser, scope: &str, write: bool) -> Result<(String, PathBuf)> {
    if user.guest || user.restricted || user.must_change_password || user.state != "active" {
        bail!("sync-scope-forbidden")
    }
    if scope != "home"
        && scope != "shared"
        && !scope.strip_prefix("team:").is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 64
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
    {
        bail!("invalid-scope")
    }
    sync_tokens::require_scope(config, user, scope, write)?;
    let root =
        if write { auth::scope_write_root(config, user, scope)? } else { auth::scope_root(config, user, scope)? };
    Ok((catalog::namespace(user, scope), root))
}
fn valid_prefix(raw: &str) -> Result<String> {
    if raw.len() > 4096 {
        bail!("invalid-sync-path")
    }
    let decoded = paths::decode_path(raw)?;
    if decoded.is_empty() {
        return Ok(String::new());
    }
    let path = Path::new(&decoded);
    if path.is_absolute() || paths::reserved_scope_path(path) {
        bail!("invalid-sync-path")
    }
    let mut out = Vec::new();
    for part in path.components() {
        match part {
            Component::Normal(value) => out.push(value.to_str().context("sync-non-utf8-path")?),
            _ => bail!("invalid-sync-path"),
        }
    }
    Ok(out.join("/"))
}
fn sync_user_path(raw: &str) -> Result<String> {
    let path = valid_prefix(raw)?;
    if path.is_empty() {
        bail!("invalid-sync-path")
    };
    Ok(path)
}

/// Explicit repair/worker entry point. It is deliberately absent from changes,
/// object lookup and download/upload admission paths.
pub fn reconcile(config: &Config, user: &SessionUser, scope: &str) -> Result<i64> {
    let (namespace, root) = require_scope(config, user, scope, false)?;
    catalog::reconcile_namespace(config, &namespace, &root)?;
    while sync_feed::project_pending(config, Some(&namespace), 1024)? > 0 {}
    Ok(sync_feed::state(&*open(config)?, &namespace)?.2)
}
pub fn observe_paths(config: &Config, user: &SessionUser, scope: &str, relative: &[&str]) -> Result<()> {
    let (namespace, root) = require_scope(config, user, scope, true)?;
    catalog::observe_sync_paths(config, &namespace, &root, relative)?;
    // Exact managed mutations publish their small projection before returning.
    // Other durable IDs remain for the shared background worker.
    sync_feed::project_paths(config, &namespace, relative)?;
    Ok(())
}
pub fn changes(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    cursor: i64,
    limit: i64,
    prefix: &str,
) -> Result<Value> {
    changes_mode(config, user, scope, cursor, limit, prefix, cursor == 0)
}
pub fn changes_mode(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    cursor: i64,
    limit: i64,
    prefix: &str,
    bootstrap: bool,
) -> Result<Value> {
    let (namespace, _) = require_scope(config, user, scope, false)?;
    if scope != "home" {
        bail!("sync-protocol-upgrade-required")
    }
    let prefix = valid_prefix(prefix)?;
    sync_feed::changes_legacy(config, &namespace, cursor, limit, &prefix, bootstrap || cursor == 0)
}
pub fn changes_v2(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    cursor: &str,
    limit: i64,
    prefix: &str,
) -> Result<Value> {
    let (namespace, _) = require_scope(config, user, scope, false)?;
    let prefix = valid_prefix(prefix)?;
    sync_feed::changes_v2(config, user, &namespace, scope, cursor, limit, &prefix)
}

fn object_record(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    id: &str,
    write: bool,
) -> Result<(String, PathBuf, sync_feed::Object)> {
    let (namespace, root) = require_scope(config, user, scope, write)?;
    if id.is_empty() || id.len() > 64 {
        bail!("sync-file-not-found")
    }
    let object = sync_feed::object_in(&*open(config)?, &namespace, id)?.context("sync-file-not-found")?;
    Ok((namespace, root, object))
}
pub fn object_in(config: &Config, user: &SessionUser, scope: &str, file_id: &str) -> Result<Value> {
    let (_, _, object) = object_record(config, user, scope, file_id, false)?;
    Ok(sync_feed::object_json(&object))
}
pub fn object(config: &Config, user: &SessionUser, file_id: &str) -> Result<Value> {
    object_in(config, user, "home", file_id)
}
pub fn object_by_path_in(config: &Config, user: &SessionUser, scope: &str, relative: &str) -> Result<Value> {
    let (namespace, _) = require_scope(config, user, scope, false)?;
    let relative = sync_user_path(relative)?;
    let object =
        sync_feed::object_by_path_in(&*open(config)?, &namespace, &relative)?.context("sync-file-not-found")?;
    Ok(sync_feed::object_json(&object))
}
pub fn object_by_path(config: &Config, user: &SessionUser, relative: &str) -> Result<Value> {
    object_by_path_in(config, user, "home", relative)
}
pub fn decode_file_id(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    file_id: &str,
    v: i64,
    write: bool,
) -> Result<String> {
    let (namespace, _) = require_scope(config, user, scope, write)?;
    if v == 2 {
        sync_feed::unqualified_id(&namespace, file_id)
    } else if v == 1 && scope == "home" && !file_id.is_empty() && file_id.len() <= 64 {
        Ok(file_id.to_owned())
    } else {
        bail!("sync-protocol-upgrade-required")
    }
}
pub fn response_object(user: &SessionUser, scope: &str, v: i64, value: Value) -> Value {
    if v == 2 { sync_feed::v2_object(&catalog::namespace(user, scope), scope, value) } else { value }
}

#[derive(Clone, Debug)]
pub struct DownloadSpec {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub ctime_ns: i64,
    pub device: u64,
    pub inode: u64,
    pub etag: String,
}
#[derive(Clone, Debug)]
pub struct UploadTargetSpec {
    pub path: PathBuf,
    pub relative: String,
    pub file_id: Option<String>,
    pub revision: i64,
    pub size: u64,
    pub mtime_ns: i64,
    pub ctime_ns: i64,
    pub device: u64,
    pub inode: u64,
}
fn checked_metadata(path: &Path, object: &sync_feed::Object) -> Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path).map_err(|_| anyhow::anyhow!("sync-revision-conflict"))?;
    let state = fs_state(&metadata);
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || object.deleted
        || state.size != object.size
        || state.mtime_ns != object.mtime_ns
        || state.ctime_ns != object.ctime_ns
        || state.device != object.device
        || state.inode != object.inode
    {
        bail!("sync-revision-conflict")
    };
    Ok(metadata)
}
pub fn upload_target_spec_in(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    relative: &str,
    expected_file_id: Option<&str>,
    expected_revision: i64,
) -> Result<UploadTargetSpec> {
    let (namespace, root) = require_scope(config, user, scope, true)?;
    let relative = sync_user_path(relative)?;
    let path = paths::user_path(&root, &relative)?;
    let conn = open(config)?;
    match expected_file_id {
        Some(id) => {
            if expected_revision < 1 {
                bail!("sync-revision-conflict")
            }
            let object = sync_feed::object_in(&conn, &namespace, id)?.context("sync-file-not-found")?;
            if object.path != relative || object.revision != expected_revision {
                bail!("sync-revision-conflict")
            }
            checked_metadata(&path, &object)?;
            Ok(UploadTargetSpec {
                path,
                relative,
                file_id: Some(id.to_owned()),
                revision: object.revision,
                size: object.size as u64,
                mtime_ns: object.mtime_ns,
                ctime_ns: object.ctime_ns,
                device: object.device as u64,
                inode: object.inode as u64,
            })
        }
        None => {
            if expected_revision != 0
                || sync_feed::object_by_path_in(&conn, &namespace, &relative)?.is_some()
                || fs::symlink_metadata(&path).is_ok()
            {
                bail!("sync-revision-conflict")
            }
            Ok(UploadTargetSpec {
                path,
                relative,
                file_id: None,
                revision: 0,
                size: 0,
                mtime_ns: 0,
                ctime_ns: 0,
                device: 0,
                inode: 0,
            })
        }
    }
}
pub fn upload_target_spec(
    config: &Config,
    user: &SessionUser,
    relative: &str,
    expected_file_id: Option<&str>,
    expected_revision: i64,
) -> Result<UploadTargetSpec> {
    upload_target_spec_in(config, user, "home", relative, expected_file_id, expected_revision)
}
pub fn download_spec_in(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    file_id: &str,
    expected_revision: i64,
) -> Result<DownloadSpec> {
    if expected_revision < 1 {
        bail!("invalid-sync-cursor")
    }
    let (_, root, object) = object_record(config, user, scope, file_id, false)?;
    if object.revision != expected_revision {
        bail!("sync-revision-conflict")
    }
    let path = paths::user_path(&root, &object.path)?;
    checked_metadata(&path, &object)?;
    let name = path.file_name().and_then(|v| v.to_str()).context("sync-non-utf8-path")?.to_owned();
    Ok(DownloadSpec {
        path,
        name,
        size: object.size as u64,
        mtime_ns: object.mtime_ns,
        ctime_ns: object.ctime_ns,
        device: object.device as u64,
        inode: object.inode as u64,
        etag: sync_feed::etag(object.size, object.mtime_ns, object.ctime_ns),
    })
}
pub fn download_spec(
    config: &Config,
    user: &SessionUser,
    file_id: &str,
    expected_revision: i64,
) -> Result<DownloadSpec> {
    download_spec_in(config, user, "home", file_id, expected_revision)
}
pub fn rename_in(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    file_id: &str,
    expected: i64,
    new_path: &str,
) -> Result<Value> {
    let (namespace, _, initial) = object_record(config, user, scope, file_id, true)?;
    let new_path = sync_user_path(new_path)?;
    let _guards = crate::sync_replace::lock_many(config, &namespace, &[&initial.path, &new_path])?;
    let (_, root, object) = object_record(config, user, scope, file_id, true)?;
    if object.deleted || object.revision != expected || object.path != initial.path {
        bail!("sync-revision-conflict")
    }
    let conn = open(config)?;
    crate::sync_replace::require_path_ready_in(&conn, &namespace, &object.path)?;
    crate::sync_replace::require_path_ready_in(&conn, &namespace, &new_path)?;
    drop(conn);
    let source = paths::user_path(&root, &object.path)?;
    checked_metadata(&source, &object)?;
    if object.path == new_path {
        return Ok(sync_feed::object_json(&object));
    }
    let destination = paths::user_path(&root, &new_path)?;
    if fs::symlink_metadata(&destination).is_ok() {
        bail!("invalid-sync-destination")
    }
    mutations::require_shared_owner(config, user, scope, &object.path, false)?;
    let parent =
        Path::new(&new_path).parent().context("invalid-sync-destination")?.to_str().context("sync-non-utf8-path")?;
    require_scope(config, user, scope, true)?;
    for directory in paths::create_user_directories(&root, parent, 0o770)? {
        if scope == "shared" {
            mutations::register_shared_owner(config, &user.id, &crate::files::rel(&directory, &root)?)?;
        }
    }
    let journal = mutations::prepare_mutation(config, user, scope, "move", &object.path, &new_path, &root)?;
    checked_metadata(&source, &object)?;
    require_scope(config, user, scope, true)?;
    if let Err(error) = mutations::rename_noreplace(&source, &destination) {
        mutations::discard_mutation(config, &journal);
        return Err(error);
    }
    mutations::finalize_mutation(config, &journal)?;
    observe_paths(config, user, scope, &[&object.path, &new_path])?;
    object_in(config, user, scope, file_id)
}
pub fn rename(config: &Config, user: &SessionUser, file_id: &str, expected: i64, new_path: &str) -> Result<Value> {
    rename_in(config, user, "home", file_id, expected, new_path)
}
pub fn delete_in(config: &Config, user: &SessionUser, scope: &str, file_id: &str, expected: i64) -> Result<Value> {
    let (namespace, _, initial) = object_record(config, user, scope, file_id, true)?;
    let _guard = crate::sync_replace::lock(config, &namespace, &initial.path)?;
    let (_, root, object) = object_record(config, user, scope, file_id, true)?;
    if object.deleted || object.revision != expected || object.path != initial.path {
        bail!("sync-revision-conflict")
    }
    let conn = open(config)?;
    crate::sync_replace::require_path_ready_in(&conn, &namespace, &object.path)?;
    drop(conn);
    let path = paths::user_path(&root, &object.path)?;
    checked_metadata(&path, &object)?;
    let _ = mutations::move_to_trash(config, user, scope, &root, &path)?;
    observe_paths(config, user, scope, &[&object.path])?;
    object_in(config, user, scope, file_id)
}
pub fn delete(config: &Config, user: &SessionUser, file_id: &str, expected: i64) -> Result<Value> {
    delete_in(config, user, "home", file_id, expected)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::BTreeMap,
        net::{IpAddr, Ipv4Addr},
        sync::Arc,
        time::Duration,
    };
    use tempfile::tempdir;
    // Simulate the independent catalog worker after filesystem fixture writes.
    // The production changes endpoint itself must remain a DB-only read.
    fn changes(c: &Config, u: &SessionUser, scope: &str, cursor: i64, limit: i64, prefix: &str) -> Result<Value> {
        super::reconcile(c, u, scope)?;
        super::changes(c, u, scope, cursor, limit, prefix)
    }
    fn changes_with_tail(
        c: &Config,
        u: &SessionUser,
        scope: &str,
        cursor: i64,
        limit: i64,
        prefix: &str,
        bootstrap: bool,
        tail: i64,
    ) -> Result<Value> {
        super::reconcile(c, u, scope)?;
        let conn = db::open(&c.db)?;
        sync_feed::prune_history(&conn, &catalog::namespace(u, scope), tail, auth::now())?;
        drop(conn);
        super::changes_mode(c, u, scope, cursor, limit, prefix, bootstrap)
    }
    fn prune_history(conn: &Connection, owner: &str, tail: i64, now: i64) -> Result<i64> {
        sync_feed::prune_history(conn, &format!("home:{owner}"), tail, now)
    }
    fn cfg(root: &Path) -> Config {
        Config {
            root: root.to_path_buf(),
            db: root.join(".shnas.db"),
            static_root: root.join("web"),
            host: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            secret: Arc::new(b"phase5-sync-test-secret".to_vec()),
            session_ttl: 3600,
            device_ttl: 86400,
            max_upload: 32 * 1024 * 1024,
            default_quota_admin: 1024 * 1024 * 1024,
            default_quota_user: 1024 * 1024 * 1024,
            total_quota_bytes: 2 * 1024 * 1024 * 1024,
            trusted_proxies: Arc::new(vec![]),
            bootstrap_token: Arc::new(String::new()),
            totp_keyring: Arc::new(String::new()),
            totp_active_version: 1,
            password_max_age: 0,
            trash_ttl_days: 30,
            version_keep: 10,
            version_ttl_days: 90,
            shared_ttl_max: 86400,
            shared_ttl_default: 1800,
            upload_publish_attempts: 4,
            upload_public_base: Arc::new(String::new()),
            share_unlock_ttl: 1800,
            share_rate_limit: 5,
            share_failed_max_keys: 100,
            oidc: None,
            ldap: None,
        }
    }
    fn user() -> SessionUser {
        SessionUser {
            id: "sync-user".into(),
            username: "sync".into(),
            role: "user".into(),
            state: "active".into(),
            quota_bytes: 1024 * 1024 * 1024,
            must_change_password: false,
            session_epoch: 0,
            guest: false,
            created: 1,
            password_changed: 1,
            privacy_mode: false,
            csrf: "x".into(),
            sid: "sid".into(),
            restricted: false,
            device_id: String::new(),
            display_name: String::new(),
            email: String::new(),
            timezone: String::new(),
            locale: String::new(),
        }
    }
    fn setup() -> (tempfile::TempDir, Config, SessionUser) {
        let t = tempdir().unwrap();
        let c = cfg(t.path());
        db::initialize(&c).unwrap();
        let u = user();
        let conn = db::open(&c.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,'x',?,'active',1)",params![u.id,u.username,u.role,u.quota_bytes]).unwrap();
        drop(conn);
        fs::create_dir_all(c.root.join("homes").join(&u.id)).unwrap();
        (t, c, u)
    }
    #[test]
    fn reconcile_emits_create_update_rename_delete_with_stable_id() {
        let (_t, c, u) = setup();
        let home = auth::scope_root(&c, &u, "home").unwrap();
        fs::write(home.join("a.txt"), b"one").unwrap();
        let first = changes(&c, &u, "home", 0, 100, "").unwrap();
        assert_eq!(first["items"].as_array().unwrap().len(), 1);
        assert_eq!(first["items"][0]["kind"], "create");
        let id = first["items"][0]["file_id"].as_str().unwrap().to_owned();
        let r1 = first["items"][0]["revision"].as_i64().unwrap();
        std::thread::sleep(Duration::from_millis(2));
        fs::write(home.join("a.txt"), b"two-two").unwrap();
        let second = changes(&c, &u, "home", first["cursor"].as_i64().unwrap(), 100, "").unwrap();
        assert_eq!(second["items"][0]["kind"], "update");
        assert_eq!(second["items"][0]["file_id"], id);
        assert!(second["items"][0]["revision"].as_i64().unwrap() > r1);
        fs::rename(home.join("a.txt"), home.join("b.txt")).unwrap();
        let third = changes(&c, &u, "home", second["cursor"].as_i64().unwrap(), 100, "").unwrap();
        assert_eq!(third["items"][0]["kind"], "rename");
        assert_eq!(third["items"][0]["file_id"], id);
        assert_eq!(third["items"][0]["old_path"], "a.txt");
        fs::remove_file(home.join("b.txt")).unwrap();
        let fourth = changes(&c, &u, "home", third["cursor"].as_i64().unwrap(), 100, "").unwrap();
        assert_eq!(fourth["items"][0]["kind"], "delete");
        assert_eq!(fourth["items"][0]["file_id"], id);
        assert_eq!(object(&c, &u, &id).unwrap()["deleted"], true);
    }
    #[test]
    fn top_level_internal_state_is_excluded_but_user_dotfiles_and_nested_names_are_visible() {
        let (_t, c, u) = setup();
        let home = auth::scope_root(&c, &u, "home").unwrap();
        fs::create_dir(home.join(".uploads")).unwrap();
        fs::write(home.join(".uploads/part"), b"x").unwrap();
        fs::write(home.join(".env"), b"x").unwrap();
        fs::create_dir(home.join("folder")).unwrap();
        fs::create_dir(home.join("folder/.uploads")).unwrap();
        fs::write(home.join("folder/.uploads/user.txt"), b"x").unwrap();
        let v = changes(&c, &u, "home", 0, 100, "").unwrap();
        let paths =
            v["items"].as_array().unwrap().iter().map(|x| x["path"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        assert!(paths.contains(&".env".into()));
        assert!(paths.contains(&"folder/.uploads/user.txt".into()));
        assert!(!paths.iter().any(|p| p.starts_with(".uploads/")));
        fs::create_dir(home.join(".shnas-sync-state")).unwrap();
        fs::write(home.join(".shnas-sync-state/manifest.json"), b"x").unwrap();
        let later = changes(&c, &u, "home", v["cursor"].as_i64().unwrap(), 100, "").unwrap();
        assert!(
            !later["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["path"].as_str().unwrap().starts_with(".shnas-sync-state/"))
        );
    }
    #[test]
    fn literal_prefix_does_not_treat_percent_or_underscore_as_sql_wildcards() {
        let (_t, c, u) = setup();
        let home = auth::scope_root(&c, &u, "home").unwrap();
        fs::create_dir_all(home.join("team_%")).unwrap();
        fs::create_dir_all(home.join("team_AX")).unwrap();
        fs::write(home.join("team_%/wanted.txt"), b"w").unwrap();
        fs::write(home.join("team_AX/unwanted.txt"), b"u").unwrap();
        let all = changes(&c, &u, "home", 0, 100, "").unwrap();
        assert_eq!(all["items"].as_array().unwrap().len(), 2);
        let filtered = changes(&c, &u, "home", 0, 100, "team_%").unwrap();
        let paths =
            filtered["items"].as_array().unwrap().iter().map(|v| v["path"].as_str().unwrap()).collect::<Vec<_>>();
        assert_eq!(paths, vec!["team_%/wanted.txt"]);
    }
    #[test]
    fn same_size_content_change_with_restored_mtime_advances_revision_and_etag() {
        let (_t, c, u) = setup();
        let home = auth::scope_root(&c, &u, "home").unwrap();
        let path = home.join("same.txt");
        fs::write(&path, b"AAAA").unwrap();
        let before_meta = fs::metadata(&path).unwrap();
        let before_state = fs_state(&before_meta);
        let first = changes(&c, &u, "home", 0, 100, "").unwrap();
        let cursor = first["cursor"].as_i64().unwrap();
        let rev = first["items"][0]["revision"].as_i64().unwrap();
        let etag = first["items"][0]["etag"].as_str().unwrap().to_owned();
        let modified = before_meta.modified().unwrap();
        std::thread::sleep(Duration::from_millis(2));
        fs::write(&path, b"BBBB").unwrap();
        let f = fs::OpenOptions::new().write(true).open(&path).unwrap();
        f.set_times(fs::FileTimes::new().set_modified(modified)).unwrap();
        drop(f);
        let after_state = fs_state(&fs::metadata(&path).unwrap());
        assert_eq!(after_state.size, before_state.size);
        assert_eq!(after_state.mtime_ns, before_state.mtime_ns);
        assert_ne!(after_state.ctime_ns, before_state.ctime_ns);
        let second = changes(&c, &u, "home", cursor, 100, "").unwrap();
        assert_eq!(second["items"].as_array().unwrap().len(), 1);
        assert_eq!(second["items"][0]["kind"], "update");
        assert!(second["items"][0]["revision"].as_i64().unwrap() > rev);
        assert_ne!(second["items"][0]["etag"].as_str().unwrap(), etag);
    }
    #[test]
    fn bounded_history_preserves_bootstrap_state_and_rejects_stale_incremental_cursor() {
        let (_t, c, u) = setup();
        let home = auth::scope_root(&c, &u, "home").unwrap();
        fs::write(home.join("cold.txt"), b"cold").unwrap();
        fs::write(home.join("hot.txt"), b"0").unwrap();
        let seeded = changes_with_tail(&c, &u, "home", 0, 100, "", true, 100).unwrap();
        let mut cursor = seeded["cursor"].as_i64().unwrap();
        for i in 1..=6 {
            std::thread::sleep(Duration::from_millis(2));
            fs::write(home.join("hot.txt"), format!("{i}")).unwrap();
            let v = changes_with_tail(&c, &u, "home", cursor, 100, "", false, 100).unwrap();
            cursor = v["cursor"].as_i64().unwrap();
        }
        let conn = db::open(&c.db).unwrap();
        let floor = prune_history(&conn, &u.id, 3, auth::now()).unwrap();
        assert!(floor > 0);
        let count: i64 = conn
            .query_row("SELECT count(*) FROM sync_namespace_changes WHERE namespace='home:'||?", params![u.id], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(count <= 4, "tail plus latest cold event must be bounded, got {count}");
        let cold_count:i64=conn.query_row("SELECT count(*) FROM sync_namespace_changes c JOIN sync_namespace_objects o ON o.namespace=c.namespace AND o.file_id=c.file_id WHERE c.namespace='home:'||? AND o.path='cold.txt'",params![u.id],|r|r.get(0)).unwrap();
        assert_eq!(cold_count, 1, "latest event for old active file must survive tail pruning");
        drop(conn);
        assert_eq!(
            changes_with_tail(&c, &u, "home", floor - 1, 100, "", false, 3).unwrap_err().to_string(),
            "sync-resync-required"
        );
        let first = changes_with_tail(&c, &u, "home", 0, 2, "", true, 3).unwrap();
        assert!(first["has_more"].as_bool().unwrap());
        let next = first["cursor"].as_i64().unwrap();
        let second = changes_with_tail(&c, &u, "home", next, 100, "", true, 3).unwrap();
        let mut state = BTreeMap::<String, String>::new();
        for item in first["items"].as_array().unwrap().iter().chain(second["items"].as_array().unwrap()) {
            if item["kind"] == "delete" {
                state.remove(item["path"].as_str().unwrap());
            } else {
                state.insert(item["path"].as_str().unwrap().to_owned(), item["file_id"].as_str().unwrap().to_owned());
            }
        }
        assert_eq!(state.len(), 2);
        assert!(state.contains_key("cold.txt"));
        assert!(state.contains_key("hot.txt"));
        let safe = changes_with_tail(&c, &u, "home", floor, 100, "", false, 3).unwrap();
        assert!(safe["cursor"].as_i64().unwrap() >= floor);
    }
    #[test]
    fn hardlink_rename_is_stable_only_when_inode_mapping_is_unambiguous() {
        let (_t, c, u) = setup();
        let home = auth::scope_root(&c, &u, "home").unwrap();
        fs::write(home.join("a.txt"), b"same-inode").unwrap();
        fs::hard_link(home.join("a.txt"), home.join("b.txt")).unwrap();
        let first = changes(&c, &u, "home", 0, 100, "").unwrap();
        let mut ids = BTreeMap::new();
        for item in first["items"].as_array().unwrap() {
            ids.insert(item["path"].as_str().unwrap().to_owned(), item["file_id"].as_str().unwrap().to_owned());
        }
        assert_ne!(ids["a.txt"], ids["b.txt"]);
        let cursor = first["cursor"].as_i64().unwrap();
        fs::rename(home.join("b.txt"), home.join("d.txt")).unwrap();
        let one = changes(&c, &u, "home", cursor, 100, "").unwrap();
        let one_items = one["items"].as_array().unwrap();
        let renames = one_items.iter().filter(|v| v["kind"] == "rename").collect::<Vec<_>>();
        assert_eq!(renames.len(), 1);
        assert_eq!(renames[0]["old_path"], "b.txt");
        assert_eq!(renames[0]["path"], "d.txt");
        assert_eq!(renames[0]["file_id"], ids["b.txt"]);
        for v in one_items.iter().filter(|v| v["kind"] != "rename") {
            assert_eq!(v["kind"], "update");
            assert_eq!(v["path"], "a.txt");
            assert_eq!(v["file_id"], ids["a.txt"]);
        }
        let cursor = one["cursor"].as_i64().unwrap();
        fs::rename(home.join("a.txt"), home.join("c.txt")).unwrap();
        fs::rename(home.join("d.txt"), home.join("e.txt")).unwrap();
        let both = changes(&c, &u, "home", cursor, 100, "").unwrap();
        let items = both["items"].as_array().unwrap();
        assert_eq!(items.len(), 4);
        assert!(!items.iter().any(|v| v["kind"] == "rename"), "ambiguous hardlink identity must never guess a rename");
        let creates = items.iter().filter(|v| v["kind"] == "create").collect::<Vec<_>>();
        let deletes = items.iter().filter(|v| v["kind"] == "delete").collect::<Vec<_>>();
        assert_eq!(creates.len(), 2);
        assert_eq!(deletes.len(), 2);
        assert!(creates.iter().any(|v| v["path"] == "c.txt"));
        assert!(creates.iter().any(|v| v["path"] == "e.txt"));
        assert!(deletes.iter().any(|v| v["path"] == "a.txt"));
        assert!(deletes.iter().any(|v| v["path"] == "d.txt"));
        for v in creates {
            let id = v["file_id"].as_str().unwrap();
            assert_ne!(id, ids["a.txt"]);
            assert_ne!(id, ids["b.txt"]);
        }
    }
    #[test]
    fn optimistic_rename_and_delete_reject_stale_revision_and_keep_stable_id() {
        let (_t, c, u) = setup();
        let home = auth::scope_root(&c, &u, "home").unwrap();
        fs::create_dir(home.join("folder")).unwrap();
        fs::write(home.join("a.txt"), b"one").unwrap();
        let seeded = changes(&c, &u, "home", 0, 100, "").unwrap();
        let item = &seeded["items"][0];
        let id = item["file_id"].as_str().unwrap().to_owned();
        let rev = item["revision"].as_i64().unwrap();
        assert_eq!(rename(&c, &u, &id, rev + 1, "folder/b.txt").unwrap_err().to_string(), "sync-revision-conflict");
        let moved = rename(&c, &u, &id, rev, "folder/b.txt").unwrap();
        assert_eq!(moved["file_id"], id);
        assert_eq!(moved["path"], "folder/b.txt");
        let moved_rev = moved["revision"].as_i64().unwrap();
        assert!(moved_rev > rev);
        assert!(!home.join("a.txt").exists());
        assert_eq!(fs::read(home.join("folder/b.txt")).unwrap(), b"one");
        assert_eq!(delete(&c, &u, &id, rev).unwrap_err().to_string(), "sync-revision-conflict");
        let deleted = delete(&c, &u, &id, moved_rev).unwrap();
        assert_eq!(deleted["file_id"], id);
        assert_eq!(deleted["deleted"], true);
        assert!(!home.join("folder/b.txt").exists());
        let conn = db::open(&c.db).unwrap();
        assert_eq!(conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
    }
}
