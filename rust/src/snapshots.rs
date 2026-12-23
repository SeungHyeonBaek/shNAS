use crate::{
    auth::{self, SessionUser},
    backup, buffer_pool,
    config::Config,
    db, mutations, paths, storage_backend,
};
use anyhow::{Context, Result, bail};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ffi::CString,
    fs,
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Component, Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use walkdir::WalkDir;

fn audit(conn: &Connection, user: &str, action: &str, path: &str, detail: Value) -> Result<()> {
    conn.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)",
        params![user, action, path, serde_json::to_string(&detail).unwrap_or_default(), auth::now()],
    )?;
    Ok(())
}
fn root(config: &Config) -> Result<PathBuf> {
    let p = config.root.join(".snapshots");
    if p.exists() && (p.symlink_metadata()?.file_type().is_symlink() || !p.is_dir()) {
        bail!("snapshot-storage-invalid")
    };
    shared_directory(&p, &config.root, 0o770)?;
    Ok(p)
}
/// The maintenance service runs as root and may need a folder before the web service does. It then
/// belongs to the owner of the folder around it, or the web service could not start any more.
fn shared_directory(path: &Path, parent: &Path, mode: u32) -> Result<()> {
    fs::create_dir_all(path)?;
    if unsafe { libc::geteuid() } == 0 {
        inherit_owner(path, &fs::metadata(parent)?)?
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}
fn valid_label(label: &str) -> Result<()> {
    if label.is_empty()
        || label.len() > 80
        || label.contains('/')
        || label.contains('\\')
        || label.chars().any(|c| (c as u32) < 32)
    {
        bail!("invalid-snapshot-label")
    };
    Ok(())
}
const SNAPSHOT_MANIFEST: &str = ".shnas-snapshot.json";
const SNAPSHOT_MANIFEST_DIR: &str = ".manifests";
const SNAPSHOT_CREATION_LOCK_DIR: &str = ".creation-locks";
const SNAPSHOT_MANIFEST_VERSION: u8 = 2;
const SNAPSHOT_MANIFEST_LEGACY_VERSION: u8 = 1;

fn set_owner(path: &Path, uid: u32, gid: u32) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        bail!("snapshot-storage-invalid")
    }
    if meta.uid() == uid && meta.gid() == gid {
        return Ok(());
    }
    let raw = CString::new(path.as_os_str().as_bytes())?;
    let rc = unsafe { libc::chown(raw.as_ptr(), uid, gid) };
    if rc != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
fn inherit_owner(path: &Path, source: &fs::Metadata) -> Result<()> {
    set_owner(path, source.uid(), source.gid())
}
fn ensure_internal_directory(snapshot_root: &Path, name: &str, mode: u32) -> Result<PathBuf> {
    let owner = fs::symlink_metadata(snapshot_root)?;
    let path = snapshot_root.join(name);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        Ok(_) => bail!("snapshot-storage-invalid"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::create_dir_all(&path)?,
        Err(error) => return Err(error.into()),
    }
    set_owner(&path, owner.uid(), owner.gid())?;
    fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
    Ok(path)
}

struct SnapshotCreationGuard {
    file: fs::File,
    path: PathBuf,
}
impl Drop for SnapshotCreationGuard {
    fn drop(&mut self) {
        unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
        let _ = fs::remove_file(&self.path);
        if let Some(parent) = self.path.parent() {
            sync_dir(parent);
        }
    }
}
fn creation_lock_path(snapshot_root: &Path, id: &str) -> Result<PathBuf> {
    if !valid_storage_name(id) {
        bail!("snapshot-storage-invalid")
    }
    Ok(ensure_internal_directory(snapshot_root, SNAPSHOT_CREATION_LOCK_DIR, 0o770)?.join(format!("{id}.lock")))
}
fn acquire_creation_lock(snapshot_root: &Path, id: &str) -> Result<SnapshotCreationGuard> {
    let path = creation_lock_path(snapshot_root, id)?;
    let owner = fs::symlink_metadata(snapshot_root)?;
    let file = fs::OpenOptions::new().read(true).write(true).create_new(true).mode(0o660).open(&path)?;
    set_owner(&path, owner.uid(), owner.gid())?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o660))?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
        let error = io::Error::last_os_error();
        let _ = fs::remove_file(&path);
        return Err(error.into());
    }
    Ok(SnapshotCreationGuard { file, path })
}
fn creation_lock_active(snapshot_root: &Path, id: &str) -> Result<bool> {
    let path = creation_lock_path(snapshot_root, id)?;
    if !path.exists() {
        return Ok(false);
    }
    let file = fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(&path)?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
        drop(file);
        fs::remove_file(&path)?;
        if let Some(parent) = path.parent() {
            sync_dir(parent)
        }
        return Ok(false);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::EWOULDBLOCK) { Ok(true) } else { Err(error.into()) }
}
fn cleanup_orphan_creation_locks(snapshot_root: &Path, known: &HashSet<String>) -> Result<usize> {
    let directory = ensure_internal_directory(snapshot_root, SNAPSHOT_CREATION_LOCK_DIR, 0o770)?;
    let mut cleaned = 0usize;
    for entry in fs::read_dir(&directory)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".lock") else { continue };
        if !valid_storage_name(id) || known.contains(id) {
            continue;
        }
        let path = entry.path();
        let file = match fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(&path) {
            Ok(value) => value,
            Err(_) => continue,
        };
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
            drop(file);
            if fs::remove_file(&path).is_ok() {
                cleaned += 1;
            }
        }
    }
    if cleaned > 0 {
        sync_dir(&directory)
    }
    Ok(cleaned)
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
struct SnapshotFile {
    size: u64,
    mtime_ns: i64,
    ctime_ns: i64,
    mode: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct SnapshotManifest {
    version: u8,
    files: BTreeMap<String, SnapshotFile>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    directories: BTreeMap<String, u32>,
    #[serde(default)]
    directories_complete: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    shared_owners: BTreeMap<String, String>,
    #[serde(default)]
    shared_owners_complete: bool,
}

fn timestamp_ns(seconds: i64, nanos: i64) -> i64 {
    seconds.saturating_mul(1_000_000_000).saturating_add(nanos)
}
fn file_hash(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    buffer_pool::with_zeroed(1024 * 1024, |buffer| -> Result<()> {
        loop {
            let count = file.read(buffer)?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
        Ok(())
    })?;
    Ok(hex::encode(hash.finalize()))
}
fn file_signature(meta: &fs::Metadata, sha256: Option<String>) -> SnapshotFile {
    SnapshotFile {
        size: meta.len(),
        mtime_ns: timestamp_ns(meta.mtime(), meta.mtime_nsec()),
        ctime_ns: timestamp_ns(meta.ctime(), meta.ctime_nsec()),
        mode: meta.mode() & 0o7777,
        sha256,
    }
}
fn snapshot_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).map(|m| m.is_dir() && !m.file_type().is_symlink()).unwrap_or(false)
}
fn manifest_sidecar_path(storage: &Path) -> Option<PathBuf> {
    let parent = storage.parent()?;
    let name = storage.file_name()?.to_str()?;
    Some(parent.join(SNAPSHOT_MANIFEST_DIR).join(format!("{name}.json")))
}
fn regular_nofollow(path: &Path) -> bool {
    fs::symlink_metadata(path).map(|meta| meta.is_file() && !meta.file_type().is_symlink()).unwrap_or(false)
}
fn manifest_directory_safe(path: &Path) -> bool {
    fs::symlink_metadata(path).map(|meta| meta.is_dir() && !meta.file_type().is_symlink()).unwrap_or(false)
}
fn has_sidecar_manifest(storage: &Path) -> bool {
    manifest_sidecar_path(storage)
        .is_some_and(|path| path.parent().is_some_and(manifest_directory_safe) && regular_nofollow(&path))
}
fn read_manifest(path: &Path) -> Option<SnapshotManifest> {
    let sidecar = manifest_sidecar_path(path)
        .filter(|sidecar| sidecar.parent().is_some_and(manifest_directory_safe) && regular_nofollow(sidecar));
    let legacy = path.join(SNAPSHOT_MANIFEST);
    let raw = sidecar
        .and_then(|sidecar| fs::read(sidecar).ok())
        .or_else(|| regular_nofollow(&legacy).then(|| fs::read(legacy).ok()).flatten())?;
    let manifest = serde_json::from_slice::<SnapshotManifest>(&raw).ok()?;
    matches!(manifest.version, SNAPSHOT_MANIFEST_LEGACY_VERSION | SNAPSHOT_MANIFEST_VERSION).then_some(manifest)
}
fn snapshot_internal_name(value: &std::ffi::OsStr) -> bool {
    matches!(value.to_str(), Some(".trash" | ".versions" | ".uploads" | ".thumbs" | ".previews"))
}
fn snapshot_internal_relative(path: &Path) -> bool {
    matches!(path.components().next(),Some(Component::Normal(value)) if snapshot_internal_name(value))
}
fn valid_manifest_key(key: &str) -> bool {
    let path = Path::new(key);
    !key.is_empty()
        && !path.is_absolute()
        && !snapshot_internal_relative(path)
        && path.components().all(|component| matches!(component, Component::Normal(_)))
}
fn manifest_visible_paths(manifest: &SnapshotManifest) -> HashSet<String> {
    let mut paths = manifest.directories.keys().filter(|key| valid_manifest_key(key)).cloned().collect::<HashSet<_>>();
    for key in manifest.files.keys() {
        if !valid_manifest_key(key) {
            continue;
        }
        paths.insert(key.clone());
        let mut parent = Path::new(key).parent();
        while let Some(value) = parent {
            if value.as_os_str().is_empty() {
                break;
            }
            let path = value.to_string_lossy().replace('\\', "/");
            if valid_manifest_key(&path) {
                paths.insert(path);
            }
            parent = value.parent();
        }
    }
    paths
}
fn capture_shared_owners(config: &Config, scope: &str, manifest: &mut SnapshotManifest) -> Result<()> {
    if scope != "shared" {
        return Ok(());
    }
    let allowed = manifest_visible_paths(manifest);
    let conn = db::open(&config.db)?;
    let mut statement = conn.prepare("SELECT path,owner_id FROM shared_path_owners ORDER BY path")?;
    for row in statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (path, owner) = row?;
        if allowed.contains(&path) && valid_manifest_key(&path) {
            manifest.shared_owners.insert(path, owner);
        }
    }
    manifest.shared_owners_complete = true;
    Ok(())
}
fn path_in_restore_range(path: &str, prefix: Option<&str>) -> bool {
    prefix.is_none_or(|base| path == base || path.strip_prefix(base).is_some_and(|rest| rest.starts_with('/')))
}
fn reconcile_shared_owners(
    conn: &mut Connection,
    actor: &str,
    manifest: &SnapshotManifest,
    prefix: Option<&str>,
) -> Result<()> {
    let allowed = manifest_visible_paths(manifest);
    let tx = conn.transaction()?;
    let users = {
        let mut statement = tx.prepare("SELECT id FROM users")?;
        statement.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<HashSet<_>>>()?
    };
    let existing = {
        let mut statement = tx.prepare("SELECT path,owner_id FROM shared_path_owners")?;
        statement
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<BTreeMap<_, _>>>()?
    };
    for path in existing.keys() {
        if !path_in_restore_range(path, prefix) {
            continue;
        }
        let remove =
            !allowed.contains(path) || (manifest.shared_owners_complete && !manifest.shared_owners.contains_key(path));
        if remove {
            tx.execute("DELETE FROM shared_path_owners WHERE path=?", params![path])?;
        }
    }
    for (path, owner) in
        manifest.shared_owners.iter().filter(|(path, _)| allowed.contains(*path) && path_in_restore_range(path, prefix))
    {
        let restored_owner = if users.contains(owner) { owner.as_str() } else { actor };
        tx.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,?) ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id",params![path,restored_owner,auth::now()])?;
    }
    if !manifest.shared_owners_complete {
        for path in allowed.iter().filter(|path| {
            path_in_restore_range(path, prefix)
                && !existing.contains_key(*path)
                && !manifest.shared_owners.contains_key(*path)
        }) {
            tx.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,?) ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id",params![path,actor,auth::now()])?;
        }
    }
    tx.commit()?;
    Ok(())
}
fn restore_shared_owners(
    config: &Config,
    actor: &str,
    scope: &str,
    manifest: &SnapshotManifest,
    prefix: Option<&str>,
) -> Result<()> {
    if scope != "shared" {
        return Ok(());
    }
    let mut conn = db::open(&config.db)?;
    reconcile_shared_owners(&mut conn, actor, manifest, prefix)
}

fn copy_snapshot_file(source: &Path, target: &Path, signature: &SnapshotFile) -> Result<()> {
    let source_meta = fs::symlink_metadata(source)?;
    if source_meta.file_type().is_symlink() || !source_meta.is_file() {
        bail!("snapshot-unsafe-entry")
    }
    let _method = storage_backend::clone_file(source, target)?;
    inherit_owner(target, &source_meta)?;
    fs::set_permissions(target, fs::Permissions::from_mode(signature.mode))?;
    if let Some(expected) = signature.sha256.as_deref() {
        if file_hash(target)? != expected {
            bail!("snapshot-copy-hash-mismatch")
        }
    }
    Ok(())
}

fn write_manifest(target: &Path, manifest: &SnapshotManifest) -> Result<()> {
    let snapshot_root = target.parent().context("snapshot-storage-invalid")?;
    let owner = fs::symlink_metadata(snapshot_root)?;
    let path = manifest_sidecar_path(target).context("snapshot-storage-invalid")?;
    let directory = ensure_internal_directory(snapshot_root, SNAPSHOT_MANIFEST_DIR, 0o770)?;
    let temporary = directory.join(format!(".manifest-{}.tmp", crate::security::random_token(8)));
    let payload = serde_json::to_vec(manifest)?;
    let result = (|| -> Result<()> {
        let mut output = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?;
        set_owner(&temporary, owner.uid(), owner.gid())?;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o660))?;
        output.write_all(&payload)?;
        output.sync_all()?;
        drop(output);
        fs::rename(&temporary, &path)?;
        if let Ok(manifests) = fs::File::open(&directory) {
            let _ = manifests.sync_all();
        }
        if let Ok(snapshot) = fs::File::open(target) {
            let _ = snapshot.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    };
    result
}
fn remove_manifest_sidecar(target: &Path) {
    if let Some(path) = manifest_sidecar_path(target) {
        let Some(parent) = path.parent() else { return };
        if !manifest_directory_safe(parent) {
            return;
        }
        let _ = fs::remove_file(&path);
        if let Ok(directory) = fs::File::open(parent) {
            let _ = directory.sync_all();
        }
    }
}

fn visible_snapshot_files(path: &Path, exclude_scope_internal: bool) -> Result<BTreeSet<String>> {
    let mut files = BTreeSet::new();
    for entry in WalkDir::new(path).min_depth(1).follow_links(false).into_iter().filter_entry(|entry| {
        !exclude_scope_internal || entry.depth() != 1 || !snapshot_internal_name(entry.file_name())
    }) {
        let entry = entry?;
        let relative = entry.path().strip_prefix(path)?;
        if exclude_scope_internal && snapshot_internal_relative(relative) {
            continue;
        }
        if entry.file_type().is_symlink() {
            bail!("snapshot-unsafe-entry")
        }
        if entry.file_type().is_file() {
            files.insert(relative.to_str().context("snapshot-path-not-utf8")?.to_owned());
        }
    }
    Ok(files)
}
fn visible_snapshot_directories(path: &Path, exclude_scope_internal: bool) -> Result<BTreeSet<String>> {
    let mut directories = BTreeSet::new();
    for entry in WalkDir::new(path).min_depth(1).follow_links(false).into_iter().filter_entry(|entry| {
        !exclude_scope_internal || entry.depth() != 1 || !snapshot_internal_name(entry.file_name())
    }) {
        let entry = entry?;
        let relative = entry.path().strip_prefix(path)?;
        if exclude_scope_internal && snapshot_internal_relative(relative) {
            continue;
        }
        if entry.file_type().is_symlink() {
            bail!("snapshot-unsafe-entry")
        }
        if entry.file_type().is_dir() {
            directories.insert(relative.to_str().context("snapshot-path-not-utf8")?.to_owned());
        }
    }
    Ok(directories)
}

fn verify_tree_with_manifest_impl(
    path: &Path,
    manifest: &SnapshotManifest,
    ignore_legacy_manifest: bool,
    exclude_scope_internal: bool,
) -> Result<Value> {
    let mut actual = visible_snapshot_files(path, exclude_scope_internal)?;
    if ignore_legacy_manifest {
        actual.remove(SNAPSHOT_MANIFEST);
    }
    let expected = manifest.files.keys().cloned().collect::<BTreeSet<_>>();
    let mut missing = Vec::new();
    let mut corrupt = Vec::new();
    let mut legacy_hashes = 0usize;
    for (key, signature) in &manifest.files {
        if !valid_manifest_key(key) {
            corrupt.push(key.clone());
            continue;
        }
        let target = path.join(key);
        let Ok(meta) = fs::symlink_metadata(&target) else {
            missing.push(key.clone());
            continue;
        };
        if meta.file_type().is_symlink()
            || !meta.is_file()
            || meta.len() != signature.size
            || (meta.mode() & 0o7777) != signature.mode
        {
            corrupt.push(key.clone());
            continue;
        }
        if let Some(expected_hash) = signature.sha256.as_deref() {
            if file_hash(&target)? != expected_hash {
                corrupt.push(key.clone());
            }
        } else {
            legacy_hashes += 1;
        }
    }
    let extra = actual.difference(&expected).cloned().collect::<Vec<_>>();
    let mut missing_directories = Vec::new();
    let mut corrupt_directories = Vec::new();
    let mut extra_directories = Vec::new();
    if manifest.directories_complete {
        let actual_directories = visible_snapshot_directories(path, exclude_scope_internal)?;
        let expected_directories = manifest.directories.keys().cloned().collect::<BTreeSet<_>>();
        for (key, mode) in &manifest.directories {
            if !valid_manifest_key(key) {
                corrupt_directories.push(key.clone());
                continue;
            }
            let target = path.join(key);
            let Ok(meta) = fs::symlink_metadata(&target) else {
                missing_directories.push(key.clone());
                continue;
            };
            if meta.file_type().is_symlink() || !meta.is_dir() || (meta.mode() & 0o7777) != *mode {
                corrupt_directories.push(key.clone());
            }
        }
        extra_directories = actual_directories.difference(&expected_directories).cloned().collect::<Vec<_>>();
    }
    let visible_paths = manifest_visible_paths(manifest);
    let owner_metadata_invalid = manifest
        .shared_owners
        .iter()
        .any(|(key, owner)| !valid_manifest_key(key) || owner.is_empty() || !visible_paths.contains(key));
    let status = if !missing.is_empty()
        || !corrupt.is_empty()
        || !extra.is_empty()
        || !missing_directories.is_empty()
        || !corrupt_directories.is_empty()
        || !extra_directories.is_empty()
        || owner_metadata_invalid
    {
        "corrupt"
    } else if legacy_hashes > 0 || !manifest.directories_complete {
        "legacy"
    } else {
        "ok"
    };
    Ok(
        json!({"status":status,"manifest_version":manifest.version,"files":manifest.files.len(),"directories":manifest.directories.len(),"missing":missing,"corrupt":corrupt,"extra":extra,"missing_directories":missing_directories,"corrupt_directories":corrupt_directories,"extra_directories":extra_directories,"legacy_hashes":legacy_hashes,"owner_metadata_invalid":owner_metadata_invalid}),
    )
}
fn verify_tree_with_manifest(path: &Path, manifest: &SnapshotManifest) -> Result<Value> {
    verify_tree_with_manifest_impl(path, manifest, false, false)
}
fn verify_scope_tree_with_manifest(path: &Path, manifest: &SnapshotManifest) -> Result<Value> {
    verify_tree_with_manifest_impl(path, manifest, false, true)
}

fn verify_snapshot_tree(path: &Path) -> Result<Value> {
    if !snapshot_dir(path) {
        bail!("snapshot-not-found")
    }
    let sidecar = has_sidecar_manifest(path);
    let manifest = read_manifest(path).context("snapshot-manifest-invalid")?;
    verify_tree_with_manifest_impl(path, &manifest, !sidecar, false)
}

fn rename_exchange(a: &Path, b: &Path) -> Result<()> {
    let a = CString::new(a.as_os_str().as_bytes())?;
    let b = CString::new(b.as_os_str().as_bytes())?;
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

fn remove_path(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || meta.is_file() {
        fs::remove_file(path)?
    } else if meta.is_dir() {
        fs::remove_dir_all(path)?
    } else {
        bail!("snapshot-unsupported-entry")
    }
    Ok(())
}

// `link_base` is only supplied while creating a new snapshot. Files with the
// same source signature are hard-linked from the previous snapshot, so only
// changed files consume additional data blocks. A restore deliberately passes
// None: the restored live tree must not share writable inodes with a snapshot.
fn clone_tree_impl(
    source: &Path,
    target: &Path,
    max_files: usize,
    link_base: Option<&Path>,
    exclude_scope_internal: bool,
) -> Result<(usize, u64, usize, SnapshotManifest)> {
    let source_root_meta = fs::symlink_metadata(source)?;
    if source_root_meta.file_type().is_symlink() || !source_root_meta.is_dir() {
        bail!("snapshot-unsafe-entry")
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    builder.create(target)?;
    inherit_owner(target, &source_root_meta)?;
    fs::set_permissions(target, fs::Permissions::from_mode(0o700))?;
    let previous = link_base.filter(|path| snapshot_dir(path)).and_then(read_manifest);
    let mut manifest = SnapshotManifest {
        version: SNAPSHOT_MANIFEST_VERSION,
        files: BTreeMap::new(),
        directories: BTreeMap::new(),
        directories_complete: true,
        shared_owners: BTreeMap::new(),
        shared_owners_complete: false,
    };
    let mut entries = WalkDir::new(source)
        .min_depth(1)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            !exclude_scope_internal || entry.depth() != 1 || !snapshot_internal_name(entry.file_name())
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.path().to_path_buf());
    let mut count = 0usize;
    let mut bytes = 0u64;
    let mut reused = 0usize;
    for entry in entries {
        let relative = entry.path().strip_prefix(source)?;
        if exclude_scope_internal && snapshot_internal_relative(relative) {
            continue;
        }
        if entry.file_type().is_symlink() {
            bail!("snapshot-unsafe-entry")
        }
        let dst = target.join(relative);
        if entry.file_type().is_dir() {
            let meta = fs::symlink_metadata(entry.path())?;
            let mode = meta.mode() & 0o7777;
            let key = relative.to_str().context("snapshot-path-not-utf8")?.to_owned();
            fs::create_dir_all(&dst)?;
            inherit_owner(&dst, &meta)?;
            fs::set_permissions(&dst, fs::Permissions::from_mode(mode))?;
            manifest.directories.insert(key, mode);
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        count += 1;
        if count > max_files {
            bail!("snapshot-too-large")
        }
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?
        }
        let meta = fs::symlink_metadata(entry.path())?;
        let key = relative.to_str().context("snapshot-path-not-utf8")?.to_owned();
        let metadata_signature = file_signature(&meta, None);
        let mut signature = None;
        let mut linked = false;
        if let (Some(base), Some(previous)) = (link_base.filter(|path| snapshot_dir(path)), previous.as_ref()) {
            if let Some(prior_signature) = previous.files.get(&key) {
                let metadata_unchanged = prior_signature.size == metadata_signature.size
                    && prior_signature.mtime_ns == metadata_signature.mtime_ns
                    && prior_signature.ctime_ns == metadata_signature.ctime_ns
                    && prior_signature.mode == metadata_signature.mode;
                if metadata_unchanged && prior_signature.sha256.is_some() {
                    let prior = base.join(relative);
                    if fs::symlink_metadata(&prior).map(|m| m.is_file() && !m.file_type().is_symlink()).unwrap_or(false)
                    {
                        linked = fs::hard_link(&prior, &dst).is_ok();
                        if linked {
                            reused += 1;
                            signature = Some(prior_signature.clone())
                        } else {
                            let _ = fs::remove_file(&dst);
                        }
                    }
                }
            }
        }
        let signature = match signature {
            Some(value) => value,
            None => {
                let digest = file_hash(entry.path())?;
                let value = file_signature(&meta, Some(digest));
                copy_snapshot_file(entry.path(), &dst, &value)?;
                value
            }
        };
        inherit_owner(&dst, &meta)?;
        fs::set_permissions(&dst, fs::Permissions::from_mode(signature.mode))?;
        bytes = bytes.saturating_add(signature.size);
        manifest.files.insert(key, signature);
    }
    Ok((count, bytes, reused, manifest))
}
trait SnapshotBackend: Sync {
    fn profile(&self) -> Value;
    fn clone_scope(
        &self,
        source: &Path,
        target: &Path,
        max_files: usize,
        link_base: Option<&Path>,
    ) -> Result<(usize, u64, usize, SnapshotManifest)>;
}
struct ApplicationHardlinkBackend;
impl SnapshotBackend for ApplicationHardlinkBackend {
    fn profile(&self) -> Value {
        json!({"kind":"application-hardlink","native":false,"same_storage":true,"point_in_time":false,"fallback":true,"fallback_reason":"native-backend-not-configured","concurrent_write_policy":"verify-and-fail-closed"})
    }
    fn clone_scope(
        &self,
        source: &Path,
        target: &Path,
        max_files: usize,
        link_base: Option<&Path>,
    ) -> Result<(usize, u64, usize, SnapshotManifest)> {
        clone_tree_impl(source, target, max_files, link_base, true)
    }
}
static APPLICATION_HARDLINK_BACKEND: ApplicationHardlinkBackend = ApplicationHardlinkBackend;
fn snapshot_backend() -> &'static dyn SnapshotBackend {
    &APPLICATION_HARDLINK_BACKEND
}
fn clone_tree(
    source: &Path,
    target: &Path,
    max_files: usize,
    link_base: Option<&Path>,
) -> Result<(usize, u64, usize, SnapshotManifest)> {
    clone_tree_impl(source, target, max_files, link_base, false)
}
fn clone_scope_tree(
    source: &Path,
    target: &Path,
    max_files: usize,
    link_base: Option<&Path>,
) -> Result<(usize, u64, usize, SnapshotManifest)> {
    snapshot_backend().clone_scope(source, target, max_files, link_base)
}
const MAX_SNAPSHOT_COUNT: i64 = 10_000;
const MAX_SNAPSHOT_FILES: i64 = 10_000_000;
fn snapshot_setting(name: &str, default: i64, min: i64, max: i64, error: &'static str) -> Result<i64> {
    backup_setting(name, default, min, max, error)
}
fn max_snapshots() -> Result<i64> {
    snapshot_setting("NAS_SNAPSHOT_MAX", 20, 1, MAX_SNAPSHOT_COUNT, "invalid-snapshot-max")
}
fn max_files() -> Result<usize> {
    usize::try_from(snapshot_setting(
        "NAS_SNAPSHOT_MAX_FILES",
        200_000,
        1,
        MAX_SNAPSHOT_FILES,
        "invalid-snapshot-max-files",
    )?)
    .map_err(|_| anyhow::anyhow!("invalid-snapshot-max-files"))
}
fn snapshot_scope_root(config: &Config, user: &SessionUser, scope: &str) -> Result<PathBuf> {
    if user.guest || (scope == "shared" && user.role != "admin") {
        bail!("forbidden")
    }
    let live = auth::scope_root(config, user, scope)?;
    mutations::require_scope_write(config, user, scope)?;
    Ok(live)
}
fn valid_storage_name(storage: &str) -> bool {
    let path = Path::new(storage);
    !storage.is_empty()
        && !storage.starts_with('.')
        && path.components().count() == 1
        && matches!(path.components().next(), Some(Component::Normal(_)))
}
fn remove_storage_from_root(snapshot_root: &Path, storage: &str) -> Result<()> {
    if !valid_storage_name(storage) {
        bail!("snapshot-storage-invalid")
    }
    let target = snapshot_root.join(storage);
    if let Some(sidecar) = manifest_sidecar_path(&target) {
        if let Some(directory) = sidecar.parent() {
            if directory.exists() && !manifest_directory_safe(directory) {
                bail!("snapshot-storage-invalid")
            }
        }
    }
    match fs::symlink_metadata(&target) {
        Ok(meta) if meta.file_type().is_symlink() => bail!("snapshot-storage-invalid"),
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(&target)?,
        Ok(_) => bail!("snapshot-storage-invalid"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    remove_manifest_sidecar(&target);
    Ok(())
}
pub fn remove_storage(config: &Config, storage: &str) -> Result<()> {
    let snapshot_root = root(config)?;
    remove_storage_from_root(&snapshot_root, storage)
}

fn reconcile_catalog(conn: &Connection, snapshots_root: &Path) -> Result<Value> {
    let rows = {
        let mut statement = conn.prepare("SELECT id,storage,state FROM snapshots ORDER BY created,id")?;
        statement
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut creating_ids = HashSet::new();
    let mut referenced = HashSet::new();
    let mut recovered = Vec::new();
    let mut failed = Vec::new();
    let mut missing = Vec::new();
    let mut active_creating = Vec::new();
    let mut cleaned_storage = Vec::new();
    let mut cleanup_failed = Vec::new();
    let mut legacy = 0usize;
    for (id, storage, state) in rows {
        if state == "creating" {
            creating_ids.insert(id.clone());
        }
        if !valid_storage_name(&storage) {
            conn.execute("UPDATE snapshots SET state='failed',updated=? WHERE id=?", params![auth::now(), id])?;
            failed.push(id);
            continue;
        }
        referenced.insert(storage.clone());
        let path = snapshots_root.join(&storage);
        match state.as_str() {
            "creating" => {
                if creation_lock_active(snapshots_root, &id)? {
                    active_creating.push(id);
                    continue;
                }
                let manifest = read_manifest(&path);
                if snapshot_dir(&path) && manifest.is_some() {
                    let manifest = manifest.unwrap();
                    let check = verify_tree_with_manifest_impl(&path, &manifest, !has_sidecar_manifest(&path), false)?;
                    if check["status"] != "corrupt" {
                        let files = manifest.files.len() as i64;
                        let bytes = manifest.files.values().map(|file| file.size).sum::<u64>() as i64;
                        conn.execute("UPDATE snapshots SET state='ready',files=?,bytes=?,updated=? WHERE id=? AND state='creating'",params![files,bytes,auth::now(),id])?;
                        if check["status"] == "legacy" {
                            legacy += 1
                        }
                        recovered.push(id);
                        continue;
                    }
                }
                conn.execute(
                    "UPDATE snapshots SET state='failed',updated=? WHERE id=? AND state='creating'",
                    params![auth::now(), id],
                )?;
                failed.push(id);
                match remove_storage_from_root(snapshots_root, &storage) {
                    Ok(()) => cleaned_storage.push(storage),
                    Err(error) => cleanup_failed.push(json!({"storage":storage,"error":error.to_string()})),
                }
            }
            "ready" => {
                if !snapshot_dir(&path) {
                    conn.execute(
                        "UPDATE snapshots SET state='failed',updated=? WHERE id=? AND state='ready'",
                        params![auth::now(), id],
                    )?;
                    missing.push(id);
                } else if let Some(manifest) = read_manifest(&path) {
                    if manifest.version == SNAPSHOT_MANIFEST_LEGACY_VERSION || !manifest.directories_complete {
                        legacy += 1
                    }
                } else {
                    conn.execute(
                        "UPDATE snapshots SET state='failed',updated=? WHERE id=? AND state='ready'",
                        params![auth::now(), id],
                    )?;
                    failed.push(id);
                }
            }
            _ => {}
        }
    }
    let cleaned_creation_locks = cleanup_orphan_creation_locks(snapshots_root, &creating_ids)?;
    let mut orphan_storage = Vec::new();
    for entry in fs::read_dir(snapshots_root)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || referenced.contains(&name) {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path())?;
        if meta.is_dir() && !meta.file_type().is_symlink() {
            orphan_storage.push(name)
        }
    }
    orphan_storage.sort();
    let mut orphan_manifests = Vec::new();
    let mut cleaned_manifests = 0usize;
    let manifests = snapshots_root.join(SNAPSHOT_MANIFEST_DIR);
    if manifests.exists() {
        if !manifest_directory_safe(&manifests) {
            bail!("snapshot-storage-invalid")
        }
        for entry in fs::read_dir(&manifests)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(storage) = name.strip_suffix(".json") else { continue };
            if !valid_storage_name(storage) || referenced.contains(storage) {
                continue;
            }
            let storage_path = snapshots_root.join(storage);
            if snapshot_dir(&storage_path) {
                orphan_manifests.push(storage.to_owned())
            } else if regular_nofollow(&entry.path()) {
                fs::remove_file(entry.path())?;
                cleaned_manifests += 1;
            }
        }
        sync_dir(&manifests)
    }
    orphan_manifests.sort();
    Ok(
        json!({"v":1,"recovered":recovered,"failed":failed,"missing":missing,"active_creating":active_creating,"cleaned_storage":cleaned_storage,"cleanup_failed":cleanup_failed,"legacy":legacy,"orphan_storage":orphan_storage,"orphan_manifests":orphan_manifests,"cleaned_manifests":cleaned_manifests,"cleaned_creation_locks":cleaned_creation_locks}),
    )
}
pub fn reconcile(config: &Config) -> Result<Value> {
    let snapshots_root = root(config)?;
    let conn = db::open(&config.db)?;
    reconcile_catalog(&conn, &snapshots_root)
}

pub fn create(config: &Config, user: &SessionUser, scope: &str, label: &str) -> Result<Value> {
    valid_label(label)?;
    let live = snapshot_scope_root(config, user, scope)?;
    let snapshot_root = root(config)?;
    let id = uuid::Uuid::new_v4().to_string();
    let _creation_guard = acquire_creation_lock(&snapshot_root, &id)?;
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let n: i64 = tx.query_row(
        "SELECT count(*) FROM snapshots WHERE owner_id=? AND scope=? AND state!='failed'",
        params![user.id, scope],
        |r| r.get(0),
    )?;
    if n >= max_snapshots()? {
        bail!("snapshot-limit-reached")
    }
    let previous_storage:Option<String>=tx.query_row("SELECT storage FROM snapshots WHERE owner_id=? AND scope=? AND state='ready' ORDER BY created DESC,id DESC LIMIT 1",params![user.id,scope],|r|r.get(0)).optional()?;
    tx.execute(
        "INSERT INTO snapshots(id,owner_id,scope,label,storage,state,created,updated) VALUES(?,?,?,?,?,'creating',?,?)",
        params![id, user.id, scope, label, id, now, now],
    )?;
    tx.commit()?;
    let target = snapshot_root.join(&id);
    let previous = previous_storage
        .map(|storage| -> Result<PathBuf> {
            if !valid_storage_name(&storage) {
                bail!("snapshot-storage-invalid")
            }
            Ok(snapshot_root.join(storage))
        })
        .transpose()?;
    let link_base = previous.as_deref().filter(|path| snapshot_dir(path));
    let cloned =
        clone_scope_tree(&live, &target, max_files()?, link_base).and_then(|(files_n, bytes, reused, mut manifest)| {
            capture_shared_owners(config, scope, &mut manifest)?;
            write_manifest(&target, &manifest)?;
            Ok((files_n, bytes, reused))
        });
    let (files_n, bytes, reused) = match cloned {
        Ok(value) => value,
        Err(error) => {
            let _ = remove_storage_from_root(&snapshot_root, &id);
            let conn = db::open(&config.db)?;
            conn.execute("UPDATE snapshots SET state='failed',updated=? WHERE id=?", params![auth::now(), id])?;
            return Err(error);
        }
    };
    let conn = db::open(&config.db)?;
    conn.execute(
        "UPDATE snapshots SET state='ready',files=?,bytes=?,updated=? WHERE id=? AND state='creating'",
        params![files_n as i64, bytes as i64, auth::now(), id],
    )?;
    audit(
        &conn,
        &user.id,
        "snapshot.created",
        label,
        json!({"snapshot_id":id,"scope":scope,"files":files_n,"bytes":bytes,"storage_mode":"incremental-hardlink","reused_files":reused,"copied_files":files_n.saturating_sub(reused)}),
    )?;
    Ok(
        json!({"id":id,"label":label,"scope":scope,"files":files_n,"bytes":bytes,"state":"ready","created":now,"storage_mode":"incremental-hardlink","reused_files":reused,"copied_files":files_n.saturating_sub(reused)}),
    )
}
pub fn list(config: &Config, user: &SessionUser, scope: Option<&str>) -> Result<Vec<Value>> {
    let conn = db::open_readonly(&config.db)?;
    let mut out = Vec::new();
    if let Some(scope) = scope {
        let mut s=conn.prepare("SELECT id,label,scope,files,bytes,state,created,locked_until FROM snapshots WHERE owner_id=? AND scope=? AND state='ready' ORDER BY created DESC,id")?;
        for row in s.query_map(params![user.id,scope],|r|Ok(json!({"id":r.get::<_,String>(0)?,"label":r.get::<_,String>(1)?,"scope":r.get::<_,String>(2)?,"files":r.get::<_,i64>(3)?,"bytes":r.get::<_,i64>(4)?,"state":r.get::<_,String>(5)?,"created":r.get::<_,i64>(6)?,"locked_until":r.get::<_,i64>(7)?})))?{out.push(row?)}
    } else {
        let mut s=conn.prepare("SELECT id,label,scope,files,bytes,state,created,locked_until FROM snapshots WHERE owner_id=? AND state='ready' ORDER BY created DESC,id")?;
        for row in s.query_map(params![user.id],|r|Ok(json!({"id":r.get::<_,String>(0)?,"label":r.get::<_,String>(1)?,"scope":r.get::<_,String>(2)?,"files":r.get::<_,i64>(3)?,"bytes":r.get::<_,i64>(4)?,"state":r.get::<_,String>(5)?,"created":r.get::<_,i64>(6)?,"locked_until":r.get::<_,i64>(7)?})))?{out.push(row?)}
    }
    Ok(out)
}
pub fn health(config: &Config, user: &SessionUser) -> Result<Value> {
    let snapshots_root = root(config)?;
    let conn = db::open_readonly(&config.db)?;
    let rows = {
        let mut statement = conn.prepare("SELECT storage,state FROM snapshots WHERE owner_id=? ORDER BY created,id")?;
        statement
            .query_map(params![user.id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut ready = 0usize;
    let mut failed = 0usize;
    let mut legacy = 0usize;
    let mut invalid = 0usize;
    for (storage, state) in rows {
        match state.as_str() {
            "ready" => {
                ready += 1;
                let path = snapshots_root.join(storage);
                match read_manifest(&path) {
                    Some(manifest) if snapshot_dir(&path) => {
                        if manifest.version == SNAPSHOT_MANIFEST_LEGACY_VERSION || !manifest.directories_complete {
                            legacy += 1
                        }
                    }
                    _ => invalid += 1,
                }
            }
            "failed" => failed += 1,
            _ => {}
        }
    }
    let status = if invalid > 0 {
        "critical"
    } else if legacy > 0 {
        "warning"
    } else {
        "ok"
    };
    Ok(
        json!({"status":status,"backend":snapshot_backend().profile(),"ready":ready,"failed":failed,"legacy":legacy,"invalid":invalid}),
    )
}
#[derive(Clone)]
struct Snap {
    id: String,
    scope: String,
    label: String,
    storage: String,
}
fn owned(config: &Config, user: &SessionUser, id: &str) -> Result<Snap> {
    let conn = db::open_readonly(&config.db)?;
    let row = conn
        .query_row(
            "SELECT id,scope,label,storage FROM snapshots WHERE id=? AND owner_id=? AND state='ready'",
            params![id, user.id],
            |r| Ok(Snap { id: r.get(0)?, scope: r.get(1)?, label: r.get(2)?, storage: r.get(3)? }),
        )
        .optional()?
        .context("snapshot-not-found")?;
    if !valid_storage_name(&row.storage) {
        bail!("snapshot-storage-invalid")
    }
    Ok(row)
}

const SNAPSHOT_RESTORE_JOURNAL_VERSION: u8 = 1;
const SNAPSHOT_PATH_RESTORE_JOURNAL_VERSION: u8 = 1;
#[derive(Clone, Debug, Deserialize, Serialize)]
struct SnapshotRestoreJournal {
    version: u8,
    id: String,
    owner_id: String,
    scope: String,
    snapshot_id: String,
    staged: String,
    old: String,
    rollback_id: String,
    desired: Vec<String>,
    created: i64,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
struct SnapshotPathRestoreJournal {
    version: u8,
    id: String,
    owner_id: String,
    scope: String,
    snapshot_id: String,
    path: String,
    staged: String,
    had_target: bool,
    before_fingerprint: Option<String>,
    rollback_version_id: Option<String>,
    rollback_snapshot_id: Option<String>,
    created: i64,
}
fn restore_journal_root(config: &Config) -> Result<PathBuf> {
    let parent = root(config)?;
    let path = parent.join(".restore-journals");
    shared_directory(&path, &parent, 0o770)?;
    Ok(path)
}
fn path_restore_journal_root(config: &Config) -> Result<PathBuf> {
    let parent = root(config)?;
    let path = parent.join(".path-restore-journals");
    shared_directory(&path, &parent, 0o770)?;
    Ok(path)
}
static RESTORE_SCOPE_LOCKS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static RESTORE_SNAPSHOT_LOCKS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
struct RestoreScopeGuard {
    key: String,
    snapshot: String,
}
impl Drop for RestoreScopeGuard {
    fn drop(&mut self) {
        let scope_locks = RESTORE_SCOPE_LOCKS.get_or_init(|| Mutex::new(HashSet::new()));
        scope_locks.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&self.key);
        let snapshot_locks = RESTORE_SNAPSHOT_LOCKS.get_or_init(|| Mutex::new(HashSet::new()));
        snapshot_locks.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&self.snapshot);
    }
}
fn pending_restore_journals(config: &Config) -> Result<Vec<SnapshotRestoreJournal>> {
    let directory = restore_journal_root(config)?;
    let mut journals = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.path().extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let raw = fs::read(entry.path()).context("snapshot-restore-journal-invalid")?;
        let journal =
            serde_json::from_slice::<SnapshotRestoreJournal>(&raw).context("snapshot-restore-journal-invalid")?;
        if journal.version != SNAPSHOT_RESTORE_JOURNAL_VERSION {
            bail!("snapshot-restore-journal-invalid")
        }
        journals.push(journal)
    }
    Ok(journals)
}
fn pending_path_restore_journals(config: &Config) -> Result<Vec<SnapshotPathRestoreJournal>> {
    let directory = path_restore_journal_root(config)?;
    let mut journals = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.path().extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let raw = fs::read(entry.path()).context("snapshot-restore-journal-invalid")?;
        let journal =
            serde_json::from_slice::<SnapshotPathRestoreJournal>(&raw).context("snapshot-restore-journal-invalid")?;
        if journal.version != SNAPSHOT_PATH_RESTORE_JOURNAL_VERSION || !valid_manifest_key(&journal.path) {
            bail!("snapshot-restore-journal-invalid")
        }
        journals.push(journal)
    }
    Ok(journals)
}
fn acquire_restore_scope(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    snapshot: &str,
) -> Result<RestoreScopeGuard> {
    let key = format!("{}\0{}", user.id, scope);
    let scope_locks = RESTORE_SCOPE_LOCKS.get_or_init(|| Mutex::new(HashSet::new()));
    let mut held = scope_locks.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if held.contains(&key)
        || pending_restore_journals(config)?.iter().any(|journal| journal.owner_id == user.id && journal.scope == scope)
        || pending_path_restore_journals(config)?
            .iter()
            .any(|journal| journal.owner_id == user.id && journal.scope == scope)
    {
        bail!("snapshot-restore-in-progress")
    }
    let snapshot_locks = RESTORE_SNAPSHOT_LOCKS.get_or_init(|| Mutex::new(HashSet::new()));
    let mut snapshots = snapshot_locks.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if snapshots.contains(snapshot) {
        bail!("snapshot-restore-in-progress")
    }
    held.insert(key.clone());
    snapshots.insert(snapshot.to_owned());
    Ok(RestoreScopeGuard { key, snapshot: snapshot.to_owned() })
}
fn snapshot_restore_active(config: &Config, id: &str) -> Result<bool> {
    let snapshot_locks = RESTORE_SNAPSHOT_LOCKS.get_or_init(|| Mutex::new(HashSet::new()));
    if snapshot_locks.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).contains(id) {
        return Ok(true);
    }
    Ok(pending_restore_journals(config)?.iter().any(|journal| journal.snapshot_id == id)
        || pending_path_restore_journals(config)?.iter().any(|journal| journal.snapshot_id == id))
}
fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}
fn valid_top_name(name: &str) -> bool {
    !name.is_empty()
        && !snapshot_internal_name(std::ffi::OsStr::new(name))
        && Path::new(name).components().count() == 1
        && matches!(Path::new(name).components().next(), Some(Component::Normal(_)))
}
fn visible_top_names(path: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if snapshot_internal_name(entry.file_name().as_os_str()) {
            continue;
        }
        if !valid_top_name(&name) {
            bail!("snapshot-unsafe-entry")
        }
        names.push(name)
    }
    names.sort();
    Ok(names)
}
fn sync_dir(path: &Path) {
    if let Ok(directory) = fs::File::open(path) {
        let _ = directory.sync_all();
    }
}
fn internal_restore_path(snapshot_root: &Path, name: &str, prefix: &str) -> Result<PathBuf> {
    if !name.starts_with(prefix)
        || Path::new(name).components().count() != 1
        || !matches!(Path::new(name).components().next(), Some(Component::Normal(_)))
    {
        bail!("snapshot-restore-journal-invalid")
    }
    Ok(snapshot_root.join(name))
}
fn restore_journal_path(config: &Config, id: &str) -> Result<PathBuf> {
    if id.is_empty() || id.contains('/') || id.contains('\\') {
        bail!("snapshot-restore-journal-invalid")
    }
    Ok(restore_journal_root(config)?.join(format!("{id}.json")))
}
fn write_restore_journal(config: &Config, journal: &SnapshotRestoreJournal) -> Result<()> {
    let directory = restore_journal_root(config)?;
    let target = restore_journal_path(config, &journal.id)?;
    let temporary = directory.join(format!(".{}.{}.tmp", journal.id, crate::security::random_token(6)));
    let payload = serde_json::to_vec(journal)?;
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?;
    fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))?;
    file.write_all(&payload)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, &target)?;
    sync_dir(&directory);
    Ok(())
}
fn path_restore_journal_path(config: &Config, id: &str) -> Result<PathBuf> {
    if id.is_empty() || id.contains('/') || id.contains('\\') {
        bail!("snapshot-restore-journal-invalid")
    }
    Ok(path_restore_journal_root(config)?.join(format!("{id}.json")))
}
fn write_path_restore_journal(config: &Config, journal: &SnapshotPathRestoreJournal) -> Result<()> {
    let directory = path_restore_journal_root(config)?;
    let target = path_restore_journal_path(config, &journal.id)?;
    let temporary = directory.join(format!(".{}.{}.tmp", journal.id, crate::security::random_token(6)));
    let payload = serde_json::to_vec(journal)?;
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?;
    fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))?;
    file.write_all(&payload)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, &target)?;
    sync_dir(&directory);
    Ok(())
}
fn apply_visible_restore(live: &Path, staged: &Path, old: &Path, desired_names: &[String]) -> Result<()> {
    let desired = desired_names.iter().cloned().collect::<HashSet<_>>();
    if desired.len() != desired_names.len() || desired_names.iter().any(|name| !valid_top_name(name)) {
        bail!("snapshot-restore-journal-invalid")
    }
    for name in visible_top_names(live)? {
        if desired.contains(&name) {
            continue;
        }
        let current = live.join(&name);
        let prior = old.join(&name);
        if path_exists(&current) {
            if path_exists(&prior) {
                bail!("snapshot-restore-conflict")
            }
            mutations::rename_noreplace(&current, &prior)?;
            sync_dir(live);
            sync_dir(old);
        }
    }
    for name in desired_names {
        let source_path = staged.join(name);
        let live_path = live.join(name);
        let old_path = old.join(name);
        if path_exists(&source_path) {
            if path_exists(&live_path) {
                if path_exists(&old_path) {
                    bail!("snapshot-restore-conflict")
                }
                mutations::rename_noreplace(&live_path, &old_path)?;
                sync_dir(live);
                sync_dir(old);
            }
            mutations::rename_noreplace(&source_path, &live_path)?;
            sync_dir(staged);
            sync_dir(live);
        } else if !path_exists(&live_path) {
            bail!("snapshot-restore-journal-incomplete")
        }
    }
    Ok(())
}
fn exact_tree_matches(source: &Path, target: &Path, exact_modes: bool) -> Result<bool> {
    let source_meta = match fs::symlink_metadata(source) {
        Ok(value) => value,
        Err(_) => return Ok(false),
    };
    let target_meta = match fs::symlink_metadata(target) {
        Ok(value) => value,
        Err(_) => return Ok(false),
    };
    if source_meta.file_type().is_symlink() || target_meta.file_type().is_symlink() {
        return Ok(false);
    }
    if source_meta.is_file() {
        if !target_meta.is_file() || source_meta.len() != target_meta.len() {
            return Ok(false);
        }
        if exact_modes && (source_meta.mode() & 0o7777) != (target_meta.mode() & 0o7777) {
            return Ok(false);
        }
        return Ok(file_hash(source)? == file_hash(target)?);
    }
    if !source_meta.is_dir() || !target_meta.is_dir() {
        return Ok(false);
    }
    if exact_modes && (source_meta.mode() & 0o7777) != (target_meta.mode() & 0o7777) {
        return Ok(false);
    }
    let source_files = visible_snapshot_files(source, false)?;
    let target_files = visible_snapshot_files(target, false)?;
    if source_files != target_files {
        return Ok(false);
    }
    let source_dirs = visible_snapshot_directories(source, false)?;
    let target_dirs = visible_snapshot_directories(target, false)?;
    if source_dirs != target_dirs {
        return Ok(false);
    }
    for relative in source_files {
        let left = source.join(&relative);
        let right = target.join(&relative);
        let lm = fs::symlink_metadata(&left)?;
        let rm = fs::symlink_metadata(&right)?;
        if lm.len() != rm.len()
            || (exact_modes && (lm.mode() & 0o7777) != (rm.mode() & 0o7777))
            || file_hash(&left)? != file_hash(&right)?
        {
            return Ok(false);
        }
    }
    if exact_modes {
        for relative in source_dirs {
            let lm = fs::symlink_metadata(source.join(&relative))?;
            let rm = fs::symlink_metadata(target.join(&relative))?;
            if (lm.mode() & 0o7777) != (rm.mode() & 0o7777) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
fn path_matches_snapshot(
    snapshot_storage: &Path,
    target: &Path,
    path: &str,
    manifest: &SnapshotManifest,
) -> Result<bool> {
    let source = paths::safe_path(snapshot_storage, path)?;
    exact_tree_matches(&source, target, manifest.directories_complete)
}
fn path_fingerprint(path: &Path) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        bail!("snapshot-target-unsafe")
    }
    let mut hash = Sha256::new();
    if meta.is_file() {
        hash.update(b"file\0");
        hash.update(meta.len().to_le_bytes());
        hash.update((meta.mode() & 0o7777).to_le_bytes());
        hash.update(file_hash(path)?.as_bytes());
        return Ok(hex::encode(hash.finalize()));
    }
    if !meta.is_dir() {
        bail!("snapshot-target-unsafe")
    }
    hash.update(b"dir\0");
    hash.update((meta.mode() & 0o7777).to_le_bytes());
    for relative in visible_snapshot_directories(path, false)? {
        let item = path.join(&relative);
        let item_meta = fs::symlink_metadata(&item)?;
        hash.update(b"d\0");
        hash.update(relative.as_bytes());
        hash.update((item_meta.mode() & 0o7777).to_le_bytes());
    }
    for relative in visible_snapshot_files(path, false)? {
        let item = path.join(&relative);
        let item_meta = fs::symlink_metadata(&item)?;
        hash.update(b"f\0");
        hash.update(relative.as_bytes());
        hash.update(item_meta.len().to_le_bytes());
        hash.update((item_meta.mode() & 0o7777).to_le_bytes());
        hash.update(file_hash(&item)?.as_bytes());
    }
    Ok(hex::encode(hash.finalize()))
}
fn publish_path_restore(
    snapshot_storage: &Path,
    target: &Path,
    staged: &Path,
    path: &str,
    manifest: &SnapshotManifest,
    had_target: bool,
    before_fingerprint: Option<&str>,
) -> Result<()> {
    let target_matches = path_exists(target) && path_matches_snapshot(snapshot_storage, target, path, manifest)?;
    if target_matches {
        return Ok(());
    }
    if !path_exists(staged) || !path_matches_snapshot(snapshot_storage, staged, path, manifest)? {
        bail!("snapshot-restore-journal-incomplete")
    }
    if had_target {
        let current =
            fs::symlink_metadata(target).map_err(|_| anyhow::anyhow!("snapshot-restore-journal-incomplete"))?;
        if current.file_type().is_symlink() {
            bail!("snapshot-target-unsafe")
        }
        let expected = before_fingerprint.context("snapshot-restore-journal-invalid")?;
        if path_fingerprint(target)? != expected {
            bail!("snapshot-restore-conflict")
        }
        rename_exchange(staged, target)?;
    } else {
        if path_exists(target) {
            bail!("snapshot-restore-conflict")
        }
        mutations::rename_noreplace(staged, target)?;
    }
    if let Some(parent) = target.parent() {
        sync_dir(parent)
    }
    if let Some(parent) = staged.parent() {
        sync_dir(parent)
    }
    if !path_matches_snapshot(snapshot_storage, target, path, manifest)? {
        bail!("snapshot-restore-live-integrity-failed")
    }
    Ok(())
}
fn apply_path_restore_journal(config: &Config, journal: &SnapshotPathRestoreJournal) -> Result<Value> {
    if journal.version != SNAPSHOT_PATH_RESTORE_JOURNAL_VERSION || !valid_manifest_key(&journal.path) {
        bail!("snapshot-restore-journal-invalid")
    }
    let user = load_user(config, &journal.owner_id)?;
    let row = owned(config, &user, &journal.snapshot_id)?;
    if row.scope != journal.scope {
        bail!("snapshot-restore-journal-invalid")
    }
    let snapshots_root = root(config)?;
    let snapshot_storage = snapshots_root.join(&row.storage);
    let source_integrity = verify_snapshot_tree(&snapshot_storage)?;
    if source_integrity["status"] == "corrupt" {
        bail!("snapshot-integrity-failed")
    }
    let manifest = read_manifest(&snapshot_storage).context("snapshot-manifest-invalid")?;
    let live = auth::scope_write_root(config, &user, &journal.scope)?;
    let target = paths::safe_path(&live, &journal.path)?;
    let staged = internal_restore_path(&snapshots_root, &journal.staged, ".path-restore-")?;
    publish_path_restore(
        &snapshot_storage,
        &target,
        &staged,
        &journal.path,
        &manifest,
        journal.had_target,
        journal.before_fingerprint.as_deref(),
    )?;
    if !manifest.directories_complete {
        mutations::cooperative_permissions(&target)?
    }
    restore_shared_owners(config, &user.id, &journal.scope, &manifest, Some(&journal.path))?;
    if path_exists(&staged) {
        remove_path(&staged)?;
        sync_dir(&snapshots_root)
    }
    let journal_path = path_restore_journal_path(config, &journal.id)?;
    if journal_path.exists() {
        fs::remove_file(&journal_path)?;
        sync_dir(&path_restore_journal_root(config)?)
    }
    Ok(
        json!({"transaction_id":journal.id,"snapshot_id":journal.snapshot_id,"path":journal.path,"rollback_version_id":journal.rollback_version_id,"rollback_snapshot_id":journal.rollback_snapshot_id,"integrity":source_integrity}),
    )
}
fn apply_restore_journal(config: &Config, journal: &SnapshotRestoreJournal) -> Result<Value> {
    if journal.version != SNAPSHOT_RESTORE_JOURNAL_VERSION {
        bail!("snapshot-restore-journal-invalid")
    }
    let user = load_user(config, &journal.owner_id)?;
    let row = owned(config, &user, &journal.snapshot_id)?;
    if row.scope != journal.scope {
        bail!("snapshot-restore-journal-invalid")
    }
    let snapshot_root = root(config)?;
    let source = snapshot_root.join(&row.storage);
    let source_integrity = verify_snapshot_tree(&source)?;
    if source_integrity["status"] == "corrupt" {
        bail!("snapshot-integrity-failed")
    }
    let live = auth::scope_write_root(config, &user, &journal.scope)?;
    let staged = internal_restore_path(&snapshot_root, &journal.staged, ".restore-stage-")?;
    let old = internal_restore_path(&snapshot_root, &journal.old, ".restore-old-")?;
    if !snapshot_dir(&staged) || !snapshot_dir(&old) {
        bail!("snapshot-restore-journal-incomplete")
    }
    apply_visible_restore(&live, &staged, &old, &journal.desired)?;
    let manifest = read_manifest(&source).context("snapshot-manifest-invalid")?;
    let live_integrity = verify_scope_tree_with_manifest(&live, &manifest)?;
    if live_integrity["status"] == "corrupt" {
        bail!("snapshot-restore-live-integrity-failed")
    }
    restore_shared_owners(config, &user.id, &journal.scope, &manifest, None)?;
    if !manifest.directories_complete {
        for name in &journal.desired {
            let restored = live.join(name);
            if path_exists(&restored) {
                mutations::cooperative_permissions(&restored)?
            }
        }
    }
    let journal_path = restore_journal_path(config, &journal.id)?;
    if journal_path.exists() {
        fs::remove_file(&journal_path)?;
        sync_dir(&restore_journal_root(config)?)
    }
    let _ = fs::remove_dir_all(&old);
    let _ = fs::remove_dir_all(&staged);
    sync_dir(&snapshot_root);
    sync_dir(&live);
    Ok(
        json!({"transaction_id":journal.id,"snapshot_id":journal.snapshot_id,"rollback_id":journal.rollback_id,"integrity":live_integrity}),
    )
}
pub fn reconcile_restore_journals(config: &Config) -> Result<Value> {
    let directory = restore_journal_root(config)?;
    let mut recovered = Vec::new();
    let mut path_recovered = Vec::new();
    let mut failed = Vec::new();
    let mut entries = fs::read_dir(&directory)?.filter_map(Result::ok).collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let journal =
            match fs::read(&path).ok().and_then(|raw| serde_json::from_slice::<SnapshotRestoreJournal>(&raw).ok()) {
                Some(value) => value,
                None => {
                    failed.push(json!({"journal":entry.file_name().to_string_lossy(),"kind":"full","error":"invalid"}));
                    continue;
                }
            };
        match apply_restore_journal(config, &journal) {
            Ok(_) => recovered.push(journal.id),
            Err(error) => failed.push(json!({"journal":journal.id,"kind":"full","error":error.to_string()})),
        }
    }
    let path_directory = path_restore_journal_root(config)?;
    let mut path_entries = fs::read_dir(&path_directory)?.filter_map(Result::ok).collect::<Vec<_>>();
    path_entries.sort_by_key(|entry| entry.file_name());
    for entry in path_entries {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let journal = match fs::read(&path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<SnapshotPathRestoreJournal>(&raw).ok())
        {
            Some(value) => value,
            None => {
                failed.push(json!({"journal":entry.file_name().to_string_lossy(),"kind":"path","error":"invalid"}));
                continue;
            }
        };
        match apply_path_restore_journal(config, &journal) {
            Ok(_) => path_recovered.push(journal.id),
            Err(error) => failed.push(json!({"journal":journal.id,"kind":"path","error":error.to_string()})),
        }
    }
    Ok(json!({"v":1,"recovered":recovered,"path_recovered":path_recovered,"failed":failed}))
}

pub fn verify(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    let row = owned(config, user, id)?;
    let source = root(config)?.join(&row.storage);
    let result = verify_snapshot_tree(&source)?;
    let conn = db::open(&config.db)?;
    audit(
        &conn,
        &user.id,
        "snapshot.verified",
        &row.label,
        json!({"snapshot_id":id,"scope":row.scope,"status":result["status"]}),
    )?;
    Ok(json!({"id":id,"scope":row.scope,"label":row.label,"integrity":result}))
}

pub fn restore_path(config: &Config, user: &SessionUser, id: &str, path: &str) -> Result<Value> {
    if !valid_manifest_key(path) {
        bail!("invalid-snapshot-path")
    }
    let row = owned(config, user, id)?;
    let live = snapshot_scope_root(config, user, &row.scope)?;
    let _restore_guard = acquire_restore_scope(config, user, &row.scope, id)?;
    let snapshot_root = root(config)?.join(&row.storage);
    let integrity = verify_snapshot_tree(&snapshot_root)?;
    if integrity["status"] == "corrupt" {
        bail!("snapshot-integrity-failed")
    }
    let manifest = read_manifest(&snapshot_root).context("snapshot-manifest-invalid")?;
    let source = paths::safe_path(&snapshot_root, path)?;
    let source_meta = fs::symlink_metadata(&source).map_err(|_| anyhow::anyhow!("snapshot-path-not-found"))?;
    if source_meta.file_type().is_symlink() || (!source_meta.is_file() && !source_meta.is_dir()) {
        bail!("snapshot-path-not-found")
    }
    let target = paths::safe_path(&live, path)?;
    let parent = target.parent().context("invalid-snapshot-path")?;
    fs::create_dir_all(parent)?;
    let target_meta = fs::symlink_metadata(&target).ok();
    if target_meta.as_ref().is_some_and(|meta| meta.file_type().is_symlink()) {
        bail!("snapshot-target-unsafe")
    }
    let mut rollback_version = None;
    let mut rollback_snapshot = None;
    if let Some(meta) = target_meta.as_ref() {
        if meta.is_file() {
            rollback_version = Some(mutations::capture_version(config, user, &row.scope, &live, &target)?);
        } else if meta.is_dir() {
            let rollback = create(
                config,
                user,
                &row.scope,
                &format!("before path restore {}", chrono::Local::now().format("%Y-%m-%d %H:%M")),
            )?;
            rollback_snapshot = rollback.get("id").and_then(Value::as_str).map(ToOwned::to_owned);
        } else {
            bail!("snapshot-target-unsafe")
        }
    }
    let before_fingerprint = if target_meta.is_some() { Some(path_fingerprint(&target)?) } else { None };
    let transaction = uuid::Uuid::new_v4().to_string();
    let staged_name = format!(".path-restore-{transaction}");
    let staged = root(config)?.join(&staged_name);
    let (files_n, bytes) = if source_meta.is_file() {
        let signature = manifest.files.get(path).context("snapshot-path-not-found")?;
        copy_snapshot_file(&source, &staged, signature)?;
        (1, signature.size)
    } else {
        let (files_n, bytes, _, staged_manifest) = clone_tree(&source, &staged, max_files()?, None)?;
        fs::set_permissions(&staged, fs::Permissions::from_mode(source_meta.mode() & 0o7777))?;
        let staged_check = verify_tree_with_manifest(&staged, &staged_manifest)?;
        if staged_check["status"] != "ok" {
            let _ = fs::remove_dir_all(&staged);
            bail!("snapshot-staging-integrity-failed")
        };
        (files_n, bytes)
    };
    let journal = SnapshotPathRestoreJournal {
        version: SNAPSHOT_PATH_RESTORE_JOURNAL_VERSION,
        id: transaction.clone(),
        owner_id: user.id.clone(),
        scope: row.scope.clone(),
        snapshot_id: id.to_owned(),
        path: path.to_owned(),
        staged: staged_name,
        had_target: target_meta.is_some(),
        before_fingerprint,
        rollback_version_id: rollback_version.clone(),
        rollback_snapshot_id: rollback_snapshot.clone(),
        created: auth::now(),
    };
    if let Err(error) = write_path_restore_journal(config, &journal) {
        let _ = remove_path(&staged);
        return Err(error);
    }
    let applied = apply_path_restore_journal(config, &journal)?;
    let conn = db::open(&config.db)?;
    audit(
        &conn,
        &user.id,
        "snapshot.path_restored",
        path,
        json!({"snapshot_id":id,"scope":row.scope,"transaction_id":transaction,"rollback_version_id":rollback_version,"rollback_snapshot_id":rollback_snapshot}),
    )?;
    Ok(
        json!({"id":id,"path":path,"restored":true,"files":files_n,"bytes":bytes,"transaction_id":transaction,"rollback_version_id":rollback_version,"rollback_snapshot_id":rollback_snapshot,"integrity":applied["integrity"]}),
    )
}

pub fn restore(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    let row = owned(config, user, id)?;
    let _live = snapshot_scope_root(config, user, &row.scope)?;
    let _restore_guard = acquire_restore_scope(config, user, &row.scope, id)?;
    let snapshot_root = root(config)?;
    let source = snapshot_root.join(&row.storage);
    if !source.is_dir() || source.symlink_metadata()?.file_type().is_symlink() {
        bail!("snapshot-not-found")
    }
    let integrity = verify_snapshot_tree(&source)?;
    if integrity["status"] == "corrupt" {
        bail!("snapshot-integrity-failed")
    }
    let rollback =
        create(config, user, &row.scope, &format!("before restore {}", chrono::Local::now().format("%Y-%m-%d %H:%M")))?;
    let rollback_id = rollback["id"].as_str().context("snapshot-rollback-invalid")?.to_owned();
    let transaction = uuid::Uuid::new_v4().to_string();
    let staged_name = format!(".restore-stage-{transaction}");
    let old_name = format!(".restore-old-{transaction}");
    let staged = snapshot_root.join(&staged_name);
    let old = snapshot_root.join(&old_name);
    let source_sidecar = has_sidecar_manifest(&source);
    let cloned = clone_tree(&source, &staged, max_files()?, None);
    let (mut files_n, mut bytes, mut staged_manifest) = match cloned {
        Ok((files_n, bytes, _, manifest)) => (files_n, bytes, manifest),
        Err(error) => {
            let _ = fs::remove_dir_all(&staged);
            return Err(error);
        }
    };
    if !source_sidecar {
        if let Some(signature) = staged_manifest.files.remove(SNAPSHOT_MANIFEST) {
            let _ = fs::remove_file(staged.join(SNAPSHOT_MANIFEST));
            files_n = files_n.saturating_sub(1);
            bytes = bytes.saturating_sub(signature.size);
        }
    }
    let staged_check = verify_tree_with_manifest(&staged, &staged_manifest)?;
    if staged_check["status"] != "ok" {
        let _ = fs::remove_dir_all(&staged);
        bail!("snapshot-staging-integrity-failed")
    }
    fs::create_dir(&old)?;
    fs::set_permissions(&old, fs::Permissions::from_mode(0o700))?;
    let desired = visible_top_names(&staged)?;
    let journal = SnapshotRestoreJournal {
        version: SNAPSHOT_RESTORE_JOURNAL_VERSION,
        id: transaction.clone(),
        owner_id: user.id.clone(),
        scope: row.scope.clone(),
        snapshot_id: id.to_owned(),
        staged: staged_name,
        old: old_name,
        rollback_id: rollback_id.clone(),
        desired,
        created: auth::now(),
    };
    if let Err(error) = write_restore_journal(config, &journal) {
        let _ = fs::remove_dir_all(&old);
        let _ = fs::remove_dir_all(&staged);
        return Err(error);
    }
    let applied = apply_restore_journal(config, &journal)?;
    let conn = db::open(&config.db)?;
    audit(
        &conn,
        &user.id,
        "snapshot.restored",
        &row.label,
        json!({"snapshot_id":id,"scope":row.scope,"rollback_id":rollback_id,"transaction_id":transaction,"integrity":integrity["status"]}),
    )?;
    Ok(
        json!({"id":id,"restored":true,"files":files_n,"bytes":bytes,"rollback_id":rollback_id,"transaction_id":transaction,"integrity":applied["integrity"]}),
    )
}
/// Seconds-since-epoch until which the snapshot cannot be deleted or pruned; 0 when unlocked.
fn locked_until(config: &Config, id: &str) -> Result<i64> {
    let conn = db::open_readonly(&config.db)?;
    Ok(conn
        .query_row("SELECT locked_until FROM snapshots WHERE id=?", params![id], |r| r.get(0))
        .optional()?
        .unwrap_or(0))
}
pub const MAX_LOCK_DAYS: i64 = 365;
/// Locks are extend-only: neither the owner nor an administrator can shorten or lift one,
/// so a stolen session cannot remove the recovery point before ransomware damage is noticed.
pub fn lock(config: &Config, user: &SessionUser, id: &str, days: i64) -> Result<Value> {
    if !(1..=MAX_LOCK_DAYS).contains(&days) {
        bail!("invalid-snapshot-lock")
    }
    let row = owned(config, user, id)?;
    let now = auth::now();
    let until = now + days * 86_400;
    let conn = db::open(&config.db)?;
    if conn.execute(
        "UPDATE snapshots SET locked_until=?,updated=? WHERE id=? AND owner_id=? AND locked_until<=?",
        params![until, now, id, user.id, until],
    )? != 1
    {
        bail!("snapshot-lock-shorten")
    }
    audit(&conn, &user.id, "snapshot.locked", &row.label, json!({"snapshot_id":id,"locked_until":until}))?;
    Ok(json!({"v":1,"id":id,"locked_until":until}))
}
pub fn delete(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    let row = owned(config, user, id)?;
    if locked_until(config, id)? > auth::now() {
        bail!("snapshot-locked")
    }
    if snapshot_restore_active(config, id)? {
        bail!("snapshot-restore-in-progress")
    }
    remove_storage(config, &row.storage)?;
    let conn = db::open(&config.db)?;
    conn.execute("DELETE FROM snapshots WHERE id=? AND owner_id=?", params![id, user.id])?;
    audit(&conn, &user.id, "snapshot.deleted", &row.label, json!({"snapshot_id":id}))?;
    Ok(json!({"v":1,"deleted":true}))
}

fn schedule_limits() -> Result<(i64, i64)> {
    Ok((
        snapshot_setting("NAS_SNAPSHOT_MIN_INTERVAL", 3600, 3600, 2_592_000, "invalid-snapshot-min-interval")?,
        snapshot_setting("NAS_SNAPSHOT_SCHEDULE_MAX", 10, 1, 10_000, "invalid-snapshot-schedule-limit")?,
    ))
}
pub fn upsert_schedule(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    interval: i64,
    keep: i64,
    enabled: bool,
    lock_days: i64,
) -> Result<Value> {
    let (min, max_s) = schedule_limits()?;
    if interval < min || interval > 2592000 {
        bail!("invalid-snapshot-interval")
    };
    if keep < 1 || keep > max_snapshots()? {
        bail!("invalid-snapshot-keep")
    };
    if !(0..=MAX_LOCK_DAYS).contains(&lock_days) {
        bail!("invalid-snapshot-lock")
    };
    if (lock_days * 86_400 + interval - 1) / interval > keep {
        bail!("snapshot-lock-exceeds-keep")
    };
    snapshot_scope_root(config, user, scope)?;
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let existing: Option<String> = tx
        .query_row("SELECT id FROM snapshot_schedules WHERE owner_id=? AND scope=?", params![user.id, scope], |r| {
            r.get(0)
        })
        .optional()?;
    if existing.is_none()
        && tx.query_row("SELECT count(*) FROM snapshot_schedules WHERE owner_id=?", params![user.id], |r| {
            r.get::<_, i64>(0)
        })? >= max_s
    {
        bail!("snapshot-schedule-limit")
    };
    let id = existing.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    if tx.execute(
        "UPDATE snapshot_schedules SET interval_seconds=?,keep_count=?,enabled=?,next_run=?,lock_days=? WHERE id=?",
        params![interval, keep, enabled as i64, now + interval, lock_days, id],
    )? == 0
    {
        tx.execute("INSERT INTO snapshot_schedules(id,owner_id,scope,interval_seconds,keep_count,enabled,next_run,created,lock_days) VALUES(?,?,?,?,?,?,?,?,?)",params![id,user.id,scope,interval,keep,enabled as i64,now+interval,now,lock_days])?;
    }
    audit(
        &tx,
        &user.id,
        "snapshot.schedule.saved",
        scope,
        json!({"schedule_id":id,"interval":interval,"keep":keep,"enabled":enabled,"lock_days":lock_days}),
    )?;
    tx.commit()?;
    Ok(
        json!({"id":id,"scope":scope,"interval_seconds":interval,"keep_count":keep,"enabled":enabled,"next_run":now+interval,"lock_days":lock_days}),
    )
}
pub fn schedules(config: &Config, user: &SessionUser) -> Result<Vec<Value>> {
    let conn = db::open_readonly(&config.db)?;
    let mut s=conn.prepare("SELECT id,scope,interval_seconds,keep_count,enabled,last_run,last_state,next_run,lock_days FROM snapshot_schedules WHERE owner_id=? ORDER BY created")?;
    Ok(s.query_map(params![user.id],|r|Ok(json!({"id":r.get::<_,String>(0)?,"scope":r.get::<_,String>(1)?,"interval_seconds":r.get::<_,i64>(2)?,"keep_count":r.get::<_,i64>(3)?,"enabled":r.get::<_,i64>(4)?!=0,"last_run":r.get::<_,Option<i64>>(5)?,"last_state":r.get::<_,Option<String>>(6)?,"next_run":r.get::<_,i64>(7)?,"lock_days":r.get::<_,i64>(8)?})))?.filter_map(Result::ok).collect())
}
pub fn delete_schedule(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let scope: Option<String> = tx
        .query_row("SELECT scope FROM snapshot_schedules WHERE id=? AND owner_id=?", params![id, user.id], |r| r.get(0))
        .optional()?;
    let Some(scope) = scope else { bail!("snapshot-schedule-not-found") };
    tx.execute("DELETE FROM snapshot_schedules WHERE id=?", params![id])?;
    audit(&tx, &user.id, "snapshot.schedule.deleted", &scope, json!({"schedule_id":id}))?;
    tx.commit()?;
    Ok(json!({"v":1,"id":id,"deleted":true}))
}
#[derive(Clone)]
pub struct DueSnapshot {
    pub id: String,
    pub owner: String,
    pub scope: String,
    pub interval: i64,
    pub keep: i64,
    pub lock_days: i64,
}
pub fn due_schedules(config: &Config, now: i64) -> Result<Vec<DueSnapshot>> {
    let conn = db::open_readonly(&config.db)?;
    let mut s=conn.prepare("SELECT id,owner_id,scope,interval_seconds,keep_count,lock_days FROM snapshot_schedules WHERE enabled=1 AND next_run<=? ORDER BY next_run,id")?;
    Ok(s.query_map(params![now], |r| {
        Ok(DueSnapshot {
            id: r.get(0)?,
            owner: r.get(1)?,
            scope: r.get(2)?,
            interval: r.get(3)?,
            keep: r.get(4)?,
            lock_days: r.get(5)?,
        })
    })?
    .filter_map(Result::ok)
    .collect())
}
#[derive(Clone, Debug)]
struct AutoSnapshot {
    id: String,
    storage: String,
    created: i64,
}
fn tiered_retention_indices(rows: &[AutoSnapshot], keep: usize) -> HashSet<usize> {
    let budget = keep.min(rows.len());
    let mut selected = HashSet::new();
    for index in 0..budget.min(8) {
        selected.insert(index);
    }
    let mut day_buckets = selected.iter().map(|index| rows[*index].created.div_euclid(86_400)).collect::<HashSet<_>>();
    for (index, row) in rows.iter().enumerate() {
        if selected.len() >= budget || day_buckets.len() >= 7 {
            break;
        }
        let bucket = row.created.div_euclid(86_400);
        if day_buckets.insert(bucket) {
            selected.insert(index);
        }
    }
    let mut week_buckets =
        selected.iter().map(|index| rows[*index].created.div_euclid(604_800)).collect::<HashSet<_>>();
    for (index, row) in rows.iter().enumerate() {
        if selected.len() >= budget {
            break;
        }
        let bucket = row.created.div_euclid(604_800);
        if week_buckets.insert(bucket) {
            selected.insert(index);
        }
    }
    for index in 0..rows.len() {
        if selected.len() >= budget {
            break;
        }
        selected.insert(index);
    }
    selected
}
fn prune_auto(config: &Config, owner: &str, scope: &str, keep: i64) -> Result<usize> {
    let conn = db::open(&config.db)?;
    let mut statement=conn.prepare("SELECT id,storage,created FROM snapshots WHERE owner_id=? AND scope=? AND label LIKE 'auto %' AND state='ready' ORDER BY created DESC,id DESC")?;
    let rows = statement
        .query_map(params![owner, scope], |r| {
            Ok(AutoSnapshot { id: r.get(0)?, storage: r.get(1)?, created: r.get(2)? })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    drop(conn);
    let selected = tiered_retention_indices(&rows, keep.max(1) as usize);
    let stale = rows
        .into_iter()
        .enumerate()
        .filter(|(index, _)| !selected.contains(index))
        .map(|(_, row)| row)
        .collect::<Vec<_>>();
    let locked = {
        let conn = db::open_readonly(&config.db)?;
        let mut statement = conn.prepare("SELECT id FROM snapshots WHERE owner_id=? AND scope=? AND locked_until>?")?;
        let ids = statement
            .query_map(params![owner, scope, auth::now()], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        ids
    };
    let mut removed = 0usize;
    for row in &stale {
        if locked.contains(&row.id) {
            continue;
        }
        if remove_storage(config, &row.storage).is_err() {
            continue;
        }
        let conn = db::open(&config.db)?;
        conn.execute("DELETE FROM snapshots WHERE id=? AND locked_until<=?", params![row.id, auth::now()])?;
        removed += 1;
    }
    Ok(removed)
}
pub(crate) fn load_user(config: &Config, id: &str) -> Result<SessionUser> {
    let conn = db::open_readonly(&config.db)?;
    load_user_in(&conn, id)
}
fn load_user_in(conn: &Connection, id: &str) -> Result<SessionUser> {
    conn.query_row("SELECT id,username,role,state,quota_bytes,must_change_password,session_epoch,guest,created,password_changed,privacy_mode,display_name,email,timezone,locale FROM users WHERE id=?",params![id],|r|Ok(SessionUser{id:r.get(0)?,username:r.get(1)?,role:r.get(2)?,state:r.get(3)?,quota_bytes:r.get(4)?,must_change_password:r.get::<_,i64>(5)?!=0,session_epoch:r.get(6)?,guest:r.get::<_,i64>(7)?!=0,created:r.get(8)?,password_changed:r.get(9)?,privacy_mode:r.get::<_,i64>(10)?!=0,display_name:r.get(11)?,email:r.get(12)?,timezone:r.get(13)?,locale:r.get(14)?,csrf:String::new(),sid:String::new(),restricted:false,device_id:String::new()})).map_err(Into::into)
}
pub fn run_schedule(config: &Config, s: &DueSnapshot, now: i64) -> Result<Value> {
    let user = load_user(config, &s.owner)?;
    let mut state = "succeeded";
    let mut snapshot = None;
    if user.state != "active" {
        state = "skipped"
    } else {
        let label = format!("auto {}", chrono::Local::now().format("%Y-%m-%d %H:%M"));
        match create(config, &user, &s.scope, &label) {
            Ok(v) => {
                snapshot = v.get("id").and_then(Value::as_str).map(ToOwned::to_owned);
                let _ = prune_auto(config, &s.owner, &s.scope, s.keep);
            }
            Err(_) => {
                let _ = prune_auto(config, &s.owner, &s.scope, (s.keep - 1).max(1));
                match create(config, &user, &s.scope, &label) {
                    Ok(v) => snapshot = v.get("id").and_then(Value::as_str).map(ToOwned::to_owned),
                    Err(_) => state = "failed",
                }
            }
        }
    }
    let conn = db::open(&config.db)?;
    if s.lock_days > 0 {
        if let Some(id) = &snapshot {
            conn.execute(
                "UPDATE snapshots SET locked_until=max(locked_until,?) WHERE id=?",
                params![now + s.lock_days * 86_400, id],
            )?;
        }
    }
    conn.execute(
        "UPDATE snapshot_schedules SET last_run=?,last_state=?,next_run=? WHERE id=?",
        params![now, state, now + s.interval, s.id],
    )?;
    Ok(json!({"id":s.id,"state":state,"snapshot_id":snapshot}))
}
pub fn run_due(config: &Config, now: i64) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for s in due_schedules(config, now)? {
        if let Ok(v) = run_schedule(config, &s, now) {
            out.push(v)
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_snapshot_reuses_unchanged_files_and_restore_copies_them() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let first = temporary.path().join("first");
        let second = temporary.path().join("second");
        let restored = temporary.path().join("restored");
        fs::create_dir_all(&source).expect("source directory");
        fs::write(source.join("unchanged.txt"), b"same").expect("unchanged file");
        fs::write(source.join("changed.txt"), b"old").expect("changed file");

        let (first_files, _, first_reused, first_manifest) =
            clone_tree(&source, &first, 10, None).expect("first snapshot");
        assert_eq!(first_files, 2);
        assert_eq!(first_reused, 0);
        write_manifest(&first, &first_manifest).expect("first manifest");

        let replacement = source.join(".changed.tmp");
        fs::write(&replacement, b"new content").expect("replacement");
        fs::rename(&replacement, source.join("changed.txt")).expect("atomic replacement");

        let (second_files, _, second_reused, second_manifest) =
            clone_tree(&source, &second, 10, Some(&first)).expect("incremental snapshot");
        assert_eq!(second_files, 2);
        assert_eq!(second_reused, 1);
        write_manifest(&second, &second_manifest).expect("second manifest");
        assert_eq!(fs::read(second.join("unchanged.txt")).expect("unchanged content"), b"same");
        assert_eq!(fs::read(second.join("changed.txt")).expect("changed content"), b"new content");
        assert_eq!(
            fs::metadata(first.join("unchanged.txt")).expect("first inode").ino(),
            fs::metadata(second.join("unchanged.txt")).expect("second inode").ino()
        );
        assert_ne!(
            fs::metadata(first.join("changed.txt")).expect("old inode").ino(),
            fs::metadata(second.join("changed.txt")).expect("new inode").ino()
        );

        let (restored_files, _, restored_reused, _) =
            clone_tree(&second, &restored, 10, None).expect("restore staging");
        assert_eq!(restored_files, 2);
        assert_eq!(restored_reused, 0);
        assert_ne!(
            fs::metadata(second.join("unchanged.txt")).expect("snapshot inode").ino(),
            fs::metadata(restored.join("unchanged.txt")).expect("restored inode").ino()
        );
        assert_eq!(verify_snapshot_tree(&second).expect("verify second")["status"], "ok");
    }

    #[test]
    fn snapshot_controller_sigkill_child_helper() {
        let Some(base) = std::env::var_os("SHNAS_SNAPSHOT_SIGKILL_CHILD_ROOT") else { return };
        let base = PathBuf::from(base);
        let snapshots_root = base.join("snapshots");
        let source = base.join("source");
        let db_path = base.join("catalog.db");
        let id = "process-kill";
        let _guard = acquire_creation_lock(&snapshots_root, id).expect("child creation lock");
        let conn = Connection::open(&db_path).expect("child catalog");
        conn.execute_batch("CREATE TABLE IF NOT EXISTS snapshots(id TEXT PRIMARY KEY,storage TEXT NOT NULL,state TEXT NOT NULL,files INTEGER NOT NULL DEFAULT 0,bytes INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL,updated INTEGER NOT NULL);").unwrap();
        conn.execute(
            "INSERT INTO snapshots(id,storage,state,created,updated) VALUES(?1,?1,'creating',1,1)",
            params![id],
        )
        .unwrap();
        let storage = snapshots_root.join(id);
        let (files, bytes, _, manifest) = clone_tree(&source, &storage, 100, None).expect("child clone");
        write_manifest(&storage, &manifest).expect("child manifest");
        assert_eq!(files, 1);
        assert!(bytes > 0);
        fs::write(base.join("snapshot-ready"), b"filesystem-complete-db-still-creating").unwrap();
        fs::File::open(&base).unwrap().sync_all().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(30));
        conn.execute(
            "UPDATE snapshots SET state='ready',files=?,bytes=?,updated=2 WHERE id=? AND state='creating'",
            params![files as i64, bytes as i64, id],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn controller_sigkill_after_snapshot_manifest_is_reconciled_to_ready() {
        use std::os::unix::process::ExitStatusExt;
        let temporary = tempfile::tempdir().unwrap();
        let base = temporary.path();
        let snapshots_root = base.join("snapshots");
        let source = base.join("source");
        fs::create_dir(&snapshots_root).unwrap();
        fs::create_dir(&source).unwrap();
        fs::write(source.join("payload.txt"), b"snapshot-controller-sigkill").unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("snapshots::tests::snapshot_controller_sigkill_child_helper")
            .arg("--nocapture")
            .env("SHNAS_SNAPSHOT_SIGKILL_CHILD_ROOT", base)
            .spawn()
            .expect("spawn snapshot child");
        let ready = base.join("snapshot-ready");
        for _ in 0..500 {
            if ready.is_file() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        if !ready.is_file() {
            let _ = child.kill();
            let _ = child.wait();
            panic!("snapshot child never reached post-manifest crash point")
        }
        let db_path = base.join("catalog.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            let state: String =
                conn.query_row("SELECT state FROM snapshots WHERE id='process-kill'", [], |r| r.get(0)).unwrap();
            assert_eq!(state, "creating");
        }
        assert!(
            creation_lock_active(&snapshots_root, "process-kill").unwrap(),
            "child must still own creation lock before kill"
        );
        assert_eq!(verify_snapshot_tree(&snapshots_root.join("process-kill")).unwrap()["status"], "ok");
        child.kill().expect("SIGKILL snapshot child");
        let status = child.wait().expect("wait snapshot child");
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        assert!(
            !creation_lock_active(&snapshots_root, "process-kill").unwrap(),
            "kernel must release creation lock on process death"
        );
        let conn = Connection::open(&db_path).unwrap();
        let repaired = reconcile_catalog(&conn, &snapshots_root).expect("startup reconcile after controller kill");
        let row: (String, i64, i64) = conn
            .query_row("SELECT state,files,bytes FROM snapshots WHERE id='process-kill'", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(row.0, "ready");
        assert_eq!(row.1, 1);
        assert_eq!(row.2, b"snapshot-controller-sigkill".len() as i64);
        assert!(repaired["recovered"].as_array().unwrap().iter().any(|v| v == "process-kill"));
        assert_eq!(verify_snapshot_tree(&snapshots_root.join("process-kill")).unwrap()["status"], "ok");
    }

    #[test]
    fn catalog_reconcile_recovers_complete_creation_and_quarantines_missing_storage() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let snapshots_root = temporary.path().join("snapshots");
        fs::create_dir(&snapshots_root).expect("snapshot root");
        let conn = Connection::open_in_memory().expect("sqlite");
        conn.execute_batch("CREATE TABLE snapshots(id TEXT PRIMARY KEY,storage TEXT NOT NULL,state TEXT NOT NULL,files INTEGER NOT NULL DEFAULT 0,bytes INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL,updated INTEGER NOT NULL);").expect("schema");
        let source = temporary.path().join("source");
        fs::create_dir(&source).expect("source");
        fs::write(source.join("file.txt"), b"catalog recovery").expect("file");
        let storage = snapshots_root.join("recover-me");
        let (_, _, _, manifest) = clone_tree(&source, &storage, 10, None).expect("snapshot");
        write_manifest(&storage, &manifest).expect("manifest");
        conn.execute(
            "INSERT INTO snapshots(id,storage,state,created,updated) VALUES('recover-me','recover-me','creating',1,1)",
            [],
        )
        .expect("creating row");
        fs::create_dir(snapshots_root.join("broken-creation")).expect("partial storage");
        conn.execute("INSERT INTO snapshots(id,storage,state,created,updated) VALUES('broken-creation','broken-creation','creating',2,2)",[]).expect("partial creating row");
        let first = reconcile_catalog(&conn, &snapshots_root).expect("reconcile complete creation");
        let row: (String, i64, i64) = conn
            .query_row("SELECT state,files,bytes FROM snapshots WHERE id='recover-me'", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .expect("recovered row");
        assert_eq!(row.0, "ready");
        assert_eq!(row.1, 1);
        assert_eq!(row.2, b"catalog recovery".len() as i64);
        assert_eq!(first["recovered"][0], "recover-me");
        assert!(first["failed"].as_array().unwrap().iter().any(|value| value == "broken-creation"));
        let broken_state: String = conn
            .query_row("SELECT state FROM snapshots WHERE id='broken-creation'", [], |r| r.get(0))
            .expect("broken row");
        assert_eq!(broken_state, "failed");
        assert!(!snapshots_root.join("broken-creation").exists());
        assert!(first["cleaned_storage"].as_array().unwrap().iter().any(|value| value == "broken-creation"));
        fs::rename(&storage, temporary.path().join("detached-storage")).expect("simulate missing storage");
        fs::create_dir(snapshots_root.join("orphan-storage")).expect("orphan storage");
        let second = reconcile_catalog(&conn, &snapshots_root).expect("reconcile missing storage");
        let state: String =
            conn.query_row("SELECT state FROM snapshots WHERE id='recover-me'", [], |r| r.get(0)).expect("failed row");
        assert_eq!(state, "failed");
        assert_eq!(second["missing"][0], "recover-me");
        assert_eq!(second["orphan_storage"][0], "orphan-storage");
        let sidecar = manifest_sidecar_path(&storage).expect("sidecar path");
        assert!(sidecar.exists());
        conn.execute("DELETE FROM snapshots WHERE id='recover-me'", []).expect("drop catalog row");
        let third = reconcile_catalog(&conn, &snapshots_root).expect("reconcile orphan manifest");
        assert_eq!(third["cleaned_manifests"], 1);
        assert!(!sidecar.exists());
    }

    #[test]
    fn reconcile_respects_active_creation_lock_and_cleans_abandoned_storage() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let snapshots_root = temporary.path().join("snapshots");
        fs::create_dir(&snapshots_root).expect("snapshot root");
        let conn = Connection::open_in_memory().expect("sqlite");
        conn.execute_batch("CREATE TABLE snapshots(id TEXT PRIMARY KEY,storage TEXT NOT NULL,state TEXT NOT NULL,files INTEGER NOT NULL DEFAULT 0,bytes INTEGER NOT NULL DEFAULT 0,created INTEGER NOT NULL,updated INTEGER NOT NULL);").expect("schema");
        let id = "active-create";
        let guard = acquire_creation_lock(&snapshots_root, id).expect("creation lock");
        fs::create_dir(snapshots_root.join(id)).expect("partial storage");
        conn.execute(
            "INSERT INTO snapshots(id,storage,state,created,updated) VALUES(?1,?1,'creating',1,1)",
            params![id],
        )
        .expect("creating row");
        let active = reconcile_catalog(&conn, &snapshots_root).expect("active reconcile");
        let state: String =
            conn.query_row("SELECT state FROM snapshots WHERE id=?", params![id], |r| r.get(0)).expect("active state");
        assert_eq!(state, "creating");
        assert!(snapshots_root.join(id).exists());
        assert_eq!(active["active_creating"][0], id);
        drop(guard);
        let abandoned = reconcile_catalog(&conn, &snapshots_root).expect("abandoned reconcile");
        let state: String =
            conn.query_row("SELECT state FROM snapshots WHERE id=?", params![id], |r| r.get(0)).expect("failed state");
        assert_eq!(state, "failed");
        assert!(!snapshots_root.join(id).exists());
        assert_eq!(abandoned["cleaned_storage"][0], id);
    }

    #[test]
    fn snapshot_clone_and_manifest_preserve_cross_process_ownership() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let snapshots_root = temporary.path().join("snapshots");
        let source = temporary.path().join("source");
        fs::create_dir(&snapshots_root).expect("snapshot root");
        fs::create_dir(&source).expect("source");
        fs::write(source.join("file.txt"), b"owned").expect("source file");
        if unsafe { libc::geteuid() } == 0 {
            set_owner(&snapshots_root, 2345, 2345).expect("snapshot root owner");
            set_owner(&source, 1234, 1234).expect("source owner");
            set_owner(&source.join("file.txt"), 1234, 1234).expect("source file owner");
        }
        let snapshot = snapshots_root.join("owned-snapshot");
        let (_, _, _, manifest) = clone_tree(&source, &snapshot, 10, None).expect("clone");
        write_manifest(&snapshot, &manifest).expect("manifest");
        let source_meta = fs::symlink_metadata(&source).expect("source metadata");
        let file_meta = fs::symlink_metadata(source.join("file.txt")).expect("source file metadata");
        let snapshot_meta = fs::symlink_metadata(&snapshot).expect("snapshot metadata");
        let cloned_meta = fs::symlink_metadata(snapshot.join("file.txt")).expect("cloned metadata");
        assert_eq!((snapshot_meta.uid(), snapshot_meta.gid()), (source_meta.uid(), source_meta.gid()));
        assert_eq!((cloned_meta.uid(), cloned_meta.gid()), (file_meta.uid(), file_meta.gid()));
        let parent_meta = fs::symlink_metadata(&snapshots_root).expect("snapshot root metadata");
        let manifests_meta =
            fs::symlink_metadata(snapshots_root.join(SNAPSHOT_MANIFEST_DIR)).expect("manifest dir metadata");
        let sidecar_meta =
            fs::symlink_metadata(manifest_sidecar_path(&snapshot).expect("sidecar path")).expect("sidecar metadata");
        assert_eq!((manifests_meta.uid(), manifests_meta.gid()), (parent_meta.uid(), parent_meta.gid()));
        assert_eq!((sidecar_meta.uid(), sidecar_meta.gid()), (parent_meta.uid(), parent_meta.gid()));
    }

    #[test]
    fn large_tree_snapshot_verifies_1200_files() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let snapshot = temporary.path().join("snapshot");
        fs::create_dir_all(&source).expect("source directory");
        for index in 0..1200u32 {
            let dir = source.join(format!("d{:02}", index % 24));
            fs::create_dir_all(&dir).expect("nested directory");
            fs::write(dir.join(format!("file-{index:04}.txt")), format!("snapshot-{index}")).expect("test file");
        }
        let (files, bytes, reused, manifest) = clone_tree(&source, &snapshot, 2_000, None).expect("large snapshot");
        assert_eq!(files, 1200);
        assert!(bytes > 0);
        assert_eq!(reused, 0);
        write_manifest(&snapshot, &manifest).expect("large manifest");
        let verified = verify_snapshot_tree(&snapshot).expect("verify large snapshot");
        assert_eq!(verified["status"], "ok");
        assert_eq!(verified["files"], 1200);
    }

    #[test]
    fn manifest_v2_detects_same_size_content_corruption() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let snapshot = temporary.path().join("snapshot");
        fs::create_dir_all(&source).expect("source directory");
        fs::write(source.join("file.txt"), b"same").expect("source file");
        let (_, _, _, manifest) = clone_tree(&source, &snapshot, 10, None).expect("snapshot");
        write_manifest(&snapshot, &manifest).expect("manifest");
        assert_eq!(verify_snapshot_tree(&snapshot).expect("initial verify")["status"], "ok");
        fs::write(snapshot.join("file.txt"), b"diff").expect("corrupt snapshot");
        let verified = verify_snapshot_tree(&snapshot).expect("corrupt verify");
        assert_eq!(verified["status"], "corrupt");
        assert_eq!(verified["corrupt"][0], "file.txt");
    }

    #[test]
    fn legacy_manifest_is_readable_but_marked_legacy() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let snapshot = temporary.path().join("snapshot");
        fs::create_dir_all(&snapshot).expect("snapshot directory");
        let file = snapshot.join("legacy.txt");
        fs::write(&file, b"legacy").expect("legacy file");
        let meta = fs::symlink_metadata(&file).expect("legacy metadata");
        let mut files = BTreeMap::new();
        files.insert("legacy.txt".to_owned(), file_signature(&meta, None));
        let legacy = SnapshotManifest {
            version: SNAPSHOT_MANIFEST_LEGACY_VERSION,
            files,
            directories: BTreeMap::new(),
            directories_complete: false,
            shared_owners: BTreeMap::new(),
            shared_owners_complete: false,
        };
        fs::write(snapshot.join(SNAPSHOT_MANIFEST), serde_json::to_vec(&legacy).expect("legacy json"))
            .expect("legacy manifest");
        assert!(!has_sidecar_manifest(&snapshot));
        let verified = verify_snapshot_tree(&snapshot).expect("legacy verify");
        assert_eq!(verified["status"], "legacy");
        assert_eq!(verified["legacy_hashes"], 1);
    }

    #[test]
    fn manifest_v2_tracks_empty_directories_and_mode_corruption() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let snapshot = temporary.path().join("snapshot");
        let empty = source.join("nested/empty");
        fs::create_dir_all(&empty).expect("empty directory");
        fs::set_permissions(&empty, fs::Permissions::from_mode(0o750)).expect("directory mode");
        let (_, _, _, manifest) = clone_tree(&source, &snapshot, 10, None).expect("snapshot");
        assert!(manifest.directories_complete);
        assert_eq!(manifest.directories.get("nested/empty"), Some(&0o750));
        write_manifest(&snapshot, &manifest).expect("manifest");
        assert_eq!(verify_snapshot_tree(&snapshot).expect("verify directory")["status"], "ok");
        fs::set_permissions(snapshot.join("nested/empty"), fs::Permissions::from_mode(0o700))
            .expect("corrupt directory mode");
        let verified = verify_snapshot_tree(&snapshot).expect("verify corrupt directory");
        assert_eq!(verified["status"], "corrupt");
        assert_eq!(verified["corrupt_directories"][0], "nested/empty");
    }

    #[test]
    fn shared_owner_restore_is_exact_and_scoped() {
        let mut conn = Connection::open_in_memory().expect("sqlite");
        conn.execute_batch("CREATE TABLE users(id TEXT PRIMARY KEY);CREATE TABLE shared_path_owners(path TEXT PRIMARY KEY,owner_id TEXT NOT NULL,created INTEGER NOT NULL);").expect("schema");
        for id in ["actor", "alice"] {
            conn.execute("INSERT INTO users(id) VALUES(?)", params![id]).expect("user");
        }
        for (path, owner) in [
            ("folder/a.txt", "actor"),
            ("folder/empty", "actor"),
            ("folder/stale.txt", "alice"),
            ("outside.txt", "alice"),
            ("root.txt", "actor"),
        ] {
            conn.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,1)", params![path, owner])
                .expect("owner row");
        }
        let mut files = BTreeMap::new();
        files.insert("folder/a.txt".to_owned(), SnapshotFile::default());
        files.insert("root.txt".to_owned(), SnapshotFile::default());
        let mut directories = BTreeMap::new();
        directories.insert("folder".to_owned(), 0o770);
        directories.insert("folder/empty".to_owned(), 0o770);
        let mut shared_owners = BTreeMap::new();
        shared_owners.insert("folder".to_owned(), "alice".to_owned());
        shared_owners.insert("folder/a.txt".to_owned(), "deleted-user".to_owned());
        let manifest = SnapshotManifest {
            version: SNAPSHOT_MANIFEST_VERSION,
            files,
            directories,
            directories_complete: true,
            shared_owners,
            shared_owners_complete: true,
        };
        reconcile_shared_owners(&mut conn, "actor", &manifest, Some("folder")).expect("restore owners");
        let rows = {
            let mut statement =
                conn.prepare("SELECT path,owner_id FROM shared_path_owners ORDER BY path").expect("query");
            statement
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .expect("rows")
                .collect::<rusqlite::Result<Vec<_>>>()
                .expect("collect")
        };
        assert!(rows.contains(&("folder".to_owned(), "alice".to_owned())));
        assert!(rows.contains(&("folder/a.txt".to_owned(), "actor".to_owned())));
        assert!(!rows.iter().any(|(path, _)| path == "folder/empty" || path == "folder/stale.txt"));
        assert!(rows.contains(&("outside.txt".to_owned(), "alice".to_owned())));
        assert!(rows.contains(&("root.txt".to_owned(), "actor".to_owned())));
    }

    #[test]
    fn rename_exchange_swaps_existing_files_and_directories() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let left = temporary.path().join("left");
        let right = temporary.path().join("right");
        fs::create_dir(&left).expect("left directory");
        fs::create_dir(&right).expect("right directory");
        fs::write(left.join("left.txt"), b"left").expect("left file");
        fs::write(right.join("right.txt"), b"right").expect("right file");
        rename_exchange(&left, &right).expect("directory exchange");
        assert_eq!(fs::read(right.join("left.txt")).expect("left moved"), b"left");
        assert_eq!(fs::read(left.join("right.txt")).expect("right moved"), b"right");
    }

    #[test]
    fn snapshot_includes_user_dotfiles_but_excludes_internal_scope_state() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let snapshot = temporary.path().join("snapshot");
        fs::create_dir_all(source.join(".config")).expect("dot directory");
        fs::create_dir_all(source.join(".uploads")).expect("internal directory");
        fs::create_dir_all(source.join("folder/.uploads")).expect("nested user directory");
        fs::write(source.join(".env"), b"USER_SETTING=1").expect("dotfile");
        fs::write(source.join(".shnas-snapshot.json"), b"user-owned name").expect("manifest-name user file");
        fs::write(source.join(".config/settings"), b"settings").expect("nested dotfile");
        fs::write(source.join(".uploads/upload.part"), b"internal").expect("internal file");
        fs::write(source.join("folder/.uploads/user.txt"), b"user data").expect("nested user file");
        let (files, _, _, manifest) = clone_scope_tree(&source, &snapshot, 10, None).expect("snapshot");
        assert_eq!(files, 4);
        assert!(manifest.files.contains_key(".env"));
        assert!(manifest.files.contains_key(".shnas-snapshot.json"));
        assert!(manifest.files.contains_key(".config/settings"));
        assert!(manifest.files.contains_key("folder/.uploads/user.txt"));
        assert!(!manifest.files.keys().any(|path| path.starts_with(".uploads/")));
        assert!(manifest.directories.contains_key(".config"));
        assert!(manifest.directories.contains_key("folder/.uploads"));
        assert!(!manifest.directories.contains_key(".uploads"));
        write_manifest(&snapshot, &manifest).expect("manifest");
        assert_eq!(verify_snapshot_tree(&snapshot).expect("verify")["status"], "ok");
    }

    #[test]
    fn snapshot_creation_rejects_visible_symlinks() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let snapshot = temporary.path().join("snapshot");
        fs::create_dir(&source).expect("source");
        fs::write(source.join("real.txt"), b"real").expect("real file");
        std::os::unix::fs::symlink("real.txt", source.join("link.txt")).expect("symlink");
        let error = clone_tree(&source, &snapshot, 10, None).expect_err("visible symlink must fail");
        assert_eq!(error.to_string(), "snapshot-unsafe-entry");
    }

    #[test]
    fn manifest_keys_allow_user_dotfiles_but_reject_internal_and_traversal_paths() {
        assert!(valid_manifest_key("folder/file.txt"));
        assert!(valid_manifest_key(".env"));
        assert!(valid_manifest_key("folder/.config/settings"));
        assert!(!valid_manifest_key(".uploads/file.part"));
        assert!(!valid_manifest_key(".trash/item"));
        assert!(!valid_manifest_key("../escape"));
        assert!(!valid_manifest_key("/absolute"));
    }

    #[test]
    fn path_restore_publish_is_idempotent_after_exchange_and_detects_conflict() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let snapshot = temporary.path().join("snapshot");
        let live = temporary.path().join("live");
        let staged = temporary.path().join("staged");
        fs::create_dir(&source).expect("source");
        fs::create_dir(&live).expect("live");
        fs::write(source.join("file.txt"), b"snapshot").expect("source file");
        let (_, _, _, manifest) = clone_tree(&source, &snapshot, 10, None).expect("snapshot");
        write_manifest(&snapshot, &manifest).expect("manifest");
        fs::write(live.join("file.txt"), b"before").expect("live file");
        let before = path_fingerprint(&live.join("file.txt")).expect("before fingerprint");
        copy_snapshot_file(&snapshot.join("file.txt"), &staged, manifest.files.get("file.txt").expect("signature"))
            .expect("stage file");
        rename_exchange(&staged, &live.join("file.txt")).expect("simulate published exchange");
        publish_path_restore(&snapshot, &live.join("file.txt"), &staged, "file.txt", &manifest, true, Some(&before))
            .expect("resume already published");
        assert_eq!(fs::read(live.join("file.txt")).expect("restored file"), b"snapshot");
        assert_eq!(fs::read(&staged).expect("displaced old file"), b"before");
        fs::remove_file(&staged).expect("clear displaced");
        fs::write(live.join("file.txt"), b"before").expect("reset before");
        let expected = path_fingerprint(&live.join("file.txt")).expect("expected fingerprint");
        copy_snapshot_file(&snapshot.join("file.txt"), &staged, manifest.files.get("file.txt").expect("signature"))
            .expect("restage file");
        fs::write(live.join("file.txt"), b"changed externally").expect("external change");
        let error = publish_path_restore(
            &snapshot,
            &live.join("file.txt"),
            &staged,
            "file.txt",
            &manifest,
            true,
            Some(&expected),
        )
        .expect_err("changed target must conflict");
        assert_eq!(error.to_string(), "snapshot-restore-conflict");
        assert_eq!(fs::read(live.join("file.txt")).expect("external change preserved"), b"changed externally");
    }

    #[test]
    fn subtree_clone_keeps_nested_internal_named_user_directories() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("source");
        let snapshot = temporary.path().join("snapshot");
        let staged = temporary.path().join("staged");
        fs::create_dir_all(source.join("folder/.uploads")).expect("nested user directory");
        fs::write(source.join("folder/.uploads/data.txt"), b"user data").expect("nested user data");
        let (_, _, _, manifest) = clone_scope_tree(&source, &snapshot, 10, None).expect("scope snapshot");
        write_manifest(&snapshot, &manifest).expect("manifest");
        let (files, _, _, submanifest) =
            clone_tree(&snapshot.join("folder"), &staged, 10, None).expect("subtree clone");
        assert_eq!(files, 1);
        assert!(submanifest.files.contains_key(".uploads/data.txt"));
        assert_eq!(fs::read(staged.join(".uploads/data.txt")).expect("staged user data"), b"user data");
    }

    #[test]
    fn visible_restore_resumes_after_live_was_moved_to_old() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let live = temporary.path().join("live");
        let staged = temporary.path().join("staged");
        let old = temporary.path().join("old");
        fs::create_dir(&live).expect("live");
        fs::create_dir(&staged).expect("staged");
        fs::create_dir(&old).expect("old");
        fs::write(live.join("same.txt"), b"old").expect("old file");
        fs::write(live.join("remove.txt"), b"remove").expect("remove file");
        fs::write(live.join(".env"), b"old env").expect("old dotfile");
        fs::create_dir(live.join(".uploads")).expect("private dir");
        fs::write(live.join(".uploads/state"), b"keep").expect("private state");
        fs::write(staged.join("same.txt"), b"new").expect("new file");
        fs::write(staged.join("added.txt"), b"added").expect("added file");
        fs::write(staged.join(".env"), b"new env").expect("new dotfile");
        mutations::rename_noreplace(&live.join("same.txt"), &old.join("same.txt"))
            .expect("simulate first half of transaction");
        apply_visible_restore(&live, &staged, &old, &[".env".into(), "added.txt".into(), "same.txt".into()])
            .expect("resume restore");
        assert_eq!(fs::read(live.join("same.txt")).expect("restored same"), b"new");
        assert_eq!(fs::read(live.join("added.txt")).expect("restored added"), b"added");
        assert_eq!(fs::read(live.join(".env")).expect("restored dotfile"), b"new env");
        assert!(!live.join("remove.txt").exists());
        assert_eq!(fs::read(old.join("remove.txt")).expect("old removed entry"), b"remove");
        assert_eq!(fs::read(old.join("same.txt")).expect("old replaced entry"), b"old");
        assert_eq!(fs::read(live.join(".uploads/state")).expect("private preserved"), b"keep");
    }

    #[test]
    fn backup_target_validation_rejects_cwd_dependent_local_paths() {
        assert!(!valid_target("relative-backup"));
        assert!(!valid_target("relative/path"));
        assert!(!valid_target("./relative"));
        assert!(!valid_target("/tmp/../backup"));
        assert!(valid_target("/mnt/backup"));
        assert!(valid_target("file:///mnt/backup"));
        assert!(valid_target("disk:///mnt/backup"));
        assert!(valid_target("https://backup.example.test/root"));
        assert!(!valid_target("https://"));
        assert!(!valid_target("ftp://backup.example.test/root"));
    }

    #[test]
    fn backup_schedule_settings_and_interval_fail_closed() {
        assert_eq!(parse_backup_setting(None, 3600, 3600, MAX_BACKUP_INTERVAL_SECONDS, "bad").unwrap(), 3600);
        assert_eq!(parse_backup_setting(Some("7200"), 3600, 3600, MAX_BACKUP_INTERVAL_SECONDS, "bad").unwrap(), 7200);
        for raw in ["", "abc", "3599", "31536001", "-1"] {
            assert_eq!(
                parse_backup_setting(Some(raw), 3600, 3600, MAX_BACKUP_INTERVAL_SECONDS, "bad")
                    .unwrap_err()
                    .to_string(),
                "bad"
            );
        }
        assert_eq!(parse_backup_setting(None, 20, 1, MAX_BACKUP_SCHEDULES, "bad").unwrap(), 20);
        for raw in ["0", "10001", "x"] {
            assert_eq!(
                parse_backup_setting(Some(raw), 20, 1, MAX_BACKUP_SCHEDULES, "bad").unwrap_err().to_string(),
                "bad"
            );
        }
    }

    #[test]
    fn snapshot_operational_setting_shapes_fail_closed() {
        assert_eq!(parse_backup_setting(None, 20, 1, MAX_SNAPSHOT_COUNT, "bad").unwrap(), 20);
        for raw in ["0", "10001", "bad"] {
            assert_eq!(
                parse_backup_setting(Some(raw), 20, 1, MAX_SNAPSHOT_COUNT, "bad").unwrap_err().to_string(),
                "bad"
            );
        }
        assert_eq!(parse_backup_setting(None, 200_000, 1, MAX_SNAPSHOT_FILES, "bad").unwrap(), 200_000);
        for raw in ["0", "10000001", "bad"] {
            assert_eq!(
                parse_backup_setting(Some(raw), 200_000, 1, MAX_SNAPSHOT_FILES, "bad").unwrap_err().to_string(),
                "bad"
            );
        }
        assert_eq!(parse_backup_setting(None, 3600, 3600, 2_592_000, "bad").unwrap(), 3600);
        for raw in ["3599", "2592001", "bad"] {
            assert_eq!(parse_backup_setting(Some(raw), 3600, 3600, 2_592_000, "bad").unwrap_err().to_string(), "bad");
        }
        assert_eq!(parse_backup_setting(None, 10, 1, 10_000, "bad").unwrap(), 10);
        for raw in ["0", "10001", "bad"] {
            assert_eq!(parse_backup_setting(Some(raw), 10, 1, 10_000, "bad").unwrap_err().to_string(), "bad");
        }
    }

    #[test]
    fn tiered_retention_keeps_recent_daily_and_weekly_points() {
        let now = 40 * 86_400i64;
        let rows = (0..30)
            .map(|index| AutoSnapshot {
                id: index.to_string(),
                storage: index.to_string(),
                created: now - (index as i64) * 43_200,
            })
            .collect::<Vec<_>>();
        let selected = tiered_retention_indices(&rows, 20);
        assert_eq!(selected.len(), 20);
        for index in 0..8 {
            assert!(selected.contains(&index), "recent index {index} should be kept");
        }
        let days = selected.iter().map(|index| rows[*index].created.div_euclid(86_400)).collect::<HashSet<_>>();
        assert!(days.len() >= 7);
        let weeks = selected.iter().map(|index| rows[*index].created.div_euclid(604_800)).collect::<HashSet<_>>();
        assert!(weeks.len() >= 3);
    }
}

fn valid_target(target: &str) -> bool {
    if target.len() > 1024 {
        return false;
    }
    if target.starts_with("rclone://") {
        return backup::BackupTarget::new(target).is_ok();
    }
    let re = Regex::new(r"^[A-Za-z0-9/][A-Za-z0-9 _./:-]{0,255}$").unwrap();
    if !re.is_match(target) {
        return false;
    }
    let clean_local = |path: &Path| {
        path.is_absolute()
            && !path
                .components()
                .any(|component| matches!(component, Component::CurDir | Component::ParentDir | Component::Prefix(_)))
    };
    match url::Url::parse(target) {
        Ok(url) if url.scheme() == "https" || (cfg!(test) && url.scheme() == "http") => {
            url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        }
        Ok(url) if matches!(url.scheme(), "file" | "disk") => {
            url.host_str().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && clean_local(Path::new(url.path()))
        }
        Ok(_) => false,
        Err(_) => clean_local(Path::new(target)),
    }
}
const MAX_BACKUP_INTERVAL_SECONDS: i64 = 365 * 24 * 60 * 60;
const MAX_BACKUP_SCHEDULES: i64 = 10_000;
fn parse_backup_setting(raw: Option<&str>, default: i64, min: i64, max: i64, error: &'static str) -> Result<i64> {
    let Some(raw) = raw else { return Ok(default) };
    if raw.is_empty() || raw.len() > 20 {
        bail!(error)
    }
    let value = raw.parse::<i64>().map_err(|_| anyhow::anyhow!(error))?;
    if !(min..=max).contains(&value) {
        bail!(error)
    }
    Ok(value)
}
fn backup_setting(name: &str, default: i64, min: i64, max: i64, error: &'static str) -> Result<i64> {
    match std::env::var(name) {
        Ok(value) => parse_backup_setting(Some(&value), default, min, max, error),
        Err(std::env::VarError::NotPresent) => parse_backup_setting(None, default, min, max, error),
        Err(_) => bail!(error),
    }
}
fn backup_min() -> Result<i64> {
    backup_setting("NAS_BACKUP_MIN_INTERVAL", 3600, 3600, MAX_BACKUP_INTERVAL_SECONDS, "invalid-backup-min-interval")
}
fn backup_max_schedules() -> Result<i64> {
    backup_setting("NAS_BACKUP_MAX_SCHEDULES", 20, 1, MAX_BACKUP_SCHEDULES, "invalid-backup-schedule-limit")
}
pub fn backup_scope_root(config: &Config, owner_id: &str, scope: &str) -> Result<PathBuf> {
    let conn = db::open_readonly(&config.db)?;
    backup_scope_root_in(config, &conn, owner_id, scope)
}
pub fn backup_scope_root_in(config: &Config, conn: &Connection, owner_id: &str, scope: &str) -> Result<PathBuf> {
    let root = if scope == "system" {
        config.root.clone()
    } else if scope == "vaults" {
        config.root.join(".vaults")
    } else if scope == "home" {
        let user = load_user_in(conn, owner_id)?;
        if !matches!(user.state.as_str(), "active" | "password_change_required") {
            bail!("backup-source-owner-unavailable")
        }
        crate::namespace_move::namespace_root_in(conn, config, &format!("home:{owner_id}"), false)?
    } else if scope == "shared" {
        crate::namespace_move::namespace_root_in(conn, config, scope, false)?
    } else if let Some(folder_id) = scope.strip_prefix("team:") {
        let storage: String = conn
            .query_row("SELECT storage FROM team_folders WHERE id=?", params![folder_id], |row| row.get(0))
            .optional()?
            .context("backup-team-scope-not-cataloged")?;
        let path = Path::new(&storage);
        let mut components = path.components();
        if !matches!(components.next(), Some(Component::Normal(_))) || components.next().is_some() {
            bail!("backup-team-storage-invalid")
        }
        crate::namespace_move::namespace_root_in(conn, config, scope, false)?
    } else {
        bail!("invalid-backup-scope")
    };
    let meta = fs::symlink_metadata(&root).map_err(|_| anyhow::anyhow!("backup-source-unavailable"))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        bail!("backup-source-unavailable")
    }
    Ok(root)
}

pub fn backup_logical_metadata(config: &Config, scope: &str) -> Result<Value> {
    if scope != "shared" {
        return Ok(json!({}));
    }
    let conn = db::open(&config.db)?;
    let mut statement = conn.prepare("SELECT path,owner_id FROM shared_path_owners ORDER BY path")?;
    let mut owners = serde_json::Map::new();
    for row in statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))? {
        let (path, owner) = row?;
        if valid_manifest_key(&path) && !owner.is_empty() {
            owners.insert(path, json!(owner));
        }
    }
    Ok(json!({"shared_owners":owners}))
}
fn validate_backup_schedule_source(
    config: &Config,
    conn: &Connection,
    scope: &str,
    source_owner_id: Option<&str>,
    last_state: Option<&str>,
) -> Result<()> {
    if last_state == Some("source-owner-purged") {
        bail!("backup-source-owner-unavailable")
    }
    let source_owner_id = source_owner_id.context("backup-source-owner-unavailable")?;
    if scope == "home" {
        let state: Option<String> = conn
            .query_row("SELECT state FROM users WHERE id=?", params![source_owner_id], |row| row.get(0))
            .optional()?;
        if !matches!(state.as_deref(), Some("active" | "password_change_required")) {
            bail!("backup-source-owner-unavailable")
        }
    }
    let _ = backup_scope_root_in(config, conn, source_owner_id, scope)?;
    Ok(())
}
fn backup_manifest_visible_paths(manifest: &Value) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    let directories = manifest.get("directories").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let files = manifest.get("files").and_then(Value::as_array).context("invalid-backup-manifest")?;
    for entry in directories.iter().chain(files.iter()) {
        let path = entry.get("path").and_then(Value::as_str).context("invalid-backup-manifest")?;
        if !valid_manifest_key(path) {
            bail!("invalid-backup-manifest")
        }
        out.insert(path.to_owned());
        let mut parent = Path::new(path).parent();
        while let Some(value) = parent {
            if value.as_os_str().is_empty() {
                break;
            }
            let parent_path = value.to_string_lossy().replace('\\', "/");
            if !valid_manifest_key(&parent_path) {
                bail!("invalid-backup-manifest")
            }
            out.insert(parent_path);
            parent = value.parent();
        }
    }
    Ok(out)
}
pub fn validate_backup_logical_metadata(scope: &str, manifest: &Value) -> Result<()> {
    if scope != "shared" {
        return Ok(());
    }
    let format = manifest.get("version").and_then(Value::as_i64).context("invalid-backup-manifest")?;
    let allowed = backup_manifest_visible_paths(manifest)?;
    if format < 3 {
        return Ok(());
    }
    let metadata =
        manifest.get("logical_metadata").and_then(Value::as_object).context("backup-logical-metadata-missing")?;
    if metadata.keys().any(|key| !matches!(key.as_str(), "shared_owners" | "shared_owners_complete"))
        || metadata.get("shared_owners_complete").and_then(Value::as_bool) != Some(true)
    {
        bail!("invalid-backup-logical-metadata")
    }
    let owners = metadata.get("shared_owners").and_then(Value::as_object).context("invalid-backup-logical-metadata")?;
    for (path, owner) in owners {
        if !allowed.contains(path) || !valid_manifest_key(path) || owner.as_str().map(str::is_empty).unwrap_or(true) {
            bail!("invalid-backup-logical-metadata")
        }
    }
    Ok(())
}
pub fn reconcile_backup_logical_metadata(
    config: &Config,
    actor: Option<&str>,
    scope: &str,
    manifest: &Value,
) -> Result<()> {
    validate_backup_logical_metadata(scope, manifest)?;
    if scope != "shared" {
        return Ok(());
    }
    let format = manifest.get("version").and_then(Value::as_i64).context("invalid-backup-manifest")?;
    let empty = json!({});
    let (owners, complete) = if format >= 3 {
        let metadata =
            manifest.get("logical_metadata").and_then(Value::as_object).context("backup-logical-metadata-missing")?;
        if metadata.keys().any(|key| !matches!(key.as_str(), "shared_owners" | "shared_owners_complete"))
            || metadata.get("shared_owners_complete").and_then(Value::as_bool) != Some(true)
        {
            bail!("invalid-backup-logical-metadata")
        }
        (metadata.get("shared_owners").and_then(Value::as_object).context("invalid-backup-logical-metadata")?, true)
    } else {
        (empty.as_object().unwrap(), false)
    };
    let allowed = backup_manifest_visible_paths(manifest)?;
    let actor = actor.context("backup-restore-actor-unavailable")?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let actor_exists: i64 = tx.query_row("SELECT count(*) FROM users WHERE id=?", params![actor], |row| row.get(0))?;
    if actor_exists == 0 {
        bail!("backup-restore-actor-unavailable")
    }
    let users = {
        let mut statement = tx.prepare("SELECT id FROM users")?;
        statement.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<BTreeSet<_>>>()?
    };
    let existing = {
        let mut statement = tx.prepare("SELECT path,owner_id FROM shared_path_owners")?;
        statement
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<BTreeMap<_, _>>>()?
    };
    for path in existing.keys() {
        if !allowed.contains(path) || (complete && !owners.contains_key(path)) {
            tx.execute("DELETE FROM shared_path_owners WHERE path=?", params![path])?;
        }
    }
    for (path, owner) in owners {
        if !allowed.contains(path) || !valid_manifest_key(path) {
            bail!("invalid-backup-logical-metadata")
        }
        let owner = owner.as_str().context("invalid-backup-logical-metadata")?;
        if owner.is_empty() {
            bail!("invalid-backup-logical-metadata")
        }
        let restored_owner = if users.contains(owner) { owner } else { actor };
        tx.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,?) ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id",params![path,restored_owner,auth::now()])?;
    }
    if !complete {
        for path in allowed.iter().filter(|path| !existing.contains_key(*path)) {
            tx.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,?) ON CONFLICT(path) DO UPDATE SET owner_id=excluded.owner_id",params![path,actor,auth::now()])?;
        }
    }
    tx.commit()?;
    Ok(())
}
pub fn restore_scope_root(config: &Config, source_owner_id: &str, scope: &str) -> Result<PathBuf> {
    let conn = db::open_readonly(&config.db)?;
    restore_scope_root_in(config, &conn, source_owner_id, scope)
}
pub fn restore_scope_root_in(
    config: &Config,
    conn: &Connection,
    source_owner_id: &str,
    scope: &str,
) -> Result<PathBuf> {
    let namespace = if matches!(scope, "system" | "vaults") {
        bail!("system-restore-requires-recovery-mode")
    } else if scope == "home" {
        let exists: bool =
            conn.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE id=?)", params![source_owner_id], |row| {
                row.get(0)
            })?;
        if !exists {
            bail!("backup-source-owner-not-cataloged")
        }
        format!("home:{source_owner_id}")
    } else if scope == "shared" {
        scope.into()
    } else if let Some(folder_id) = scope.strip_prefix("team:") {
        let storage: String = conn
            .query_row("SELECT storage FROM team_folders WHERE id=?", params![folder_id], |row| row.get(0))
            .optional()?
            .context("backup-team-scope-not-cataloged")?;
        let path = Path::new(&storage);
        let mut components = path.components();
        if !matches!(components.next(), Some(Component::Normal(_))) || components.next().is_some() {
            bail!("backup-team-storage-invalid")
        }
        scope.into()
    } else {
        bail!("invalid-backup-scope")
    };
    let root = crate::namespace_move::namespace_root_in(conn, config, &namespace, true)?;
    let meta = fs::symlink_metadata(&root).map_err(|_| anyhow::anyhow!("backup-restore-scope-unavailable"))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        bail!("backup-restore-scope-unavailable")
    }
    Ok(root)
}

pub fn backup_create(
    config: &Config,
    admin: &SessionUser,
    scope: &str,
    target: &str,
    interval: i64,
    keep: i64,
) -> Result<Value> {
    if !valid_target(target) {
        bail!("invalid-backup-target")
    };
    let min_interval = backup_min()?;
    if !(min_interval..=MAX_BACKUP_INTERVAL_SECONDS).contains(&interval) {
        bail!("invalid-backup-interval")
    };
    if !(1..=365).contains(&keep) {
        bail!("invalid-backup-retention")
    };
    let (canonical_scope, source_owner_id) = if matches!(scope, "system" | "vaults") {
        (scope.to_owned(), admin.id.clone())
    } else if scope == "home" {
        ("home".to_owned(), admin.id.clone())
    } else if let Some(user_id) = scope.strip_prefix("home:") {
        let re = Regex::new(r"^[A-Za-z0-9._-]{1,128}$").unwrap();
        if !re.is_match(user_id) {
            bail!("invalid-backup-scope")
        };
        ("home".to_owned(), user_id.to_owned())
    } else if scope == "shared" {
        ("shared".to_owned(), admin.id.clone())
    } else if scope.starts_with("team:") {
        (scope.to_owned(), admin.id.clone())
    } else {
        bail!("invalid-backup-scope")
    };
    // The vault folder appears with the first vault. Protecting it from day one must not fail.
    if canonical_scope == "vaults" {
        use std::os::unix::fs::DirBuilderExt;
        match fs::DirBuilder::new().mode(0o700).create(config.root.join(".vaults")) {
            Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => return Err(error.into()),
            _ => {}
        }
    }
    let _source = backup_scope_root(config, &source_owner_id, &canonical_scope)?;
    let max = backup_max_schedules()?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    if tx.query_row("SELECT count(*) FROM backup_schedules WHERE deleted=0", [], |r| r.get::<_, i64>(0))? >= max {
        bail!("backup-schedule-limit")
    };
    let id = uuid::Uuid::new_v4().to_string();
    let repository_id = format!("repo-{id}");
    let now = auth::now();
    tx.execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,next_run,created,created_by,repository_id,source_owner_id,deleted) VALUES(?,?,?,?,?,1,?,?,?,?,?,0)",params![id,canonical_scope,target,interval,keep,now+interval,now,admin.id,repository_id,source_owner_id])?;
    audit(
        &tx,
        &admin.id,
        "backup.schedule.created",
        target,
        json!({"schedule_id":id,"repository_id":repository_id,"scope":canonical_scope,"source_owner_id":source_owner_id,"interval":interval,"keep":keep}),
    )?;
    tx.commit()?;
    Ok(
        json!({"id":id,"repository_id":repository_id,"scope":canonical_scope,"source_owner_id":source_owner_id,"target":target,"interval_seconds":interval,"keep_count":keep,"enabled":true,"next_run":now+interval}),
    )
}
pub fn backup_toggle(config: &Config, admin: &SessionUser, id: &str, enabled: bool) -> Result<Value> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let row = tx
        .query_row(
            "SELECT target,scope,source_owner_id,last_state FROM backup_schedules WHERE id=? AND deleted=0",
            params![id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()?
        .context("backup-schedule-not-found")?;
    if enabled {
        validate_backup_schedule_source(config, &tx, &row.1, row.2.as_deref(), row.3.as_deref())?
    }
    tx.execute("UPDATE backup_schedules SET enabled=? WHERE id=? AND deleted=0", params![enabled as i64, id])?;
    audit(
        &tx,
        &admin.id,
        if enabled { "backup.schedule.enabled" } else { "backup.schedule.disabled" },
        &row.0,
        json!({"schedule_id":id}),
    )?;
    tx.commit()?;
    Ok(json!({"id":id,"enabled":enabled}))
}
pub fn backup_run_now(config: &Config, admin: &SessionUser, id: &str) -> Result<Value> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let row = tx
        .query_row(
            "SELECT target,enabled,scope,source_owner_id,last_state FROM backup_schedules WHERE id=? AND deleted=0",
            params![id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)? != 0,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            },
        )
        .optional()?
        .context("backup-schedule-not-found")?;
    if !row.1 {
        bail!("backup-schedule-disabled")
    };
    validate_backup_schedule_source(config, &tx, &row.2, row.3.as_deref(), row.4.as_deref())?;
    let now = auth::now();
    tx.execute("UPDATE backup_schedules SET next_run=? WHERE id=? AND deleted=0", params![now, id])?;
    audit(&tx, &admin.id, "backup.schedule.run_now", &row.0, json!({"schedule_id":id}))?;
    tx.commit()?;
    Ok(json!({"id":id,"state":"queued","next_run":now}))
}
pub fn backup_delete(config: &Config, admin: &SessionUser, id: &str) -> Result<Value> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let target: Option<String> = tx
        .query_row("SELECT target FROM backup_schedules WHERE id=? AND deleted=0", params![id], |r| r.get(0))
        .optional()?;
    let Some(target) = target else { bail!("backup-schedule-not-found") };
    let running: i64 =
        tx.query_row("SELECT count(*) FROM backup_runs WHERE schedule_id=? AND state='running'", params![id], |row| {
            row.get(0)
        })?;
    if running != 0 {
        bail!("backup-run-in-progress")
    };
    tx.execute("UPDATE backup_schedules SET enabled=0,deleted=1 WHERE id=? AND deleted=0", params![id])?;
    audit(&tx, &admin.id, "backup.schedule.deleted", &target, json!({"schedule_id":id,"catalog_preserved":true}))?;
    tx.commit()?;
    Ok(json!({"v":1,"deleted":true,"catalog_preserved":true}))
}
pub fn backup_list(config: &Config) -> Result<Vec<Value>> {
    let conn = db::open(&config.db)?;
    let mut statement=conn.prepare("SELECT id,scope,target,interval_seconds,keep_count,enabled,last_run,last_state,next_run,repository_id,source_owner_id FROM backup_schedules WHERE deleted=0 ORDER BY created")?;
    let schedules = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)? != 0,
                row.get::<_, Option<i64>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, String>(9)?,
                row.get::<_, Option<String>>(10)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for (id, scope, target, interval, keep, enabled, last_run, last_state, next, repository_id, source_owner_id) in
        schedules
    {
        let mut runs_statement=conn.prepare("SELECT r.id,r.state,r.started,r.finished,r.detail,r.snapshot_id,r.repository_id,r.files,r.logical_bytes,r.format_version,r.pruned,p.phase,p.files_done,p.files_total,p.bytes_done,p.bytes_total,p.updated FROM backup_runs r LEFT JOIN backup_run_progress p ON p.run_id=r.id WHERE r.schedule_id=? ORDER BY r.started DESC,r.id DESC LIMIT 10")?;
        let runs=runs_statement.query_map(params![id],|row|Ok(json!({"id":row.get::<_,String>(0)?,"state":row.get::<_,String>(1)?,"started":row.get::<_,i64>(2)?,"finished":row.get::<_,Option<i64>>(3)?,"detail":row.get::<_,Option<String>>(4)?.unwrap_or_default(),"snapshot_id":row.get::<_,Option<String>>(5)?,"repository_id":row.get::<_,Option<String>>(6)?,"files":row.get::<_,Option<i64>>(7)?,"logical_bytes":row.get::<_,Option<i64>>(8)?,"format_version":row.get::<_,Option<i64>>(9)?,"pruned":row.get::<_,i64>(10)?!=0,"progress":row.get::<_,Option<String>>(11)?.map(|phase|json!({"phase":phase,"files_done":row.get::<_,i64>(12).unwrap_or(0),"files_total":row.get::<_,Option<i64>>(13).unwrap_or(None),"bytes_done":row.get::<_,i64>(14).unwrap_or(0),"bytes_total":row.get::<_,Option<i64>>(15).unwrap_or(None),"updated":row.get::<_,Option<i64>>(16).unwrap_or(None)}))})))?.filter_map(Result::ok).collect::<Vec<_>>();
        out.push(json!({"id":id,"repository_id":repository_id,"scope":scope,"source_owner_id":source_owner_id,"target":target,"interval_seconds":interval,"keep_count":keep,"enabled":enabled,"last_run":last_run,"last_state":last_state,"next_run":next,"runs":runs}))
    }
    Ok(out)
}
pub fn restore_request(
    config: &Config,
    admin: &SessionUser,
    target: &str,
    snapshot: &str,
    mode: &str,
) -> Result<Value> {
    if admin.role != "admin" || admin.guest || admin.state != "active" {
        bail!("forbidden")
    }
    if !valid_target(target) {
        bail!("invalid-backup-target")
    };
    let re = Regex::new(r"^[A-Za-z0-9._-]{1,128}$").unwrap();
    if !re.is_match(snapshot) {
        bail!("invalid-snapshot-id")
    };
    if !matches!(mode, "restore" | "verify") {
        bail!("invalid-restore-mode")
    };
    let keyring = std::env::var("NAS_BACKUP_KEYRING_ENV").unwrap_or_else(|_| "NAS_BACKUP_KEYRING".into());
    let kek = std::env::var("NAS_BACKUP_KEK_ENV").unwrap_or_else(|_| "NAS_BACKUP_KEK".into());
    let env_re = Regex::new(r"^[A-Z_][A-Z0-9_]{0,127}$").unwrap();
    if !env_re.is_match(&keyring) || !env_re.is_match(&kek) {
        bail!("invalid-backup-secret-ref")
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let catalog=tx.query_row("SELECT repository_id,scope,source_owner_id FROM backup_runs WHERE target=? AND snapshot_id=? AND state='succeeded' AND pruned=0 AND repository_id IS NOT NULL AND source_owner_id IS NOT NULL ORDER BY finished DESC,id DESC LIMIT 1",params![target,snapshot],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?))).optional()?.context("backup-snapshot-not-cataloged")?;
    let (repository_id, scope, source_owner_id) = catalog;
    tx.execute("INSERT INTO restore_requests(id,target,snapshot_id,mode,keyring_env,kek_env,state,requested_by,created,updated,repository_id,scope,source_owner_id,finalized) VALUES(?,?,?,?,?,?,'queued',?,?,?,?,?,?,0)",params![id,target,snapshot,mode,keyring,kek,admin.id,now,now,repository_id,scope,source_owner_id])?;
    audit(
        &tx,
        &admin.id,
        &format!("backup.restore.{mode}"),
        target,
        json!({"request_id":id,"snapshot_id":snapshot,"repository_id":repository_id,"scope":scope}),
    )?;
    tx.commit()?;
    Ok(
        json!({"id":id,"target":target,"snapshot_id":snapshot,"repository_id":repository_id,"scope":scope,"mode":mode,"state":"queued","created":now}),
    )
}
pub fn restore_list(config: &Config) -> Result<Vec<Value>> {
    let conn = db::open(&config.db)?;
    let mut statement=conn.prepare("SELECT id,target,snapshot_id,mode,state,detail,created,started,finished,updated,repository_id,scope,source_owner_id,finalized FROM restore_requests ORDER BY created DESC,id DESC LIMIT 50")?;
    Ok(statement.query_map([],|row|Ok(json!({"id":row.get::<_,String>(0)?,"target":row.get::<_,String>(1)?,"snapshot_id":row.get::<_,String>(2)?,"mode":row.get::<_,String>(3)?,"state":row.get::<_,String>(4)?,"detail":row.get::<_,String>(5)?,"created":row.get::<_,i64>(6)?,"started":row.get::<_,Option<i64>>(7)?,"finished":row.get::<_,Option<i64>>(8)?,"updated":row.get::<_,i64>(9)?,"repository_id":row.get::<_,Option<String>>(10)?,"scope":row.get::<_,Option<String>>(11)?,"source_owner_id":row.get::<_,Option<String>>(12)?,"finalized":row.get::<_,i64>(13)?!=0})))?.filter_map(Result::ok).collect())
}
#[derive(Clone, Debug)]
pub struct BackupRestoreDrill {
    pub id: String,
    pub schedule_id: Option<String>,
    pub repository_id: String,
    pub target: String,
    pub snapshot_id: String,
    pub scope: String,
    pub source_owner_id: String,
    pub backup_finished: i64,
}
pub fn backup_drill_request(config: &Config, admin: &SessionUser, target: &str, snapshot: &str) -> Result<Value> {
    if admin.role != "admin" || admin.guest || admin.state != "active" {
        bail!("forbidden")
    }
    if !valid_target(target) {
        bail!("invalid-backup-target")
    }
    if snapshot == "." || snapshot == ".." || !Regex::new(r"^[A-Za-z0-9._-]{1,128}$").unwrap().is_match(snapshot) {
        bail!("invalid-snapshot-id")
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let catalog=tx.query_row("SELECT schedule_id,repository_id,scope,source_owner_id,finished FROM backup_runs WHERE target=? AND snapshot_id=? AND state='succeeded' AND pruned=0 AND repository_id IS NOT NULL AND source_owner_id IS NOT NULL AND finished IS NOT NULL ORDER BY finished DESC,id DESC LIMIT 1",params![target,snapshot],|row|Ok((row.get::<_,Option<String>>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?,row.get::<_,i64>(4)?))).optional()?.context("backup-snapshot-not-cataloged")?;
    let (schedule_id, repository_id, scope, source_owner_id, backup_finished) = catalog;
    let existing=tx.query_row("SELECT id,state,created FROM backup_restore_drills WHERE repository_id=? AND target=? AND snapshot_id=? AND scope=? AND source_owner_id=? AND state IN ('queued','running') ORDER BY created,id LIMIT 1",params![repository_id,target,snapshot,scope,source_owner_id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?))).optional()?;
    if let Some((id, state, created)) = existing {
        tx.commit()?;
        return Ok(
            json!({"id":id,"target":target,"snapshot_id":snapshot,"repository_id":repository_id,"scope":scope,"source_owner_id":source_owner_id,"state":state,"created":created,"reused":true}),
        );
    }
    let pending: i64 =
        tx.query_row("SELECT count(*) FROM backup_restore_drills WHERE state IN ('queued','running')", [], |r| {
            r.get(0)
        })?;
    if pending >= 32 {
        bail!("backup-drill-queue-full")
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = auth::now();
    tx.execute("INSERT INTO backup_restore_drills(id,schedule_id,repository_id,target,snapshot_id,scope,source_owner_id,backup_finished,requested_by,state,detail,created,updated) VALUES(?,?,?,?,?,?,?,?,?,'queued','',?,?)",params![id,schedule_id,repository_id,target,snapshot,scope,source_owner_id,backup_finished,admin.id,now,now])?;
    audit(
        &tx,
        &admin.id,
        "backup.drill.queued",
        target,
        json!({"drill_id":id,"snapshot_id":snapshot,"repository_id":repository_id,"scope":scope,"source_owner_id":source_owner_id}),
    )?;
    tx.commit()?;
    Ok(
        json!({"id":id,"target":target,"snapshot_id":snapshot,"repository_id":repository_id,"scope":scope,"source_owner_id":source_owner_id,"state":"queued","created":now,"reused":false}),
    )
}
pub fn backup_drill_list(config: &Config) -> Result<Vec<Value>> {
    let conn = db::open(&config.db)?;
    let mut statement=conn.prepare("SELECT id,target,snapshot_id,state,detail,created,started,finished,repository_id,scope,source_owner_id,files,logical_bytes,format_version,rpo_seconds,verify_ms,restore_ms,rto_ms FROM backup_restore_drills ORDER BY created DESC,id DESC LIMIT 50")?;
    Ok(statement.query_map([],|row|Ok(json!({"id":row.get::<_,String>(0)?,"target":row.get::<_,String>(1)?,"snapshot_id":row.get::<_,String>(2)?,"state":row.get::<_,String>(3)?,"detail":row.get::<_,String>(4)?,"created":row.get::<_,i64>(5)?,"started":row.get::<_,Option<i64>>(6)?,"finished":row.get::<_,Option<i64>>(7)?,"repository_id":row.get::<_,String>(8)?,"scope":row.get::<_,String>(9)?,"source_owner_id":row.get::<_,String>(10)?,"files":row.get::<_,Option<i64>>(11)?,"logical_bytes":row.get::<_,Option<i64>>(12)?,"format_version":row.get::<_,Option<i64>>(13)?,"rpo_seconds":row.get::<_,Option<i64>>(14)?,"verify_ms":row.get::<_,Option<i64>>(15)?,"restore_ms":row.get::<_,Option<i64>>(16)?,"rto_ms":row.get::<_,Option<i64>>(17)?})))?.filter_map(Result::ok).collect())
}
pub fn recover_backup_restore_drills(config: &Config, now: i64) -> Result<usize> {
    let conn = db::open(&config.db)?;
    Ok(conn.execute("UPDATE backup_restore_drills SET state='queued',owner=NULL,started=NULL,updated=?,detail='drill-interrupted' WHERE state='running'",params![now])?)
}
pub fn claim_backup_restore_drill(config: &Config, owner: &str, now: i64) -> Result<Option<BackupRestoreDrill>> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let row=tx.query_row("SELECT id,schedule_id,repository_id,target,snapshot_id,scope,source_owner_id,backup_finished FROM backup_restore_drills WHERE state='queued' ORDER BY created,id LIMIT 1",[],|row|Ok(BackupRestoreDrill{id:row.get(0)?,schedule_id:row.get(1)?,repository_id:row.get(2)?,target:row.get(3)?,snapshot_id:row.get(4)?,scope:row.get(5)?,source_owner_id:row.get(6)?,backup_finished:row.get(7)?})).optional()?;
    let Some(drill) = row else {
        tx.commit()?;
        return Ok(None);
    };
    if tx.execute("UPDATE backup_restore_drills SET state='running',owner=?,started=?,updated=?,detail='' WHERE id=? AND state='queued'",params![owner,now,now,drill.id])?!=1{tx.commit()?;return Ok(None)}
    tx.commit()?;
    Ok(Some(drill))
}
pub fn finish_backup_restore_drill(
    config: &Config,
    drill_id: &str,
    owner: &str,
    state: &str,
    detail: &str,
    files: Option<i64>,
    logical_bytes: Option<i64>,
    format_version: Option<i64>,
    rpo_seconds: Option<i64>,
    verify_ms: Option<i64>,
    restore_ms: Option<i64>,
    rto_ms: Option<i64>,
    now: i64,
) -> Result<()> {
    if !matches!(state, "succeeded" | "failed") {
        bail!("invalid-backup-drill-state")
    };
    let conn = db::open(&config.db)?;
    let changed=conn.execute("UPDATE backup_restore_drills SET state=?,detail=?,owner=NULL,finished=?,updated=?,files=?,logical_bytes=?,format_version=?,rpo_seconds=?,verify_ms=?,restore_ms=?,rto_ms=? WHERE id=? AND state='running' AND owner=?",params![state,detail.chars().take(512).collect::<String>(),now,now,files,logical_bytes,format_version,rpo_seconds,verify_ms,restore_ms,rto_ms,drill_id,owner])?;
    if changed != 1 {
        bail!("backup-drill-claim-lost")
    }
    Ok(())
}
/// Protecting the whole NAS makes one schedule for every part there is at that moment. People and
/// team folders added later get theirs here, with the same location, interval and retention.
/// A schedule an administrator paused or removed is left as it is.
fn cover_new_backup_sources(config: &Config, conn: &mut Connection, now: i64) -> Result<usize> {
    let missing = {
        // The page makes the schedules of a new plan one after another, so a plan counts once it has settled.
        let mut statement=conn.prepare("WITH plans AS (SELECT target,interval_seconds,keep_count,MAX(CASE WHEN scope='system' THEN created_by END) AS admin FROM backup_schedules WHERE deleted=0 AND enabled=1 GROUP BY target,interval_seconds,keep_count
             HAVING SUM(scope='system')>0 AND SUM(scope='vaults')>0 AND SUM(scope='shared')>0 AND SUM(scope='home')>0 AND MAX(created)<=?1),
             parts AS (SELECT 'home' AS scope,id AS owner FROM users WHERE state IN ('active','password_change_required') AND guest=0 UNION ALL SELECT 'team:'||id,NULL FROM team_folders)
             SELECT plans.target,interval_seconds,keep_count,parts.scope,COALESCE(parts.owner,admin),admin FROM plans,parts WHERE admin IS NOT NULL AND NOT EXISTS(SELECT 1 FROM backup_schedules known WHERE known.target=plans.target AND known.scope=parts.scope AND (parts.owner IS NULL OR known.source_owner_id=parts.owner))")?;
        let rows = statement
            .query_map(params![now - 600], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // A home folder appears when it is first used. Until then there is nothing to save.
        rows.into_iter()
            .filter(|(_, _, _, scope, owner, _)| backup_scope_root_in(config, conn, owner, scope).is_ok())
            .collect::<Vec<_>>()
    };
    if missing.is_empty() {
        return Ok(0);
    }
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut added = 0;
    for (target, interval, keep, scope, owner, admin) in missing {
        let id = uuid::Uuid::new_v4().to_string();
        let repository_id = format!("repo-{id}");
        let inserted=tx.execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,next_run,created,created_by,repository_id,source_owner_id,deleted) SELECT ?1,?2,?3,?4,?5,1,?6,?6,?7,?8,?9,0 WHERE (SELECT count(*) FROM backup_schedules WHERE deleted=0)<?10 AND NOT EXISTS(SELECT 1 FROM backup_schedules WHERE target=?3 AND scope=?2 AND (?2<>'home' OR source_owner_id=?9))",params![id,scope,target,interval,keep,now,admin,repository_id,owner,MAX_BACKUP_SCHEDULES])?;
        if inserted == 1 {
            audit(
                &tx,
                &admin,
                "backup.schedule.created",
                &target,
                json!({"schedule_id":id,"repository_id":repository_id,"scope":scope,"source_owner_id":owner,"interval":interval,"keep":keep,"automatic":true}),
            )?;
            added += 1;
        }
    }
    tx.commit()?;
    Ok(added)
}
#[derive(Clone, Debug)]
pub struct DueBackup {
    pub id: String,
    pub scope: String,
    pub target: String,
    pub interval: i64,
    pub keep: i64,
    pub repository_id: String,
    pub source_owner_id: String,
}
#[derive(Clone, Debug)]
pub struct ClaimedBackupRun {
    pub run_id: String,
    pub snapshot_id: String,
    pub due: DueBackup,
    pub owner: String,
    pub lease_expires: i64,
}
pub fn due_backups(config: &Config, now: i64) -> Result<Vec<DueBackup>> {
    let conn = db::open(&config.db)?;
    let mut statement=conn.prepare("SELECT id,scope,target,interval_seconds,keep_count,repository_id,source_owner_id FROM backup_schedules WHERE deleted=0 AND repository_id IS NOT NULL AND source_owner_id IS NOT NULL AND ((enabled=1 AND next_run<=?) OR EXISTS(SELECT 1 FROM backup_runs r WHERE r.schedule_id=backup_schedules.id AND r.state='running' AND r.owner IS NULL AND r.lease_expires IS NULL)) ORDER BY next_run,id")?;
    Ok(statement
        .query_map(params![now], |row| {
            Ok(DueBackup {
                id: row.get(0)?,
                scope: row.get(1)?,
                target: row.get(2)?,
                interval: row.get(3)?,
                keep: row.get(4)?,
                repository_id: row.get(5)?,
                source_owner_id: row.get(6)?,
            })
        })?
        .filter_map(Result::ok)
        .collect())
}
pub fn claim_backup_run(
    config: &Config,
    due: &DueBackup,
    owner: &str,
    now: i64,
    lease_seconds: i64,
) -> Result<Option<ClaimedBackupRun>> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let fresh=tx.query_row("SELECT scope,target,interval_seconds,keep_count,repository_id,source_owner_id,next_run,enabled FROM backup_schedules WHERE id=? AND deleted=0",params![due.id],|row|Ok((DueBackup{id:due.id.clone(),scope:row.get(0)?,target:row.get(1)?,interval:row.get(2)?,keep:row.get(3)?,repository_id:row.get(4)?,source_owner_id:row.get(5)?},row.get::<_,i64>(6)?,row.get::<_,i64>(7)?!=0))).optional()?;
    let Some((fresh, next_run, enabled)) = fresh else { return Ok(None) };
    let lease_expires = now + lease_seconds.max(60);
    if let Some((run_id,snapshot_id,repository_id,source_owner))=tx.query_row("SELECT id,snapshot_id,repository_id,source_owner_id FROM backup_runs WHERE schedule_id=? AND state='running' AND owner IS NULL AND lease_expires IS NULL ORDER BY started,id LIMIT 1",params![fresh.id],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?))).optional()?{
        if repository_id!=fresh.repository_id||source_owner!=fresh.source_owner_id{bail!("backup-run-catalog-mismatch")};let changed=tx.execute("UPDATE backup_runs SET owner=?,lease_expires=?,detail='backup-run-resumed' WHERE id=? AND state='running' AND owner IS NULL AND lease_expires IS NULL",params![owner,lease_expires,run_id])?;if changed!=1{tx.commit()?;return Ok(None)}tx.execute("UPDATE backup_schedules SET last_state='running' WHERE id=?",params![fresh.id])?;tx.commit()?;return Ok(Some(ClaimedBackupRun{run_id,snapshot_id,due:fresh,owner:owner.to_owned(),lease_expires}))
    }
    if !enabled || next_run > now {
        tx.commit()?;
        return Ok(None);
    }
    let run_id = uuid::Uuid::new_v4().to_string();
    let snapshot_id = uuid::Uuid::new_v4().to_string();
    tx.execute("INSERT INTO backup_runs(id,schedule_id,scope,target,state,detail,started,repository_id,snapshot_id,source_owner_id,owner,lease_expires,pruned) VALUES(?,?,?,?, 'running','',?,?,?,?,?,?,0)",params![run_id,fresh.id,fresh.scope,fresh.target,now,fresh.repository_id,snapshot_id,fresh.source_owner_id,owner,lease_expires])?;
    tx.execute(
        "UPDATE backup_schedules SET last_run=?,last_state='running',next_run=? WHERE id=? AND enabled=1 AND deleted=0",
        params![now, now + fresh.interval, fresh.id],
    )?;
    tx.commit()?;
    Ok(Some(ClaimedBackupRun { run_id, snapshot_id, due: fresh, owner: owner.to_owned(), lease_expires }))
}
pub fn heartbeat_backup_run(config: &Config, run_id: &str, owner: &str, lease_seconds: i64) -> Result<bool> {
    let now = auth::now();
    let conn = db::open(&config.db)?;
    Ok(conn.execute(
        "UPDATE backup_runs SET lease_expires=? WHERE id=? AND state='running' AND owner=? AND lease_expires>?",
        params![now + lease_seconds.max(60), run_id, owner, now],
    )? == 1)
}
pub fn update_backup_run_progress(
    config: &Config,
    run: &ClaimedBackupRun,
    phase: &str,
    files_done: i64,
    files_total: Option<i64>,
    bytes_done: i64,
    bytes_total: Option<i64>,
    now: i64,
) -> Result<()> {
    if !matches!(phase, "scanning" | "preparing" | "uploading" | "verifying" | "finalizing")
        || files_done < 0
        || files_total.is_some_and(|value| value < 0)
        || bytes_done < 0
        || bytes_total.is_some_and(|value| value < 0)
    {
        bail!("invalid-backup-progress")
    }
    if files_total.is_some_and(|total| files_done > total) || bytes_total.is_some_and(|total| bytes_done > total) {
        bail!("invalid-backup-progress")
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let started:Option<i64>=tx.query_row("SELECT started FROM backup_runs WHERE id=? AND schedule_id=? AND state='running' AND owner=? AND lease_expires>?",params![run.run_id,run.due.id,run.owner,now],|row|row.get(0)).optional()?;
    let Some(started) = started else { bail!("backup-run-lease-lost") };
    tx.execute("INSERT INTO backup_run_progress(run_id,phase,files_done,files_total,bytes_done,bytes_total,started,updated) VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(run_id) DO UPDATE SET phase=excluded.phase,files_done=excluded.files_done,files_total=excluded.files_total,bytes_done=excluded.bytes_done,bytes_total=excluded.bytes_total,updated=excluded.updated",params![run.run_id,phase,files_done,files_total,bytes_done,bytes_total,started,now])?;
    tx.commit()?;
    Ok(())
}
pub fn finish_backup_run(
    config: &Config,
    run: &ClaimedBackupRun,
    state: &str,
    detail: &str,
    files: Option<i64>,
    logical_bytes: Option<i64>,
    format_version: Option<i64>,
    now: i64,
) -> Result<Value> {
    if !matches!(state, "succeeded" | "failed") {
        bail!("invalid-backup-run-state")
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let changed=tx.execute("UPDATE backup_runs SET state=?,detail=?,finished=?,files=?,logical_bytes=?,format_version=?,owner=NULL,lease_expires=NULL WHERE id=? AND schedule_id=? AND state='running' AND owner=? AND lease_expires>?",params![state,detail.chars().take(512).collect::<String>(),now,files,logical_bytes,format_version,run.run_id,run.due.id,run.owner,now])?;
    if changed != 1 {
        bail!("backup-run-lease-lost")
    }
    tx.execute("UPDATE backup_schedules SET last_state=? WHERE id=?", params![state, run.due.id])?;
    if state == "failed" {
        let code = detail.split(':').next().unwrap_or("backup-failed");
        let code = if !code.is_empty() && code.len() <= 96 && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
        {
            code
        } else {
            "backup-failed"
        };
        let payload = json!({"version":1,"payload":{"text":format!("shNAS backup failed: {code}. Check the backup target and latest successful restore point."),"run_id":run.run_id,"schedule_id":run.due.id,"code":code}});
        let encoded = serde_json::to_string(&payload)?;
        tx.execute(
            "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(NULL,'backup.failed','',?,?)",
            params![encoded, now],
        )?;
        let recipients = {
            let mut stmt=tx.prepare("SELECT u.id FROM users u JOIN notification_config c ON c.user_id=u.id WHERE u.role='admin' AND u.state='active' AND c.enabled=1")?;
            stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for owner in recipients {
            tx.execute("INSERT OR IGNORE INTO notification_events(id,owner_id,kind,payload,delivery_key,state,created,updated) VALUES(?,?,?,?,?,'queued',?,?)",params![crate::security::random_token(18),owner,"backup.failed",encoded,format!("backup.failed:{}:{}",run.run_id,owner),now,now])?;
        }
    }
    tx.commit()?;
    eprintln!("backup.result run={} schedule={} state={state}", run.run_id, run.due.id);
    Ok(json!({"run_id":run.run_id,"snapshot_id":run.snapshot_id,"state":state}))
}

pub fn backup_unpruned_snapshot_ids(config: &Config, schedule_id: &str) -> Result<Vec<String>> {
    let conn = db::open(&config.db)?;
    let mut statement=conn.prepare("SELECT snapshot_id FROM backup_runs WHERE schedule_id=? AND state='succeeded' AND pruned=0 AND snapshot_id IS NOT NULL ORDER BY started DESC,id DESC")?;
    Ok(statement
        .query_map(params![schedule_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}
pub fn backup_latest_unpruned_snapshot_id(config: &Config, schedule_id: &str) -> Result<Option<String>> {
    let conn = db::open(&config.db)?;
    Ok(conn.query_row("SELECT snapshot_id FROM backup_runs WHERE schedule_id=? AND state='succeeded' AND pruned=0 AND snapshot_id IS NOT NULL ORDER BY finished DESC,started DESC,id DESC LIMIT 1",params![schedule_id],|row|row.get::<_,String>(0)).optional()?)
}
pub fn backup_pinned_snapshot_ids(config: &Config, schedule_id: &str) -> Result<Vec<String>> {
    let conn = db::open(&config.db)?;
    let repository: Option<String> = conn
        .query_row("SELECT repository_id FROM backup_schedules WHERE id=?", params![schedule_id], |row| row.get(0))
        .optional()?;
    let Some(repository) = repository else { return Ok(Vec::new()) };
    let mut pins = BTreeSet::new();
    {
        let mut statement = conn.prepare(
            "SELECT snapshot_id FROM restore_requests WHERE repository_id=? AND state IN ('queued','running')",
        )?;
        for row in statement.query_map(params![repository], |row| row.get::<_, String>(0))? {
            pins.insert(row?);
        }
    }
    {
        let mut statement = conn.prepare(
            "SELECT snapshot_id FROM backup_restore_drills WHERE repository_id=? AND state IN ('queued','running')",
        )?;
        for row in statement.query_map(params![repository], |row| row.get::<_, String>(0))? {
            pins.insert(row?);
        }
    }
    Ok(pins.into_iter().collect())
}
pub fn backup_snapshot_ids_all_failed(config: &Config, schedule_id: &str, snapshot_ids: &[String]) -> Result<bool> {
    if snapshot_ids.is_empty() {
        return Ok(false);
    }
    let conn = db::open(&config.db)?;
    for snapshot_id in snapshot_ids {
        let state:Option<String>=conn.query_row("SELECT state FROM backup_runs WHERE schedule_id=? AND snapshot_id=? ORDER BY started DESC,id DESC LIMIT 1",params![schedule_id,snapshot_id],|row|row.get(0)).optional()?;
        if state.as_deref() != Some("failed") {
            return Ok(false);
        }
    }
    Ok(true)
}
pub fn backup_retention_sets(config: &Config, schedule_id: &str) -> Result<(Vec<String>, Vec<String>)> {
    let conn = db::open(&config.db)?;
    let keep: i64 =
        conn.query_row("SELECT keep_count FROM backup_schedules WHERE id=?", params![schedule_id], |row| row.get(0))?;
    drop(conn);
    let ids = backup_unpruned_snapshot_ids(config, schedule_id)?;
    let split = (keep.max(0) as usize).min(ids.len());
    let pins = backup_pinned_snapshot_ids(config, schedule_id)?.into_iter().collect::<BTreeSet<_>>();
    let mut retained_set = ids.iter().take(split).cloned().collect::<BTreeSet<_>>();
    retained_set.extend(pins);
    let stale = ids.iter().filter(|id| !retained_set.contains(*id)).cloned().collect::<Vec<_>>();
    let retained = ids.iter().filter(|id| retained_set.contains(*id)).cloned().collect::<Vec<_>>();
    Ok((stale, retained))
}
pub fn mark_backup_pruned(config: &Config, schedule_id: &str, snapshot_ids: &[String], detail: &str) -> Result<usize> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction()?;
    let mut changed = 0usize;
    for snapshot_id in snapshot_ids {
        changed+=tx.execute("UPDATE backup_runs SET pruned=1,prune_detail=? WHERE schedule_id=? AND snapshot_id=? AND state='succeeded' AND pruned=0",params![detail.chars().take(512).collect::<String>(),schedule_id,snapshot_id])?;
    }
    tx.commit()?;
    Ok(changed)
}
#[derive(Clone, Debug)]
pub struct BackupPruneJob {
    pub id: String,
    pub schedule_id: String,
    pub repository_id: String,
    pub target: String,
    pub stale_snapshot_ids: Vec<String>,
    pub retained_snapshot_ids: Vec<String>,
    pub plan: Option<Value>,
}
fn parse_snapshot_id_list(raw: &str) -> Result<Vec<String>> {
    let value: Value = serde_json::from_str(raw)?;
    let items = value.as_array().context("invalid-backup-prune-job")?;
    items.iter().map(|item| item.as_str().map(ToOwned::to_owned).context("invalid-backup-prune-job")).collect()
}
pub fn enqueue_backup_prune_request(
    config: &Config,
    schedule_id: &str,
    repository_id: &str,
    target: &str,
    stale: &[String],
    retained: &[String],
    now: i64,
) -> Result<String> {
    let stale_json = serde_json::to_string(stale)?;
    let retained_json = serde_json::to_string(retained)?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if let Some((existing,state,plan_json))=tx.query_row("SELECT id,state,plan_json FROM backup_prune_jobs WHERE schedule_id=? AND repository_id=? AND target=? AND stale_snapshot_ids=? AND retained_snapshot_ids=? AND state IN ('queued','planned','failed') ORDER BY created,id LIMIT 1",params![schedule_id,repository_id,target,stale_json,retained_json],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,Option<String>>(2)?))).optional()?{if state=="failed"{tx.execute("UPDATE backup_prune_jobs SET state=?,detail='',attempts=0,retry_at=?,updated=? WHERE id=?",params![if plan_json.is_some(){"planned"}else{"queued"},now,now,existing])?;}tx.commit()?;return Ok(existing)}
    let id = uuid::Uuid::new_v4().to_string();
    tx.execute("INSERT INTO backup_prune_jobs(id,schedule_id,repository_id,target,stale_snapshot_ids,retained_snapshot_ids,plan_json,state,detail,attempts,retry_at,created,updated) VALUES(?,?,?,?,?,?,NULL,'queued','',0,?,?,?)",params![id,schedule_id,repository_id,target,stale_json,retained_json,now,now,now])?;
    tx.commit()?;
    Ok(id)
}
pub fn persist_backup_prune_plan(config: &Config, job_id: &str, plan: &Value, now: i64) -> Result<()> {
    let plan_json = serde_json::to_string(plan)?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let row: Option<(String, Option<String>)> = tx
        .query_row("SELECT state,plan_json FROM backup_prune_jobs WHERE id=?", params![job_id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    let Some((state, existing)) = row else { bail!("backup-prune-job-not-found") };
    if !matches!(state.as_str(), "queued" | "planned") {
        bail!("backup-prune-job-not-active")
    }
    if let Some(existing) = existing {
        let existing: Value = serde_json::from_str(&existing)?;
        if existing != *plan {
            bail!("backup-prune-plan-conflict")
        }
    } else {
        tx.execute("UPDATE backup_prune_jobs SET plan_json=? WHERE id=?", params![plan_json, job_id])?;
    }
    tx.execute(
        "UPDATE backup_prune_jobs SET state='planned',detail='',attempts=0,retry_at=?,updated=? WHERE id=?",
        params![now, now, job_id],
    )?;
    tx.commit()?;
    Ok(())
}
pub fn enqueue_backup_prune(
    config: &Config,
    schedule_id: &str,
    repository_id: &str,
    target: &str,
    stale: &[String],
    retained: &[String],
    plan: &Value,
    now: i64,
) -> Result<String> {
    let id = enqueue_backup_prune_request(config, schedule_id, repository_id, target, stale, retained, now)?;
    persist_backup_prune_plan(config, &id, plan, now)?;
    Ok(id)
}
pub fn pending_backup_prunes(config: &Config, now: i64) -> Result<Vec<BackupPruneJob>> {
    let conn = db::open(&config.db)?;
    let mut statement=conn.prepare("SELECT id,schedule_id,repository_id,target,stale_snapshot_ids,retained_snapshot_ids,plan_json FROM backup_prune_jobs WHERE state IN ('queued','planned') AND retry_at<=? ORDER BY created,id")?;
    let rows = statement
        .query_map(params![now], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for (id, schedule_id, repository_id, target, stale_raw, retained_raw, plan_raw) in rows {
        let plan = plan_raw.map(|raw| serde_json::from_str(&raw)).transpose()?;
        out.push(BackupPruneJob {
            id,
            schedule_id,
            repository_id,
            target,
            stale_snapshot_ids: parse_snapshot_id_list(&stale_raw)?,
            retained_snapshot_ids: parse_snapshot_id_list(&retained_raw)?,
            plan,
        });
    }
    Ok(out)
}
pub fn defer_backup_prune_job(config: &Config, job_id: &str, detail: &str, now: i64) -> Result<()> {
    let conn = db::open(&config.db)?;
    let changed = conn.execute(
        "UPDATE backup_prune_jobs SET detail=?,retry_at=?,updated=? WHERE id=? AND state IN ('queued','planned')",
        params![detail.chars().take(512).collect::<String>(), now + 60, now, job_id],
    )?;
    if changed != 1 {
        bail!("backup-prune-job-not-active")
    }
    Ok(())
}
pub fn complete_backup_prune(
    config: &Config,
    job: &BackupPruneJob,
    protected_snapshot_ids: &[String],
    detail: &str,
    now: i64,
) -> Result<usize> {
    let protected = protected_snapshot_ids.iter().collect::<BTreeSet<_>>();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let state: Option<String> =
        tx.query_row("SELECT state FROM backup_prune_jobs WHERE id=?", params![job.id], |row| row.get(0)).optional()?;
    let Some(state) = state else { bail!("backup-prune-job-not-found") };
    if state == "complete" {
        tx.commit()?;
        return Ok(0);
    }
    if state != "planned" || job.plan.is_none() {
        bail!("backup-prune-job-not-planned")
    };
    let mut changed = 0usize;
    for snapshot_id in &job.stale_snapshot_ids {
        if protected.contains(snapshot_id) {
            continue;
        }
        changed+=tx.execute("UPDATE backup_runs SET pruned=1,prune_detail=? WHERE schedule_id=? AND repository_id=? AND snapshot_id=? AND state IN ('succeeded','failed') AND pruned=0",params![detail.chars().take(512).collect::<String>(),job.schedule_id,job.repository_id,snapshot_id])?;
    }
    tx.execute(
        "UPDATE backup_prune_jobs SET state='complete',detail=?,updated=? WHERE id=?",
        params![detail.chars().take(512).collect::<String>(), now, job.id],
    )?;
    tx.commit()?;
    Ok(changed)
}
pub fn record_backup_prune_job_error(config: &Config, job_id: &str, detail: &str, now: i64) -> Result<()> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let row: Option<(i64, Option<String>)> = tx
        .query_row(
            "SELECT attempts,plan_json FROM backup_prune_jobs WHERE id=? AND state IN ('queued','planned')",
            params![job_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((attempts, plan_json)) = row else {
        tx.commit()?;
        return Ok(());
    };
    let next_attempt = attempts + 1;
    let failed = next_attempt >= 10;
    let backoff = (60i64.saturating_mul(1i64 << next_attempt.min(6) as u32)).min(3600);
    let state = if failed {
        "failed"
    } else if plan_json.is_some() {
        "planned"
    } else {
        "queued"
    };
    tx.execute("UPDATE backup_prune_jobs SET state=?,detail=?,attempts=?,retry_at=?,updated=? WHERE id=? AND state IN ('queued','planned')",params![state,detail.chars().take(512).collect::<String>(),next_attempt,now+backoff,now,job_id])?;
    tx.commit()?;
    Ok(())
}
/// What the schedules need before the due ones are looked up.
pub fn prepare_backup_schedules(config: &Config, now: i64) -> Result<()> {
    let mut conn = db::open(&config.db)?;
    recover_expired_backup_runs(&mut conn, now)?;
    // Backups that are already set up must run even if a new one cannot be added.
    if let Err(error) = cover_new_backup_sources(config, &mut conn, now) {
        eprintln!("backup plan could not take in new parts: {error:#}")
    }
    Ok(())
}
fn recover_expired_backup_runs(conn: &mut Connection, now: i64) -> Result<usize> {
    let tx = conn.transaction()?;
    let rows = {
        let mut statement=tx.prepare("SELECT id,schedule_id FROM backup_runs WHERE state='running' AND owner IS NOT NULL AND lease_expires IS NOT NULL AND lease_expires<=?")?;
        statement
            .query_map(params![now], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut changed = 0usize;
    for (run_id, schedule_id) in rows {
        changed+=tx.execute("UPDATE backup_runs SET detail='backup-run-interrupted',owner=NULL,lease_expires=NULL WHERE id=? AND state='running'",params![run_id])?;
        if let Some(schedule_id) = schedule_id {
            tx.execute("UPDATE backup_schedules SET last_state='interrupted' WHERE id=?", params![schedule_id])?;
        }
    }
    tx.commit()?;
    Ok(changed)
}

#[cfg(test)]
mod backup_catalog_tests {
    use super::*;

    #[test]
    fn qa11_concurrent_drills_only_enqueue_once() {
        let (_d, c, u, t, _, s) = qa11_seed();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
        let handles = (0..4)
            .map(|_| {
                let c = c.clone();
                let u = u.clone();
                let t = t.clone();
                let s = s.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    backup_drill_request(&c, &u, &t, &s).unwrap()["id"].as_str().unwrap().to_owned()
                })
            })
            .collect::<Vec<_>>();
        let ids = handles.into_iter().map(|h| h.join().unwrap()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(ids.len(), 1);
        let q = db::open(&c.db).unwrap();
        let n: i64 =
            q.query_row("SELECT count(*) FROM audit_log WHERE action='backup.drill.queued'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }
    #[test]
    fn qa11_pruned_snapshot_cannot_start_drill() {
        let (_d, c, u, t, _, s) = qa11_seed();
        db::open(&c.db).unwrap().execute("UPDATE backup_runs SET pruned=1", []).unwrap();
        assert!(backup_drill_request(&c, &u, &t, &s).is_err());
        assert!(backup_drill_list(&c).unwrap().is_empty());
    }
    #[test]
    fn qa11_finished_drill_can_be_requested_again() {
        let (_d, c, u, t, _, s) = qa11_seed();
        let first = backup_drill_request(&c, &u, &t, &s).unwrap();
        db::open(&c.db).unwrap().execute("UPDATE backup_restore_drills SET state='failed'", []).unwrap();
        let second = backup_drill_request(&c, &u, &t, &s).unwrap();
        assert_ne!(first["id"], second["id"]);
    }
    fn qa11_seed() -> (tempfile::TempDir, Config, SessionUser, String, String, String) {
        let (dir, config, user, target) = setup();
        let schedule = backup_create(&config, &user, "home", &target, 3600, 2).unwrap();
        let id = schedule["id"].as_str().unwrap().to_owned();
        backup_run_now(&config, &user, &id).unwrap();
        let now = auth::now();
        let due = due_backups(&config, now + 1).unwrap().into_iter().find(|v| v.id == id).unwrap();
        let run = claim_backup_run(&config, &due, "qa11", now + 1, 300).unwrap().unwrap();
        finish_backup_run(&config, &run, "succeeded", "", Some(1), Some(7), Some(3), now + 2).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE backup_runs SET started=?,finished=? WHERE id=?", params![now - 20, now - 10, run.run_id])
            .unwrap();
        drop(conn);
        (dir, config, user, target, id, run.snapshot_id)
    }
    #[test]
    fn qa11_repeated_drill_reuses_pending_request() {
        let (_d, c, u, t, _, s) = qa11_seed();
        let a = backup_drill_request(&c, &u, &t, &s).unwrap();
        let b = backup_drill_request(&c, &u, &t, &s).unwrap();
        assert_eq!(a["id"], b["id"]);
        assert_eq!(backup_drill_list(&c).unwrap().len(), 1);
    }
    #[test]
    fn qa11_failed_drill_audit_rolls_back_request() {
        let (_d, c, u, t, _, s) = qa11_seed();
        let conn = db::open(&c.db).unwrap();
        conn.execute_batch("CREATE TRIGGER qa11_fail_audit BEFORE INSERT ON audit_log WHEN NEW.action='backup.drill.queued' BEGIN SELECT RAISE(ABORT,'synthetic-audit-unavailable'); END;").unwrap();
        drop(conn);
        assert!(backup_drill_request(&c, &u, &t, &s).is_err());
        assert!(backup_drill_list(&c).unwrap().is_empty());
    }
    #[test]
    fn qa11_failed_restore_audit_rolls_back_request() {
        let (_d, c, u, t, _, s) = qa11_seed();
        let conn = db::open(&c.db).unwrap();
        conn.execute_batch("CREATE TRIGGER qa11_fail_audit BEFORE INSERT ON audit_log WHEN NEW.action='backup.restore.verify' BEGIN SELECT RAISE(ABORT,'synthetic-audit-unavailable'); END;").unwrap();
        drop(conn);
        assert!(restore_request(&c, &u, &t, &s, "verify").is_err());
        assert!(restore_list(&c).unwrap().is_empty());
    }
    #[test]
    fn qa11_nonadmin_cannot_queue_drill_from_domain_api() {
        let (_d, c, mut u, t, _, s) = qa11_seed();
        u.role = "user".into();
        assert!(backup_drill_request(&c, &u, &t, &s).is_err());
    }
    #[test]
    fn qa11_readiness_excludes_pruned_backups() {
        let (_d, c, _, _, _, _) = qa11_seed();
        db::open(&c.db).unwrap().execute("UPDATE backup_runs SET pruned=1", []).unwrap();
        let v = crate::operations::readiness(&c).unwrap();
        assert_eq!(v["backups"]["stale"], 1);
        assert!(v["backups"]["last_success"].is_null());
    }
    #[test]
    fn qa11_readiness_excludes_wrong_repository() {
        let (_d, c, _, _, _, _) = qa11_seed();
        db::open(&c.db).unwrap().execute("UPDATE backup_runs SET repository_id='different-repository'", []).unwrap();
        let v = crate::operations::readiness(&c).unwrap();
        assert_eq!(v["backups"]["stale"], 1);
        assert!(v["backups"]["last_success"].is_null());
    }
    #[test]
    fn qa11_successful_backup_is_not_a_restore_drill() {
        let (_d, c, _, _, _, _) = qa11_seed();
        let v = crate::operations::readiness(&c).unwrap();
        assert_eq!(v["backups"]["unverified"], 1);
    }

    use std::{net::IpAddr, sync::Arc};

    fn config(root: &Path) -> Config {
        Config {
            root: root.to_path_buf(),
            db: root.join(".shnas.db"),
            static_root: root.join("web"),
            host: "127.0.0.1".parse::<IpAddr>().unwrap(),
            port: 0,
            secret: Arc::new(b"phase3-test-secret".to_vec()),
            session_ttl: 3600,
            device_ttl: 86400,
            max_upload: 1024 * 1024,
            default_quota_admin: 0,
            default_quota_user: 0,
            total_quota_bytes: 0,
            trusted_proxies: Arc::new(Vec::new()),
            bootstrap_token: Arc::new(String::new()),
            totp_keyring: Arc::new(String::new()),
            totp_active_version: 1,
            password_max_age: 0,
            trash_ttl_days: 30,
            version_keep: 10,
            version_ttl_days: 90,
            shared_ttl_max: 86400,
            shared_ttl_default: 1800,
            upload_publish_attempts: 8,
            upload_public_base: Arc::new(String::new()),
            share_unlock_ttl: 1800,
            share_rate_limit: 5,
            share_failed_max_keys: 100,
            oidc: None,
            ldap: None,
        }
    }
    fn setup() -> (tempfile::TempDir, Config, SessionUser, String) {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let root = temporary.path().join("data");
        fs::create_dir(&root).expect("data root");
        let config = config(&root);
        db::initialize(&config).expect("initialize v47 database");
        let conn = db::open(&config.db).expect("db");
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('user-1','phase3-admin','admin','x',0,'active',1)",[]).expect("user");
        conn.execute("INSERT INTO team_folders(id,name,storage,created,created_by,quota_bytes) VALUES('team-1','Phase3 Team','team-storage',1,'user-1',0)",[]).expect("team folder");
        drop(conn);
        fs::create_dir_all(root.join("homes/user-1")).expect("home");
        fs::create_dir_all(root.join("shared")).expect("shared");
        fs::create_dir_all(root.join("teams/team-storage")).expect("team storage");
        fs::write(root.join("homes/user-1/data.txt"), b"catalog").expect("home file");
        let user = load_user(&config, "user-1").expect("session user");
        let target = temporary.path().join("backup-target");
        let target = format!("file://{}", target.display());
        (temporary, config, user, target)
    }

    #[test]
    fn admin_can_schedule_system_state_without_user_payload_scope() {
        let (_temporary, config, user, target) = setup();
        assert!(!config.root.join(".vaults").exists());
        let created = backup_create(&config, &user, "system", &target, 86400, 7).expect("system schedule");
        assert_eq!(created["scope"], "system");
        assert_eq!(created["source_owner_id"], user.id);
        assert_eq!(backup_scope_root(&config, &user.id, "system").unwrap(), config.root);
        let vaults = backup_create(&config, &user, "vaults", &target, 86400, 7).expect("vault schedule");
        assert_eq!(vaults["scope"], "vaults");
        assert_eq!(backup_scope_root(&config, &user.id, "vaults").unwrap(), config.root.join(".vaults"));
        let listed = backup_list(&config).unwrap();
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().any(|row| row["scope"] == "system"));
        assert!(listed.iter().any(|row| row["scope"] == "vaults"));
        assert_eq!(
            restore_scope_root(&config, &user.id, "system").unwrap_err().to_string(),
            "system-restore-requires-recovery-mode"
        );
        assert_eq!(
            restore_scope_root(&config, &user.id, "vaults").unwrap_err().to_string(),
            "system-restore-requires-recovery-mode"
        );
    }

    #[test]
    fn backup_catalog_claims_runs_preserves_history_and_builds_retention_sets() {
        let (_temporary, config, user, target) = setup();
        assert_eq!(
            backup_create(&config, &user, "home", &target, MAX_BACKUP_INTERVAL_SECONDS + 1, 2).unwrap_err().to_string(),
            "invalid-backup-interval"
        );
        assert!(backup_list(&config).unwrap().is_empty(), "invalid interval must not create a schedule");
        let created = backup_create(&config, &user, "home", &target, 3600, 2).expect("schedule");
        let schedule_id = created["id"].as_str().unwrap().to_owned();
        let repository_id = created["repository_id"].as_str().unwrap().to_owned();
        assert!(repository_id.starts_with("repo-"));
        assert_eq!(backup_scope_root(&config, &user.id, "home").unwrap(), config.root.join("homes/user-1"));
        let base = auth::now();
        let mut snapshots = Vec::new();
        for index in 0..3i64 {
            backup_run_now(&config, &user, &schedule_id).expect("run now");
            let now = base + 10 + index;
            let due = due_backups(&config, now)
                .expect("due")
                .into_iter()
                .find(|item| item.id == schedule_id)
                .expect("due schedule");
            let run = claim_backup_run(&config, &due, "worker-a", now, 300).expect("claim").expect("claimed run");
            assert!(claim_backup_run(&config, &due, "worker-b", now, 300).expect("duplicate claim").is_none());
            assert!(heartbeat_backup_run(&config, &run.run_id, "worker-a", 300).expect("heartbeat"));
            finish_backup_run(&config, &run, "succeeded", "", Some(1), Some(7), Some(3), now + 1).expect("finish");
            snapshots.push(run.snapshot_id);
        }
        let (stale, retained) = backup_retention_sets(&config, &schedule_id).expect("retention sets");
        assert_eq!(stale.len(), 1);
        assert_eq!(retained.len(), 2);
        assert!(retained.contains(snapshots.last().unwrap()));
        let plan = json!({"v":1,"repository":repository_id,"stale_snapshot_ids":stale,"retained_snapshot_ids":retained,"deletable_chunks":[],"plan_hash":"test"});
        let prune_id =
            enqueue_backup_prune(&config, &schedule_id, &repository_id, &target, &stale, &retained, &plan, base + 20)
                .expect("enqueue prune");
        let pending = pending_backup_prunes(&config, base + 20).expect("pending prune");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, prune_id);
        record_backup_prune_job_error(&config, &prune_id, "temporary", base + 20).expect("prune backoff");
        assert!(pending_backup_prunes(&config, base + 21).unwrap().is_empty());
        let retry = pending_backup_prunes(&config, base + 1000).unwrap();
        assert_eq!(retry.len(), 1);
        assert_eq!(
            complete_backup_prune(&config, &retry[0], &[], "retention", base + 1001).expect("complete prune"),
            1
        );
        assert!(pending_backup_prunes(&config, base + 1001).unwrap().is_empty());
        let conn = db::open(&config.db).unwrap();
        let run_count: i64 = conn
            .query_row("SELECT count(*) FROM backup_runs WHERE schedule_id=?", params![schedule_id], |row| row.get(0))
            .unwrap();
        assert_eq!(run_count, 3);
        let prune_state: String = conn
            .query_row("SELECT state FROM backup_prune_jobs WHERE id=?", params![prune_id], |row| row.get(0))
            .unwrap();
        assert_eq!(prune_state, "complete");
        drop(conn);
        let request = restore_request(&config, &user, &target, snapshots.last().unwrap(), "verify")
            .expect("catalog restore request");
        assert_eq!(request["repository_id"], repository_id);
        assert_eq!(request["scope"], "home");
        backup_run_now(&config, &user, &schedule_id).expect("expired run now");
        let due = due_backups(&config, base + 100).unwrap().into_iter().find(|item| item.id == schedule_id).unwrap();
        let interrupted = claim_backup_run(&config, &due, "worker-dead", base + 100, 60).unwrap().unwrap();
        let interrupted_snapshot = interrupted.snapshot_id.clone();
        assert_eq!(
            recover_expired_backup_runs(&mut db::open(&config.db).unwrap(), base + 161).expect("recover expired"),
            1
        );
        let conn = db::open(&config.db).unwrap();
        let (interrupted_state, interrupted_owner, interrupted_lease): (String, Option<String>, Option<i64>) = conn
            .query_row(
                "SELECT state,owner,lease_expires FROM backup_runs WHERE id=?",
                params![interrupted.run_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(interrupted_state, "running");
        assert!(interrupted_owner.is_none() && interrupted_lease.is_none());
        drop(conn);
        let retry_due = due_backups(&config, base + 162)
            .unwrap()
            .into_iter()
            .find(|item| item.id == schedule_id)
            .expect("retryable run makes schedule due");
        let resumed =
            claim_backup_run(&config, &retry_due, "worker-resume", base + 162, 300).unwrap().expect("resume same run");
        assert_eq!(resumed.run_id, interrupted.run_id);
        assert_eq!(resumed.snapshot_id, interrupted_snapshot);
        finish_backup_run(&config, &resumed, "failed", "synthetic-stop", None, None, None, base + 163)
            .expect("finish resumed run");
        backup_delete(&config, &user, &schedule_id).expect("soft delete");
        assert!(backup_list(&config).unwrap().is_empty());
        assert!(due_backups(&config, base + 10_000).unwrap().is_empty());
        let conn = db::open(&config.db).unwrap();
        let remaining: i64 = conn
            .query_row("SELECT count(*) FROM backup_runs WHERE schedule_id=?", params![schedule_id], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining, 4, "soft deleting a schedule must preserve the run catalog");
    }

    #[test]
    fn backup_restore_drill_catalog_recovers_claims_and_records_rpo_rto() {
        let (_temporary, config, user, target) = setup();
        let created = backup_create(&config, &user, "home", &target, 3600, 2).unwrap();
        let schedule_id = created["id"].as_str().unwrap().to_owned();
        let base = auth::now();
        backup_run_now(&config, &user, &schedule_id).unwrap();
        let due = due_backups(&config, base + 1).unwrap().into_iter().find(|item| item.id == schedule_id).unwrap();
        let run = claim_backup_run(&config, &due, "backup-worker", base + 1, 300).unwrap().unwrap();
        let snapshot_id = run.snapshot_id.clone();
        finish_backup_run(&config, &run, "succeeded", "", Some(3), Some(21), Some(3), base + 2).unwrap();
        let request = backup_drill_request(&config, &user, &target, &snapshot_id).expect("queue drill");
        let drill_id = request["id"].as_str().unwrap().to_owned();
        let first = claim_backup_restore_drill(&config, "drill-worker-a", base + 10).unwrap().expect("claim drill");
        assert_eq!(first.id, drill_id);
        assert_eq!(first.snapshot_id, snapshot_id);
        assert_eq!(
            recover_backup_restore_drills(&config, base + 11).unwrap(),
            1,
            "crashed drill must become retryable"
        );
        let resumed = claim_backup_restore_drill(&config, "drill-worker-b", base + 12).unwrap().expect("reclaim drill");
        assert_eq!(resumed.id, drill_id);
        finish_backup_restore_drill(
            &config,
            &drill_id,
            "drill-worker-b",
            "succeeded",
            "isolated-restore-ok",
            Some(3),
            Some(21),
            Some(3),
            Some(10),
            Some(20),
            Some(30),
            Some(50),
            base + 13,
        )
        .unwrap();
        let rows = backup_drill_list(&config).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["state"], "succeeded");
        assert_eq!(rows[0]["rpo_seconds"], 10);
        assert_eq!(rows[0]["verify_ms"], 20);
        assert_eq!(rows[0]["restore_ms"], 30);
        assert_eq!(rows[0]["rto_ms"], 50);
        assert!(claim_backup_restore_drill(&config, "drill-worker-c", base + 14).unwrap().is_none());
    }

    #[test]
    fn durable_prune_request_retries_plan_and_failed_run_cleanup_marks_catalog() {
        let (_temporary, config, user, target) = setup();
        let created = backup_create(&config, &user, "home", &target, 3600, 2).expect("schedule");
        let schedule_id = created["id"].as_str().unwrap().to_owned();
        let repository_id = created["repository_id"].as_str().unwrap().to_owned();
        let base = auth::now();
        backup_run_now(&config, &user, &schedule_id).unwrap();
        let due = due_backups(&config, base + 10).unwrap().into_iter().find(|item| item.id == schedule_id).unwrap();
        let run = claim_backup_run(&config, &due, "worker", base + 10, 300).unwrap().unwrap();
        finish_backup_run(&config, &run, "failed", "synthetic", None, None, None, base + 11).unwrap();
        let stale = vec![run.snapshot_id.clone()];
        let first =
            enqueue_backup_prune_request(&config, &schedule_id, &repository_id, &target, &stale, &[], base + 20)
                .unwrap();
        let duplicate =
            enqueue_backup_prune_request(&config, &schedule_id, &repository_id, &target, &stale, &[], base + 21)
                .unwrap();
        assert_eq!(duplicate, first, "identical durable prune requests must deduplicate");
        let pending = pending_backup_prunes(&config, base + 21).unwrap();
        assert_eq!(pending.len(), 1);
        assert!(pending[0].plan.is_none(), "request must be durable before target-dependent plan generation");
        record_backup_prune_job_error(&config, &first, "target-temporarily-unavailable", base + 21).unwrap();
        assert!(
            pending_backup_prunes(&config, base + 22).unwrap().is_empty(),
            "plan generation failure must honor retry backoff"
        );
        let retry = pending_backup_prunes(&config, base + 1000).unwrap();
        assert_eq!(retry.len(), 1);
        assert!(retry[0].plan.is_none(), "failed plan generation must remain a queued request");
        let plan1 = json!({"v":1,"repository":repository_id,"stale_snapshot_ids":stale,"retained_snapshot_ids":[],"deletable_chunks":[],"plan_hash":"one"});
        persist_backup_prune_plan(&config, &first, &plan1, base + 1000).unwrap();
        let planned = pending_backup_prunes(&config, base + 1000).unwrap();
        assert_eq!(planned.len(), 1);
        assert_eq!(planned[0].plan.as_ref(), Some(&plan1));
        let retained2 = vec!["future-retained".to_owned()];
        let plan2 = json!({"v":1,"repository":repository_id,"stale_snapshot_ids":stale,"retained_snapshot_ids":retained2,"deletable_chunks":[],"plan_hash":"two"});
        let second = enqueue_backup_prune(
            &config,
            &schedule_id,
            &repository_id,
            &target,
            &stale,
            &retained2,
            &plan2,
            base + 1001,
        )
        .unwrap();
        assert_ne!(second, first, "distinct stale/retained requests must coexist for one schedule");
        let pending = pending_backup_prunes(&config, base + 1001).unwrap();
        assert_eq!(pending.len(), 2);
        let first_job = pending.iter().find(|job| job.id == first).unwrap();
        assert_eq!(complete_backup_prune(&config, first_job, &[], "failed-run-cleanup", base + 1002).unwrap(), 1);
        let conn = db::open(&config.db).unwrap();
        let pruned: i64 =
            conn.query_row("SELECT pruned FROM backup_runs WHERE id=?", params![run.run_id], |row| row.get(0)).unwrap();
        assert_eq!(pruned, 1, "failed run must be cataloged as pruned after its repository objects are removed");
    }

    #[test]
    fn locked_snapshot_blocks_delete_and_prune_and_only_extends() {
        let (_temporary, config, user, _target) = setup();
        let manual = create(&config, &user, "home", "manual").expect("manual snapshot");
        let id = manual["id"].as_str().unwrap().to_owned();
        assert_eq!(lock(&config, &user, &id, 0).unwrap_err().to_string(), "invalid-snapshot-lock");
        assert_eq!(lock(&config, &user, &id, MAX_LOCK_DAYS + 1).unwrap_err().to_string(), "invalid-snapshot-lock");
        let locked = lock(&config, &user, &id, 7).expect("lock");
        let until = locked["locked_until"].as_i64().unwrap();
        assert!(until > auth::now());
        assert_eq!(delete(&config, &user, &id).unwrap_err().to_string(), "snapshot-locked");
        assert_eq!(lock(&config, &user, &id, 1).unwrap_err().to_string(), "snapshot-lock-shorten");
        assert!(lock(&config, &user, &id, 30).expect("extend")["locked_until"].as_i64().unwrap() > until);
        let listed = list(&config, &user, Some("home")).unwrap();
        assert!(listed.iter().any(|row| row["id"] == id.as_str() && row["locked_until"].as_i64().unwrap() > until));
        let mut autos = Vec::new();
        for index in 0..3 {
            let created = create(&config, &user, "home", &format!("auto {index}")).unwrap();
            autos.push(created["id"].as_str().unwrap().to_owned());
        }
        let conn = db::open(&config.db).unwrap();
        for (offset, auto) in autos.iter().enumerate() {
            conn.execute("UPDATE snapshots SET created=? WHERE id=?", params![1_000 + offset as i64, auto]).unwrap();
        }
        conn.execute("UPDATE snapshots SET locked_until=? WHERE id=?", params![auth::now() + 3600, autos[0]]).unwrap();
        drop(conn);
        assert_eq!(
            prune_auto(&config, &user.id, "home", 1).unwrap(),
            1,
            "only the unlocked stale auto snapshot is pruned"
        );
        let remaining = list(&config, &user, Some("home"))
            .unwrap()
            .into_iter()
            .map(|row| row["id"].as_str().unwrap().to_owned())
            .collect::<BTreeSet<_>>();
        assert!(remaining.contains(&autos[0]) && remaining.contains(&autos[2]) && !remaining.contains(&autos[1]));
        assert!(remaining.contains(&id), "manual snapshots are never auto-pruned");
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE snapshots SET locked_until=? WHERE id=?", params![auth::now() - 1, id]).unwrap();
        drop(conn);
        delete(&config, &user, &id).expect("expired lock allows delete");
    }

    #[test]
    fn schedule_lock_window_must_fit_inside_keep_count() {
        let (_temporary, config, user, _target) = setup();
        assert_eq!(
            upsert_schedule(&config, &user, "home", 3600, 7, true, 1).unwrap_err().to_string(),
            "snapshot-lock-exceeds-keep"
        );
        assert_eq!(
            upsert_schedule(&config, &user, "home", 86400, 7, true, MAX_LOCK_DAYS + 1).unwrap_err().to_string(),
            "invalid-snapshot-lock"
        );
        let saved = upsert_schedule(&config, &user, "home", 86400, 7, true, 7).expect("seven daily locked");
        assert_eq!(saved["lock_days"], 7);
        assert_eq!(schedules(&config, &user).unwrap()[0]["lock_days"], 7);
        let due = DueSnapshot {
            id: saved["id"].as_str().unwrap().to_owned(),
            owner: user.id.clone(),
            scope: "home".into(),
            interval: 86400,
            keep: 7,
            lock_days: 7,
        };
        let ran = run_schedule(&config, &due, auth::now()).expect("run");
        let sid = ran["snapshot_id"].as_str().unwrap();
        assert!(locked_until(&config, sid).unwrap() > auth::now() + 6 * 86_400);
        assert_eq!(delete(&config, &user, sid).unwrap_err().to_string(), "snapshot-locked");
    }

    #[test]
    fn active_restore_and_drill_pin_snapshots_outside_keep_count() {
        let (_temporary, config, user, target) = setup();
        let created = backup_create(&config, &user, "home", &target, 3600, 1).expect("schedule");
        let schedule_id = created["id"].as_str().unwrap().to_owned();
        let base = auth::now();
        let mut snapshots = Vec::new();
        for index in 0..3i64 {
            backup_run_now(&config, &user, &schedule_id).unwrap();
            let now = base + 10 + index;
            let due = due_backups(&config, now).unwrap().into_iter().find(|item| item.id == schedule_id).unwrap();
            let run = claim_backup_run(&config, &due, "worker", now, 300).unwrap().unwrap();
            snapshots.push(run.snapshot_id.clone());
            finish_backup_run(&config, &run, "succeeded", "", Some(1), Some(1), Some(3), now + 1).unwrap();
        }
        let (stale, retained) = backup_retention_sets(&config, &schedule_id).unwrap();
        assert_eq!(stale.len(), 2);
        assert_eq!(retained, vec![snapshots[2].clone()]);
        let restore = restore_request(&config, &user, &target, &snapshots[0], "verify").expect("queue restore pin");
        let drill = backup_drill_request(&config, &user, &target, &snapshots[1]).expect("queue drill pin");
        let pins = backup_pinned_snapshot_ids(&config, &schedule_id).unwrap().into_iter().collect::<BTreeSet<_>>();
        assert_eq!(pins, BTreeSet::from([snapshots[0].clone(), snapshots[1].clone()]));
        let (stale, retained) = backup_retention_sets(&config, &schedule_id).unwrap();
        assert!(stale.is_empty(), "active restore/drill snapshots must not enter retention stale set");
        assert_eq!(retained.len(), 3);
        let conn = db::open(&config.db).unwrap();
        conn.execute(
            "UPDATE restore_requests SET state='succeeded' WHERE id=?",
            params![restore["id"].as_str().unwrap()],
        )
        .unwrap();
        conn.execute(
            "UPDATE backup_restore_drills SET state='succeeded' WHERE id=?",
            params![drill["id"].as_str().unwrap()],
        )
        .unwrap();
        drop(conn);
        assert!(backup_pinned_snapshot_ids(&config, &schedule_id).unwrap().is_empty());
        let (stale, retained) = backup_retention_sets(&config, &schedule_id).unwrap();
        assert_eq!(stale, vec![snapshots[1].clone(), snapshots[0].clone()]);
        assert_eq!(retained, vec![snapshots[2].clone()]);
    }

    #[test]
    fn complete_prune_preserves_protected_catalog_run() {
        let (_temporary, config, user, target) = setup();
        let created = backup_create(&config, &user, "home", &target, 3600, 2).expect("schedule");
        let schedule_id = created["id"].as_str().unwrap().to_owned();
        let repository_id = created["repository_id"].as_str().unwrap().to_owned();
        let base = auth::now();
        for index in 0..3i64 {
            backup_run_now(&config, &user, &schedule_id).unwrap();
            let now = base + 10 + index;
            let due = due_backups(&config, now).unwrap().into_iter().find(|item| item.id == schedule_id).unwrap();
            let run = claim_backup_run(&config, &due, "worker", now, 300).unwrap().unwrap();
            finish_backup_run(&config, &run, "succeeded", "", Some(1), Some(1), Some(3), now + 1).unwrap();
        }
        let (stale, retained) = backup_retention_sets(&config, &schedule_id).unwrap();
        assert_eq!(stale.len(), 1);
        let plan = json!({"v":1,"repository":repository_id,"stale_snapshot_ids":stale,"retained_snapshot_ids":retained,"deletable_chunks":[],"plan_hash":"test"});
        let prune_id =
            enqueue_backup_prune(&config, &schedule_id, &repository_id, &target, &stale, &retained, &plan, base + 20)
                .unwrap();
        let pending = pending_backup_prunes(&config, base + 20).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, prune_id);
        let protected = vec![stale[0].clone()];
        assert_eq!(
            complete_backup_prune(&config, &pending[0], &protected, "protected-by-current-retention", base + 21)
                .unwrap(),
            0
        );
        let conn = db::open(&config.db).unwrap();
        let pruned: i64 = conn
            .query_row(
                "SELECT pruned FROM backup_runs WHERE schedule_id=? AND snapshot_id=?",
                params![schedule_id, stale[0]],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pruned, 0, "object-level protection must also preserve the catalog row");
        let state: String = conn
            .query_row("SELECT state FROM backup_prune_jobs WHERE id=?", params![prune_id], |row| row.get(0))
            .unwrap();
        assert_eq!(state, "complete");
    }

    #[test]
    fn shared_backup_logical_metadata_reconciles_idempotently() {
        let (_temporary, config, _user, _target) = setup();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('user-2','phase3-user2','user','x',0,'active',1)",[]).unwrap();
        for (path, owner) in [("visible.txt", "user-1"), ("stale.txt", "user-1")] {
            conn.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,1)", params![path, owner])
                .unwrap();
        }
        drop(conn);
        let manifest = json!({"version":3,"directories":[{"path":"folder"}],"files":[{"path":"visible.txt"},{"path":"folder/item.txt"}],"logical_metadata":{"shared_owners_complete":true,"shared_owners":{"visible.txt":"user-2","folder":"deleted-user","folder/item.txt":"user-2"}}});
        validate_backup_logical_metadata("shared", &manifest).expect("drill-safe logical metadata validation");
        let mut malformed = manifest.clone();
        malformed["logical_metadata"]["shared_owners"]["outside.txt"] = json!("user-2");
        assert_eq!(
            validate_backup_logical_metadata("shared", &malformed).unwrap_err().to_string(),
            "invalid-backup-logical-metadata"
        );
        reconcile_backup_logical_metadata(&config, Some("user-1"), "shared", &manifest)
            .expect("reconcile shared owners");
        reconcile_backup_logical_metadata(&config, Some("user-1"), "shared", &manifest).expect("idempotent reconcile");
        let conn = db::open(&config.db).unwrap();
        let rows = {
            let mut statement = conn.prepare("SELECT path,owner_id FROM shared_path_owners ORDER BY path").unwrap();
            statement
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        assert_eq!(
            rows,
            vec![
                ("folder".to_owned(), "user-1".to_owned()),
                ("folder/item.txt".to_owned(), "user-2".to_owned()),
                ("visible.txt".to_owned(), "user-2".to_owned())
            ]
        );
        drop(conn);
        let error = reconcile_backup_logical_metadata(&config, None, "shared", &manifest)
            .expect_err("missing fallback actor must fail closed");
        assert_eq!(error.to_string(), "backup-restore-actor-unavailable");
    }

    #[test]
    fn legacy_shared_backup_owner_fallback_preserves_existing_and_assigns_new_paths() {
        let (_temporary, config, _user, _target) = setup();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('user-2','phase3-user2','user','x',0,'active',1)",[]).unwrap();
        conn.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES('legacy/file.txt','user-2',1)", [])
            .unwrap();
        conn.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES('stale.txt','user-1',1)", [])
            .unwrap();
        drop(conn);
        let manifest = json!({"version":2,"files":[{"path":"legacy/file.txt","chunks":[]}]});
        reconcile_backup_logical_metadata(&config, Some("user-1"), "shared", &manifest).expect("legacy reconcile");
        let conn = db::open(&config.db).unwrap();
        let rows = {
            let mut statement = conn.prepare("SELECT path,owner_id FROM shared_path_owners ORDER BY path").unwrap();
            statement
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        assert_eq!(
            rows,
            vec![("legacy".to_owned(), "user-1".to_owned()), ("legacy/file.txt".to_owned(), "user-2".to_owned())]
        );
    }

    #[test]
    fn admin_can_schedule_other_user_home_and_ungranted_team() {
        let (_temporary, config, _user, target) = setup();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('admin-2','phase3-admin2','admin','x',0,'active',1)",[]).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('user-3','phase3-user3','user','x',0,'active',1)",[]).unwrap();
        drop(conn);
        fs::create_dir_all(config.root.join("homes/user-3")).unwrap();
        fs::write(config.root.join("homes/user-3/data.txt"), b"other-home").unwrap();
        let admin = load_user(&config, "admin-2").unwrap();
        let home =
            backup_create(&config, &admin, "home:user-3", &target, 3600, 2).expect("admin schedules another user home");
        assert_eq!(home["scope"], "home");
        assert_eq!(home["source_owner_id"], "user-3");
        let home_id = home["id"].as_str().unwrap();
        backup_run_now(&config, &admin, home_id).unwrap();
        let base = auth::now();
        let due = due_backups(&config, base + 1).unwrap().into_iter().find(|item| item.id == home_id).unwrap();
        assert_eq!(due.source_owner_id, "user-3");
        assert_eq!(
            backup_scope_root(&config, &due.source_owner_id, &due.scope).unwrap(),
            config.root.join("homes/user-3")
        );
        let run = claim_backup_run(&config, &due, "worker", base + 1, 300).unwrap().unwrap();
        assert_eq!(run.due.source_owner_id, "user-3");
        finish_backup_run(&config, &run, "failed", "synthetic", None, None, None, base + 2).unwrap();
        let team = backup_create(&config, &admin, "team:team-1", &target, 3600, 2)
            .expect("secondary admin schedules team without folder grant");
        assert_eq!(team["scope"], "team:team-1");
        assert_eq!(team["source_owner_id"], "admin-2");
        assert_eq!(
            backup_scope_root(&config, "admin-2", "team:team-1").unwrap(),
            config.root.join("teams/team-storage")
        );
    }

    #[test]
    fn folders_made_by_the_root_service_belong_to_the_data_owner() {
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let (_temporary, config, _admin, _target) = setup();
        let _ = fs::remove_dir_all(config.root.join(".snapshots"));
        let raw = CString::new(config.root.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::chown(raw.as_ptr(), 1000, 1000) }, 0);
        restore_journal_root(&config).unwrap();
        path_restore_journal_root(&config).unwrap();
        for name in ["", ".restore-journals", ".path-restore-journals"] {
            let meta = fs::metadata(config.root.join(".snapshots").join(name)).unwrap();
            assert_eq!((meta.uid(), meta.gid(), meta.mode() & 0o777), (1000, 1000, 0o770), "{name}");
        }
    }

    #[test]
    fn a_plan_for_the_whole_nas_takes_in_what_is_added_later() {
        let (_temporary, config, admin, target) = setup();
        fs::create_dir_all(config.root.join("shared")).unwrap();
        let now = auth::now() + 3600;
        let parts = || {
            let conn = db::open(&config.db).unwrap();
            let mut statement=conn.prepare("SELECT scope||'/'||source_owner_id FROM backup_schedules WHERE deleted=0 AND scope<>'system' AND scope<>'vaults' AND scope<>'shared' ORDER BY 1").unwrap();
            statement
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        let add = |sql: &str| {
            db::open(&config.db).unwrap().execute(sql, []).unwrap();
        };
        add(
            "INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('new-user','new','user','x',0,'active',1)",
        );
        add(
            "INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('old-user','old','user','x',0,'retired',1)",
        );
        add("INSERT INTO team_folders(id,name,storage,created) VALUES('team-new','Family','family',1)");
        for path in ["homes/new-user", "homes/old-user", "teams/family"] {
            fs::create_dir_all(config.root.join(path)).unwrap();
        }
        // Everybody but the administrator, whose home is scheduled below, and every team folder.
        let expected=db::open(&config.db).unwrap().query_row("SELECT (SELECT count(*) FROM users WHERE state IN ('active','password_change_required') AND guest=0)-1+(SELECT count(*) FROM team_folders)",[],|row|row.get::<_,i64>(0)).unwrap() as usize;
        for user in ["admin", "user-1", "user-2"] {
            fs::create_dir_all(config.root.join("homes").join(user)).unwrap();
        }
        // Single schedules are a choice of parts, not a plan for everything.
        for scope in ["home", "system", "vaults"] {
            backup_create(&config, &admin, scope, &target, 86400, 5).unwrap();
        }
        assert_eq!(cover_new_backup_sources(&config, &mut db::open(&config.db).unwrap(), now).unwrap(), 0);
        backup_create(&config, &admin, "shared", &target, 86400, 5).unwrap();
        assert_eq!(
            cover_new_backup_sources(&config, &mut db::open(&config.db).unwrap(), auth::now()).unwrap(),
            0,
            "the page may still be making the rest"
        );
        assert_eq!(cover_new_backup_sources(&config, &mut db::open(&config.db).unwrap(), now).unwrap(), expected);
        assert_eq!(cover_new_backup_sources(&config, &mut db::open(&config.db).unwrap(), now + 3600).unwrap(), 0);
        let covered = parts();
        for part in ["home/new-user".to_owned(), format!("home/{}", admin.id), format!("team:team-new/{}", admin.id)] {
            assert_eq!(covered.iter().filter(|known| **known == part).count(), 1, "{part} in {covered:?}");
        }
        assert!(!covered.contains(&"home/old-user".to_owned()));
        let due = due_backups(&config, now + 1).unwrap();
        let team = due.iter().find(|item| item.scope == "team:team-new").expect("starts right away");
        assert_eq!((team.target.as_str(), team.interval, team.keep), (target.as_str(), 86400, 5));
        // What an administrator removed or paused stays that way.
        backup_delete(&config, &admin, &team.id).unwrap();
        assert_eq!(cover_new_backup_sources(&config, &mut db::open(&config.db).unwrap(), now + 7200).unwrap(), 0);
        add("UPDATE backup_schedules SET enabled=0 WHERE scope='system'");
        add("INSERT INTO team_folders(id,name,storage,created) VALUES('team-two','Two','two',1)");
        fs::create_dir_all(config.root.join("teams/two")).unwrap();
        assert_eq!(cover_new_backup_sources(&config, &mut db::open(&config.db).unwrap(), now + 7200).unwrap(), 0);
        add("UPDATE backup_schedules SET enabled=1 WHERE scope='system'");
        assert_eq!(cover_new_backup_sources(&config, &mut db::open(&config.db).unwrap(), now + 7200).unwrap(), 1);
    }

    #[test]
    fn purged_home_backup_cannot_be_reenabled_or_queued() {
        let (_temporary, config, admin, target) = setup();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('user-3','phase3-user3','user','x',0,'active',1)",[]).unwrap();
        drop(conn);
        fs::create_dir_all(config.root.join("homes/user-3")).unwrap();
        let created = backup_create(&config, &admin, "home:user-3", &target, 3600, 2).unwrap();
        let id = created["id"].as_str().unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE backup_schedules SET enabled=0,last_state='source-owner-purged' WHERE id=?", params![id])
            .unwrap();
        conn.execute("DELETE FROM users WHERE id='user-3'", []).unwrap();
        drop(conn);
        assert_eq!(
            backup_toggle(&config, &admin, id, true).unwrap_err().to_string(),
            "backup-source-owner-unavailable"
        );
        let conn = db::open(&config.db).unwrap();
        let (enabled, state): (i64, String) = conn
            .query_row("SELECT enabled,last_state FROM backup_schedules WHERE id=?", params![id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!((enabled, state.as_str()), (0, "source-owner-purged"));
        conn.execute("UPDATE backup_schedules SET enabled=1,last_state='failed',next_run=123 WHERE id=?", params![id])
            .unwrap();
        drop(conn);
        assert_eq!(backup_run_now(&config, &admin, id).unwrap_err().to_string(), "backup-source-owner-unavailable");
        let conn = db::open(&config.db).unwrap();
        let next_run: i64 =
            conn.query_row("SELECT next_run FROM backup_schedules WHERE id=?", params![id], |row| row.get(0)).unwrap();
        assert_eq!(next_run, 123, "invalid source must not be queued");
    }

    #[test]
    fn restore_scope_resolution_survives_source_owner_deactivation() {
        let (_temporary, config, user, _target) = setup();
        assert_eq!(backup_scope_root(&config, &user.id, "home").unwrap(), config.root.join("homes/user-1"));
        assert_eq!(backup_scope_root(&config, &user.id, "shared").unwrap(), config.root.join("shared"));
        assert_eq!(
            backup_scope_root(&config, &user.id, "team:team-1").unwrap(),
            config.root.join("teams/team-storage")
        );
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE users SET state='disabled' WHERE id='user-1'", []).unwrap();
        drop(conn);
        let source_error = backup_scope_root(&config, &user.id, "home")
            .expect_err("disabled home source owner must not keep creating backups");
        assert_eq!(source_error.to_string(), "backup-source-owner-unavailable");
        assert_eq!(
            backup_scope_root(&config, &user.id, "shared").unwrap(),
            config.root.join("shared"),
            "shared schedule must not depend on the operator account remaining active"
        );
        assert_eq!(
            backup_scope_root(&config, &user.id, "team:team-1").unwrap(),
            config.root.join("teams/team-storage"),
            "team schedule must not depend on the operator account remaining active"
        );
        assert_eq!(restore_scope_root(&config, &user.id, "home").unwrap(), config.root.join("homes/user-1"));
        assert_eq!(restore_scope_root(&config, &user.id, "shared").unwrap(), config.root.join("shared"));
        assert_eq!(
            restore_scope_root(&config, &user.id, "team:team-1").unwrap(),
            config.root.join("teams/team-storage")
        );
    }

    #[test]
    fn expired_backup_run_reclaims_same_run_and_snapshot_ids() {
        let (_temporary, config, user, target) = setup();
        let created = backup_create(&config, &user, "home", &target, 3600, 2).expect("schedule");
        let schedule_id = created["id"].as_str().unwrap().to_owned();
        let base = auth::now();
        backup_run_now(&config, &user, &schedule_id).expect("run now");
        let due = due_backups(&config, base + 1).unwrap().into_iter().find(|item| item.id == schedule_id).expect("due");
        let first =
            claim_backup_run(&config, &due, "worker-before-crash", base + 1, 30).unwrap().expect("initial claim");
        let expected_run = first.run_id.clone();
        let expected_snapshot = first.snapshot_id.clone();
        assert_eq!(first.lease_expires, base + 61, "claim enforces the 60 second minimum lease");
        assert_eq!(
            recover_expired_backup_runs(&mut db::open(&config.db).unwrap(), base + 62).expect("recover expired"),
            1
        );
        let retry_due = due_backups(&config, base + 63)
            .unwrap()
            .into_iter()
            .find(|item| item.id == schedule_id)
            .expect("due after recovery");
        let resumed =
            claim_backup_run(&config, &retry_due, "worker-after-crash", base + 63, 300).unwrap().expect("reclaim");
        assert_eq!(resumed.run_id, expected_run, "crash recovery must not create a second run id");
        assert_eq!(resumed.snapshot_id, expected_snapshot, "crash recovery must reuse the original snapshot id");
        let conn = db::open(&config.db).unwrap();
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM backup_runs WHERE schedule_id=?", params![schedule_id], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1, "reclaim must resume the durable run rather than append history");
    }

    #[test]
    fn disabled_schedule_resumes_interrupted_run_and_delete_rejects_running() {
        let (_temporary, config, user, target) = setup();
        let created = backup_create(&config, &user, "home", &target, 3600, 2).unwrap();
        let schedule_id = created["id"].as_str().unwrap().to_owned();
        let base = auth::now();
        backup_run_now(&config, &user, &schedule_id).unwrap();
        let due = due_backups(&config, base + 1).unwrap().into_iter().find(|item| item.id == schedule_id).unwrap();
        let first = claim_backup_run(&config, &due, "worker-dead", base + 1, 60).unwrap().unwrap();
        assert_eq!(recover_expired_backup_runs(&mut db::open(&config.db).unwrap(), base + 62).unwrap(), 1);
        backup_toggle(&config, &user, &schedule_id, false).unwrap();
        let retry_due = due_backups(&config, base + 63)
            .unwrap()
            .into_iter()
            .find(|item| item.id == schedule_id)
            .expect("disabled schedule must still expose an interrupted in-flight run");
        let resumed = claim_backup_run(&config, &retry_due, "worker-resume", base + 63, 300)
            .unwrap()
            .expect("disabled schedule resumes existing run");
        assert_eq!(resumed.run_id, first.run_id);
        assert_eq!(resumed.snapshot_id, first.snapshot_id);
        let delete_error =
            backup_delete(&config, &user, &schedule_id).expect_err("running backup must block schedule deletion");
        assert_eq!(delete_error.to_string(), "backup-run-in-progress");
        finish_backup_run(&config, &resumed, "failed", "synthetic-stop", None, None, None, base + 64).unwrap();
        assert!(
            due_backups(&config, base + 10_000).unwrap().into_iter().all(|item| item.id != schedule_id),
            "disabled schedule must not create a new run after the in-flight run becomes terminal"
        );
        backup_delete(&config, &user, &schedule_id).expect("terminal disabled schedule can be deleted");
    }
}
