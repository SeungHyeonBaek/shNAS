//! Durable inode preservation for cooperative sync replacements.
//!
//! A namespace/path flock spans the current-revision check, EXCHANGE, displaced
//! inode preservation, and upload receipt. The private lock set is bounded and
//! never unlinked while processes can hold it. Every filesystem phase follows
//! a durable intent and can be recovered from the recorded inode locations.
//!
//! A displaced inode is *mutable retained evidence*, not an immutable snapshot:
//! a file descriptor opened before replacement keeps writing to the version.
//! Automatic version retention must exclude sync_replacements.version_id. This
//! does not provide an atomic compare-and-swap against uncooperative SMB writers.
//! A racing writer's displaced inode is preserved and a conflict is reported;
//! an EXCHANGE is never blindly reversed over a newer destination.
use crate::{auth, config::Config, db, security, sync_catalog::UploadTargetSpec};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CString, OsStr},
    fs::{self, File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Component, Path},
    time::{Duration, Instant},
};

const LOCK_STRIPES: usize = 4096;
const LOCK_WAIT: Duration = Duration::from_secs(5);
const RECOVERY_BATCH: usize = 256;
const RECEIPT_MAX: usize = 65_536;

pub struct PathGuard {
    _file: File,
    namespace: String,
    relative: String,
}
pub struct Finalizer<'a> {
    pub generation: i64,
    pub token: &'a str,
    pub fence: i64,
    pub source_meta: &'a fs::Metadata,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Identity {
    device: u64,
    inode: u64,
    size: u64,
    mtime_ns: i64,
    ctime_ns: i64,
    mode: u32,
}
fn ns(seconds: i64, nanos: i64) -> i64 {
    seconds.saturating_mul(1_000_000_000).saturating_add(nanos)
}
impl Identity {
    fn of(meta: &fs::Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            size: meta.len(),
            mtime_ns: ns(meta.mtime(), meta.mtime_nsec()),
            ctime_ns: ns(meta.ctime(), meta.ctime_nsec()),
            mode: meta.mode(),
        }
    }
    fn inode_eq(&self, other: &Self) -> bool {
        self.device == other.device && self.inode == other.inode && self.kind() == other.kind()
    }
    fn stable_eq(&self, other: &Self) -> bool {
        self.inode_eq(other) && self.size == other.size && self.mtime_ns == other.mtime_ns
    }
    fn full_eq(&self, other: &Self) -> bool {
        self.stable_eq(other) && self.ctime_ns == other.ctime_ns
    }
    fn regular(&self) -> bool {
        self.mode & libc::S_IFMT == libc::S_IFREG
    }
    fn kind(&self) -> &'static str {
        match self.mode & libc::S_IFMT {
            libc::S_IFREG => "file",
            libc::S_IFDIR => "directory",
            libc::S_IFLNK => "symlink",
            _ => "other",
        }
    }
}

/// The opaque intent is bound to the already prepared upload publication.
/// Callers retain PathGuard until both publication and their receipt commit.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replacement {
    pub upload_id: String,
    pub version_id: String,
    owner_id: String,
    scope: String,
    namespace: String,
    relative: String,
    expected_file_id: String,
    expected_revision: i64,
    generation: i64,
    lease_token: String,
    lease_fence: i64,
    root: Identity,
    target_parent: Identity,
    uploads_parent: Identity,
    versions_parent: Identity,
    incoming: Identity,
    previous: Identity,
    digest: String,
    displaced: Option<Identity>,
    published: Option<Identity>,
    state: String,
    conflict: bool,
    created: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishOutcome {
    Published { version_id: String },
    Conflict { version_id: String },
}
#[derive(Default, Debug, Serialize)]
pub struct RecoveryReport {
    pub preserved: usize,
    pub aborted: usize,
    pub conflicts: usize,
    pub blocked: usize,
    pub busy: usize,
}

fn valid_relative(raw: &str) -> Result<()> {
    if raw.is_empty() || raw.len() > 4096 || raw.contains(['\0', '\\']) {
        bail!("invalid-sync-path")
    }
    let path = Path::new(raw);
    if path.is_absolute() || crate::paths::reserved_scope_path(path) {
        bail!("invalid-sync-path")
    }
    let mut rebuilt = Vec::new();
    for part in path.components() {
        match part {
            Component::Normal(part) => rebuilt.push(part.to_str().context("invalid-sync-path")?),
            _ => bail!("invalid-sync-path"),
        }
    }
    if rebuilt.join("/") != raw {
        bail!("invalid-sync-path")
    }
    Ok(())
}
fn valid_namespace(namespace: &str) -> bool {
    namespace == "shared"
        || namespace.strip_prefix("home:").or_else(|| namespace.strip_prefix("team:")).is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 256
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
}
fn opaque(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 256 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) {
        bail!("sync-replacement-invalid-id")
    }
    Ok(())
}
fn cstring(name: &OsStr) -> Result<CString> {
    Ok(CString::new(name.as_bytes())?)
}
fn open_child_dir(parent: &File, name: &OsStr) -> Result<File> {
    let name = cstring(name)?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn open_directory(path: &Path) -> Result<File> {
    if !path.is_absolute() {
        bail!("sync-replacement-absolute-root-required")
    }
    let mut directory =
        OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC).open("/")?;
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => directory = open_child_dir(&directory, name)?,
            _ => bail!("sync-replacement-unsafe-root"),
        }
    }
    Ok(directory)
}
fn entry(parent: &File, name: &OsStr) -> Result<Option<Identity>> {
    let name = cstring(name)?;
    let fd =
        unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound { Ok(None) } else { Err(error.into()) };
    }
    let file = unsafe { File::from_raw_fd(fd) };
    Ok(Some(Identity::of(&file.metadata()?)))
}
fn open_regular(parent: &File, name: &OsStr) -> Result<File> {
    let name = cstring(name)?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error().into());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    if !file.metadata()?.is_file() {
        bail!("sync-replacement-regular-file-required")
    }
    Ok(file)
}
fn ensure_child_dir(parent: &File, name: &str, mode: u32) -> Result<File> {
    let component = CString::new(name)?;
    let result = unsafe { libc::mkdirat(parent.as_raw_fd(), component.as_ptr(), mode) };
    if result != 0 && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists {
        return Err(io::Error::last_os_error().into());
    }
    let directory = open_child_dir(parent, OsStr::new(name))?;
    if result == 0 {
        parent.sync_all()?;
    }
    Ok(directory)
}
fn stripe(namespace: &str, relative: &str) -> usize {
    let mut hash = Sha256::new();
    hash.update(namespace.as_bytes());
    hash.update([0]);
    hash.update(relative.as_bytes());
    let digest = hash.finalize();
    u16::from_be_bytes([digest[0], digest[1]]) as usize % LOCK_STRIPES
}
fn lock_with_wait(config: &Config, namespace: &str, relative: &str, wait: Duration) -> Result<PathGuard> {
    if !valid_namespace(namespace) {
        bail!("invalid-sync-namespace")
    }
    valid_relative(relative)?;
    let root = open_directory(&config.root)?;
    let directory = ensure_child_dir(&root, ".sync-locks", 0o700)?;
    let meta = directory.metadata()?;
    if meta.uid() != unsafe { libc::geteuid() } || meta.permissions().mode() & 0o777 != 0o700 {
        bail!("sync-replacement-lock-unsafe")
    }
    let stripe = stripe(namespace, relative);
    let name = CString::new(format!("{stripe:04x}.lock"))?;
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            0o600,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error().into());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.nlink() != 1
        || meta.permissions().mode() & 0o777 != 0o600
        || meta.len() != 0
    {
        bail!("sync-replacement-lock-unsafe")
    }
    let started = Instant::now();
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            break;
        }
        let error = io::Error::last_os_error();
        if !matches!(error.raw_os_error(), Some(libc::EWOULDBLOCK) | Some(libc::EINTR)) {
            return Err(error.into());
        }
        if started.elapsed() >= wait {
            bail!("sync-replacement-busy")
        }
        std::thread::sleep(Duration::from_millis(5).min(wait.saturating_sub(started.elapsed())));
    }
    Ok(PathGuard { _file: file, namespace: namespace.into(), relative: relative.into() })
}
pub fn lock(config: &Config, namespace: &str, relative: &str) -> Result<PathGuard> {
    lock_with_wait(config, namespace, relative, LOCK_WAIT)
}
/// Recovery must not block on a path while holding SQLite's write transaction.
pub fn try_lock(config: &Config, namespace: &str, relative: &str) -> Result<PathGuard> {
    lock_with_wait(config, namespace, relative, Duration::ZERO)
}

pub fn pending_in(conn: &Connection, upload_id: &str) -> Result<bool> {
    Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM sync_replacements WHERE upload_id=? AND state IN ('prepared','exchanged','preserved','blocked'))",params![upload_id],|row|row.get(0))?)
}
pub fn require_path_ready_in(conn: &Connection, namespace: &str, relative: &str) -> Result<()> {
    let pending:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM sync_replacements WHERE namespace=? AND target_path=? AND state IN ('prepared','exchanged','preserved','blocked'))",params![namespace,relative],|row|row.get(0))?;
    if pending {
        bail!("sync-replacement-pending")
    }
    Ok(())
}
/// A rename holds source and destination stripes in one global order. Hash
/// collisions share one lock. The entire acquisition has one five-second limit.
pub fn lock_many(config: &Config, namespace: &str, relatives: &[&str]) -> Result<Vec<PathGuard>> {
    if relatives.is_empty() || relatives.len() > 64 || !valid_namespace(namespace) {
        bail!("invalid-sync-path")
    }
    let mut paths = std::collections::BTreeMap::new();
    for path in relatives {
        valid_relative(path)?;
        paths.entry(stripe(namespace, path)).or_insert(*path);
    }
    let started = Instant::now();
    let mut guards = Vec::with_capacity(paths.len());
    for path in paths.values() {
        guards.push(lock_with_wait(config, namespace, path, LOCK_WAIT.saturating_sub(started.elapsed()))?);
    }
    Ok(guards)
}
fn require_guard(guard: &PathGuard, record: &Replacement) -> Result<()> {
    if guard.namespace != record.namespace || guard.relative != record.relative {
        bail!("sync-replacement-guard-mismatch")
    }
    Ok(())
}

struct Directories {
    root: File,
    target: File,
    uploads: File,
    versions: File,
    target_name: String,
    part_name: String,
}
fn directories_at(root: &Path, relative: &str, upload_id: &str, create: bool) -> Result<Directories> {
    valid_relative(relative)?;
    opaque(upload_id)?;
    let directory = open_directory(root)?;
    let uploads = open_child_dir(&directory, OsStr::new(".uploads"))?;
    let versions = if create {
        ensure_child_dir(&directory, ".versions", 0o700)?
    } else {
        open_child_dir(&directory, OsStr::new(".versions"))?
    };
    let path = Path::new(relative);
    let target_name = path.file_name().and_then(|name| name.to_str()).context("invalid-sync-path")?.to_owned();
    let mut target = directory.try_clone()?;
    if let Some(parent) = path.parent() {
        for component in parent.components() {
            match component {
                Component::Normal(name) => target = open_child_dir(&target, name)?,
                _ => bail!("invalid-sync-path"),
            }
        }
    }
    Ok(Directories { root: directory, target, uploads, versions, target_name, part_name: format!("{upload_id}.part") })
}
fn record_directories(config: &Config, record: &Replacement) -> Result<Directories> {
    let root = crate::namespace_move::namespace_root(config, &record.namespace, true)?;
    let directories = directories_at(&root, &record.relative, &record.upload_id, false)?;
    for (actual, expected) in [
        (&directories.root, &record.root),
        (&directories.target, &record.target_parent),
        (&directories.uploads, &record.uploads_parent),
        (&directories.versions, &record.versions_parent),
    ] {
        if !expected.inode_eq(&Identity::of(&actual.metadata()?)) {
            bail!("sync-replacement-directory-changed")
        }
    }
    Ok(directories)
}
fn decode_record(payload: String, state: String) -> Result<Replacement> {
    if payload.len() > 32_768 {
        bail!("sync-replacement-invalid-journal")
    }
    let mut record: Replacement = serde_json::from_str(&payload).context("sync-replacement-invalid-journal")?;
    record.state = state;
    opaque(&record.upload_id)?;
    opaque(&record.version_id)?;
    valid_relative(&record.relative)?;
    if !valid_namespace(&record.namespace)
        || record.digest.len() != 64
        || !record.digest.bytes().all(|value| value.is_ascii_hexdigit())
        || record.expected_revision < 1
        || record.generation < 0
        || record.lease_fence < 0
    {
        bail!("sync-replacement-invalid-journal")
    }
    Ok(record)
}
fn load_in(conn: &Connection, id: &str) -> Result<Option<Replacement>> {
    let row = conn
        .query_row("SELECT payload,state FROM sync_replacements WHERE upload_id=?", params![id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .optional()?;
    row.map(|(payload, state)| decode_record(payload, state)).transpose()
}
fn write_record_in(conn: &Connection, record: &Replacement, error: Option<&str>) -> Result<()> {
    let changed=conn.execute("UPDATE sync_replacements SET payload=?,state=?,error_code=?,updated=? WHERE upload_id=? AND version_id=? AND state NOT IN ('committed','conflict','aborted')",params![serde_json::to_string(record)?,record.state,error,auth::now(),record.upload_id,record.version_id])?;
    if changed != 1 {
        bail!("sync-replacement-state-conflict")
    }
    Ok(())
}
fn lease_in(conn: &Connection, record: &Replacement) -> Result<bool> {
    Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM upload_sessions u JOIN upload_publications p ON p.upload_id=u.id WHERE u.id=? AND u.owner_id=? AND u.scope=? AND u.generation=? AND u.lease_token=? AND u.lease_fence=? AND u.state IN ('created','uploading') AND u.finalizing=1 AND u.lease_expires>CAST(strftime('%s','now') AS INTEGER) AND p.state='prepared' AND p.target_path=? AND p.source_device=? AND p.source_inode=? AND p.artifact_bytes=? AND p.artifact_sha256=?)",params![record.upload_id,record.owner_id,record.scope,record.generation,record.lease_token,record.lease_fence,record.relative,record.incoming.device as i64,record.incoming.inode as i64,record.incoming.size as i64,record.digest],|row|row.get(0))?)
}

pub fn prepare(
    config: &Config,
    guard: &PathGuard,
    root: &Path,
    upload_id: &str,
    spec: &UploadTargetSpec,
    expected: Finalizer<'_>,
) -> Result<Replacement> {
    if spec.file_id.is_none() || spec.revision < 1 {
        bail!("sync-replacement-existing-file-required")
    }
    if guard.relative != spec.relative {
        bail!("sync-replacement-guard-mismatch")
    }
    let configured = crate::namespace_move::namespace_root(config, &guard.namespace, true)?;
    if fs::canonicalize(&configured)? != fs::canonicalize(root)? {
        bail!("sync-replacement-root-mismatch")
    }
    let directories = directories_at(root, &spec.relative, upload_id, true)?;
    let previous_file = open_regular(&directories.target, OsStr::new(&directories.target_name))?;
    let incoming_file = open_regular(&directories.uploads, OsStr::new(&directories.part_name))?;
    let previous = Identity::of(&previous_file.metadata()?);
    let incoming = Identity::of(&incoming_file.metadata()?);
    if !Identity::of(expected.source_meta).full_eq(&incoming) {
        bail!("sync-replacement-incoming-changed")
    }
    if previous.size != spec.size
        || previous.device != spec.device
        || previous.inode != spec.inode
        || previous.mtime_ns != spec.mtime_ns
        || previous.ctime_ns != spec.ctime_ns
    {
        bail!("sync-revision-conflict")
    }
    if previous.inode_eq(&incoming) {
        bail!("sync-replacement-identical-inode")
    }
    let root_identity = Identity::of(&directories.root.metadata()?);
    let target_parent = Identity::of(&directories.target.metadata()?);
    let uploads_parent = Identity::of(&directories.uploads.metadata()?);
    let versions_parent = Identity::of(&directories.versions.metadata()?);
    if [previous.device, incoming.device, target_parent.device, uploads_parent.device, versions_parent.device]
        .iter()
        .any(|device| *device != incoming.device)
    {
        bail!("sync-replacement-filesystem-unsupported")
    }
    // Flush pre-existing data and directory names before the durable intent.
    // This never copies the displaced file and keeps existing writer FDs live.
    incoming_file.sync_all()?;
    previous_file.sync_all()?;
    directories.uploads.sync_all()?;
    directories.target.sync_all()?;
    directories.versions.sync_all()?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if crate::namespace_move::namespace_root_in(&tx, config, &guard.namespace, true)? != configured {
        bail!("sync-replacement-root-mismatch")
    }
    let(owner_id,scope,generation,lease_token,lease_fence,source_device,source_inode,bytes,digest)=tx.query_row("SELECT u.owner_id,u.scope,u.generation,u.lease_token,u.lease_fence,p.source_device,p.source_inode,p.artifact_bytes,p.artifact_sha256 FROM upload_sessions u JOIN upload_publications p ON p.upload_id=u.id WHERE u.id=? AND p.state='prepared'",params![upload_id],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,i64>(2)?,row.get::<_,Option<String>>(3)?,row.get::<_,i64>(4)?,row.get::<_,i64>(5)?,row.get::<_,i64>(6)?,row.get::<_,i64>(7)?,row.get::<_,String>(8)?))).optional()?.context("sync-replacement-upload-not-prepared")?;
    if generation != expected.generation
        || lease_fence != expected.fence
        || lease_token.as_deref() != Some(expected.token)
    {
        bail!("sync-replacement-lease-lost")
    }
    let namespace = crate::content_identity::namespace(&owner_id, &scope);
    if namespace != guard.namespace
        || source_device as u64 != incoming.device
        || source_inode as u64 != incoming.inode
        || u64::try_from(bytes).ok() != Some(incoming.size)
    {
        bail!("sync-replacement-incoming-changed")
    }
    let record = Replacement {
        upload_id: upload_id.into(),
        version_id: format!("sync-{}", security::random_token(24)),
        owner_id,
        scope,
        namespace,
        relative: spec.relative.clone(),
        expected_file_id: spec.file_id.clone().unwrap(),
        expected_revision: spec.revision,
        generation,
        lease_token: lease_token.context("sync-replacement-lease-lost")?,
        lease_fence,
        root: root_identity,
        target_parent,
        uploads_parent,
        versions_parent,
        incoming,
        previous,
        digest,
        displaced: None,
        published: None,
        state: "prepared".into(),
        conflict: false,
        created: auth::now(),
    };
    if !lease_in(&tx, &record)? {
        bail!("sync-replacement-lease-lost")
    }
    if let Some(old) = load_in(&tx, upload_id)? {
        if old.state != "aborted" {
            bail!("sync-replacement-pending")
        }
        if old.owner_id != record.owner_id || old.namespace != record.namespace || old.relative != record.relative {
            bail!("sync-replacement-state-conflict")
        }
    }
    let pending:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM sync_replacements WHERE namespace=? AND target_path=? AND state IN ('prepared','exchanged','preserved','blocked'))",params![record.namespace,record.relative],|row|row.get(0))?;
    if pending {
        bail!("sync-replacement-pending")
    }
    tx.execute("INSERT INTO sync_replacements(upload_id,owner_id,namespace,target_path,version_id,state,payload,created,updated) VALUES(?,?,?,?,?,'prepared',?,?,?) ON CONFLICT(upload_id) DO UPDATE SET version_id=excluded.version_id,state='prepared',payload=excluded.payload,receipt=NULL,error_code=NULL,created=excluded.created,updated=excluded.updated WHERE sync_replacements.state='aborted'",params![record.upload_id,record.owner_id,record.namespace,record.relative,record.version_id,serde_json::to_string(&record)?,record.created,record.created])?;
    tx.commit()?;
    Ok(record)
}

fn rename_at(source_parent: &File, source: &str, target_parent: &File, target: &str, flags: u32) -> Result<()> {
    let source = CString::new(source)?;
    let target = CString::new(target)?;
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            source_parent.as_raw_fd(),
            source.as_ptr(),
            target_parent.as_raw_fd(),
            target.as_ptr(),
            flags,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
fn register_version_in(conn: &Connection, record: &Replacement, actual: &Identity) -> Result<()> {
    let name = Path::new(&record.relative).file_name().and_then(|value| value.to_str()).unwrap_or("");
    let storage = format!(".versions/{}", record.version_id);
    let changed=conn.execute("INSERT INTO versions(id,path,storage,size,created,owner_id,scope,original_name) VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET size=excluded.size WHERE versions.path=excluded.path AND versions.storage=excluded.storage AND versions.owner_id=excluded.owner_id AND versions.scope=excluded.scope",params![record.version_id,record.relative,storage,actual.size.min(i64::MAX as u64) as i64,record.created,record.owner_id,record.scope,name])?;
    if changed != 1 {
        bail!("sync-replacement-version-conflict")
    }
    Ok(())
}
fn abort_in(conn: &Connection, record: &mut Replacement, reason: &str) -> Result<()> {
    record.state = "aborted".into();
    write_record_in(conn, record, Some(reason))?;
    let changed=conn.execute("UPDATE upload_sessions SET finalizing=0,lease_token=NULL,lease_expires=0,generation=generation+1,lease_fence=lease_fence+1,updated=? WHERE id=? AND owner_id=? AND generation=? AND lease_token=? AND lease_fence=? AND finalizing=1",params![auth::now(),record.upload_id,record.owner_id,record.generation,record.lease_token,record.lease_fence])?;
    if changed != 0 {
        conn.execute(
            "UPDATE upload_publications SET state='failed',updated=? WHERE upload_id=? AND state='prepared'",
            params![auth::now(), record.upload_id],
        )?;
    }
    Ok(())
}
fn conflict_in(conn: &Connection, record: &mut Replacement) -> Result<()> {
    record.state = "conflict".into();
    record.conflict = true;
    write_record_in(conn, record, Some("sync-revision-conflict"))?;
    // A retry of this upload can report the conflict, but must not resume writes
    // into a .part pathname that previously contained a displaced original.
    conn.execute("DELETE FROM quota_reservations WHERE id IN (SELECT reservation_id FROM upload_sessions WHERE id=? AND owner_id=?)",params![record.upload_id,record.owner_id])?;
    conn.execute("UPDATE upload_sessions SET state='revoked',finalizing=0,lease_token=NULL,lease_expires=0,lease_fence=lease_fence+1,generation=generation+1,reservation_id=NULL,updated=? WHERE id=? AND owner_id=?",params![auth::now(),record.upload_id,record.owner_id])?;
    conn.execute(
        "UPDATE upload_publications SET state='failed',updated=? WHERE upload_id=?",
        params![auth::now(), record.upload_id],
    )?;
    Ok(())
}

#[derive(Clone, Copy)]
enum PublishStage {
    BeforeExchange,
    AfterExchange,
    AfterPreserve,
}
pub fn publish(config: &Config, guard: &PathGuard, record: &Replacement) -> Result<PublishOutcome> {
    publish_with_hook(config, guard, record, |_| Ok(()))
}
fn publish_with_hook(
    config: &Config,
    guard: &PathGuard,
    requested: &Replacement,
    mut hook: impl FnMut(PublishStage) -> Result<()>,
) -> Result<PublishOutcome> {
    require_guard(guard, requested)?;
    let conn = db::open_readonly(&config.db)?;
    let mut record = load_in(&conn, &requested.upload_id)?.context("sync-replacement-not-found")?;
    drop(conn);
    if record.version_id != requested.version_id || record.state != "prepared" {
        bail!("sync-replacement-state-conflict")
    }
    require_guard(guard, &record)?;
    let directories = record_directories(config, &record)?;
    let incoming = open_regular(&directories.uploads, OsStr::new(&directories.part_name))?;
    let previous = open_regular(&directories.target, OsStr::new(&directories.target_name))?;
    let source_now = Identity::of(&incoming.metadata()?);
    let target_now = Identity::of(&previous.metadata()?);
    let source_entry = entry(&directories.uploads, OsStr::new(&directories.part_name))?;
    let target_entry = entry(&directories.target, OsStr::new(&directories.target_name))?;
    if !record.incoming.full_eq(&source_now)
        || !record.previous.full_eq(&target_now)
        || !source_entry.as_ref().is_some_and(|value| record.incoming.full_eq(value))
        || !target_entry.as_ref().is_some_and(|value| record.previous.full_eq(value))
    {
        let mut conn = db::open(&config.db)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if source_entry.as_ref().is_some_and(|value| record.incoming.inode_eq(value)) {
            abort_in(&tx, &mut record, "sync-revision-conflict")?;
            tx.commit()?;
        }
        bail!("sync-revision-conflict")
    }
    let conn = db::open_readonly(&config.db)?;
    if !lease_in(&conn, &record)? {
        bail!("sync-replacement-lease-lost")
    }
    drop(conn);
    hook(PublishStage::BeforeExchange)?;
    rename_at(
        &directories.uploads,
        &directories.part_name,
        &directories.target,
        &directories.target_name,
        libc::RENAME_EXCHANGE,
    )?;
    directories.uploads.sync_all()?;
    directories.target.sync_all()?;
    hook(PublishStage::AfterExchange)?;
    let displaced = entry(&directories.uploads, OsStr::new(&directories.part_name))?
        .context("sync-replacement-displaced-missing")?;
    let target_after = entry(&directories.target, OsStr::new(&directories.target_name))?;
    let published = Identity::of(&incoming.metadata()?);
    record.conflict = !record.previous.stable_eq(&displaced)
        || !record.incoming.stable_eq(&published)
        || !target_after.as_ref().is_some_and(|value| published.full_eq(value));
    record.displaced = Some(displaced);
    record.published = Some(published);
    record.state = "exchanged".into();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    write_record_in(&tx, &record, None)?;
    tx.commit()?;
    preserve_entry(&directories, &record)?;
    hook(PublishStage::AfterPreserve)?;
    finish_preservation(config, &directories, &mut record)
}

fn preserve_entry(directories: &Directories, record: &Replacement) -> Result<()> {
    let expected = record.displaced.as_ref().context("sync-replacement-displaced-missing")?;
    if !entry(&directories.uploads, OsStr::new(&directories.part_name))?
        .as_ref()
        .is_some_and(|value| expected.inode_eq(value))
    {
        bail!("sync-replacement-displaced-changed")
    }
    rename_at(
        &directories.uploads,
        &directories.part_name,
        &directories.versions,
        &record.version_id,
        libc::RENAME_NOREPLACE,
    )?;
    directories.uploads.sync_all()?;
    directories.versions.sync_all()?;
    let version =
        entry(&directories.versions, OsStr::new(&record.version_id))?.context("sync-replacement-version-missing")?;
    if !expected.inode_eq(&version) {
        bail!("sync-replacement-version-changed")
    }
    Ok(())
}
fn finish_preservation(config: &Config, directories: &Directories, record: &mut Replacement) -> Result<PublishOutcome> {
    let mut actual =
        entry(&directories.versions, OsStr::new(&record.version_id))?.context("sync-replacement-version-missing")?;
    if !record.displaced.as_ref().is_some_and(|expected| expected.inode_eq(&actual)) {
        bail!("sync-replacement-version-changed")
    }
    if actual.regular() {
        let file = open_regular(&directories.versions, OsStr::new(&record.version_id))?;
        file.sync_all()?;
        actual = Identity::of(&file.metadata()?);
        if !record.displaced.as_ref().is_some_and(|expected| expected.inode_eq(&actual)) {
            bail!("sync-replacement-version-changed")
        }
    }
    // An external writer may keep changing the preserved inode. Never require
    // its old size/mtime to stay frozen and never follow a preserved symlink.
    if entry(&directories.uploads, OsStr::new(&directories.part_name))?.is_some() {
        bail!("sync-replacement-source-reappeared")
    }
    let target = entry(&directories.target, OsStr::new(&directories.target_name))?;
    if let Some(published) = record.published.as_ref() {
        if !target.as_ref().is_some_and(|current| published.full_eq(current)) {
            record.conflict = true
        }
    } else if !target.as_ref().is_some_and(|current| record.incoming.stable_eq(current)) {
        record.conflict = true
    }
    if record_directories(config, record).is_err() {
        record.conflict = true
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    register_version_in(&tx, record, &actual)?;
    if record.conflict {
        conflict_in(&tx, record)?;
    } else {
        record.state = "preserved".into();
        write_record_in(&tx, record, None)?;
    }
    tx.commit()?;
    Ok(if record.conflict {
        PublishOutcome::Conflict { version_id: record.version_id.clone() }
    } else {
        PublishOutcome::Published { version_id: record.version_id.clone() }
    })
}

fn publication_value(record: &Replacement) -> Value {
    json!({"intent_id":record.upload_id,"namespace":record.namespace,"path":record.relative,"expected_file_id":record.expected_file_id,"expected_revision":record.expected_revision,
        "source":record.published.as_ref().unwrap_or(&record.incoming),"sha256":record.digest,
        "preserved_version":{"id":record.version_id,"mutable":true,"kind":record.displaced.as_ref().map(Identity::kind),"automatic_retention":false}})
}
#[cfg(test)]
pub fn publication(config: &Config, owner: &str, upload_id: &str) -> Result<Option<Value>> {
    let conn = db::open_readonly(&config.db)?;
    Ok(load_in(&conn, upload_id)?
        .filter(|row| row.owner_id == owner && matches!(row.state.as_str(), "preserved" | "committed" | "conflict"))
        .map(|row| publication_value(&row)))
}
/// A reconstructed receipt may describe only this intent's published inode and
/// nanosecond version. First uploads are instead bound by upload_publications.
pub fn validate_publication_in(
    conn: &Connection,
    upload_id: &str,
    published: &fs::Metadata,
    digest: &str,
) -> Result<()> {
    let Some(record) = load_in(conn, upload_id)? else { return Ok(()) };
    if !matches!(record.state.as_str(), "preserved" | "committed")
        || record.digest != digest
        || !record.published.as_ref().is_some_and(|expected| expected.full_eq(&Identity::of(published)))
    {
        bail!("sync-revision-conflict")
    }
    Ok(())
}
pub fn commit_in(conn: &Connection, upload_id: &str, receipt: Option<&Value>) -> Result<()> {
    let Some(mut record) = load_in(conn, upload_id)? else { return Ok(()) };
    if !matches!(record.state.as_str(), "preserved" | "committed") {
        bail!("sync-replacement-not-preserved")
    }
    let receipt = receipt.map(serde_json::to_string).transpose()?;
    if let Some(value) = receipt.as_ref() {
        if value.len() > RECEIPT_MAX {
            bail!("sync-replacement-receipt-too-large")
        }
    }
    if let Some(value) = receipt.as_deref() {
        let previous: Option<String> =
            conn.query_row("SELECT receipt FROM sync_replacements WHERE upload_id=?", params![upload_id], |row| {
                row.get(0)
            })?;
        if previous.as_deref().is_some_and(|old| old != value) {
            bail!("sync-replacement-receipt-conflict")
        }
    }
    record.state = "committed".into();
    let changed=conn.execute("UPDATE sync_replacements SET state='committed',payload=?,receipt=COALESCE(receipt,?),updated=? WHERE upload_id=? AND version_id=? AND state IN ('preserved','committed')",params![serde_json::to_string(&record)?,receipt,auth::now(),upload_id,record.version_id])?;
    if changed != 1 {
        bail!("sync-replacement-state-conflict")
    }
    Ok(())
}
pub fn receipt(config: &Config, owner: &str, upload_id: &str) -> Result<Option<Value>> {
    if let Some(value) = upload_receipt(config, owner, upload_id)? {
        return Ok(Some(value));
    }
    let conn = db::open_readonly(&config.db)?;
    let Some(record) = load_in(&conn, upload_id)?.filter(|row| row.owner_id == owner) else { return Ok(None) };
    if record.state == "conflict" {
        return Ok(Some(
            json!({"v":1,"id":upload_id,"state":"conflict","error":"sync-revision-conflict","publication":publication_value(&record)}),
        ));
    }
    if record.state != "committed" {
        return Ok(None);
    }
    let stored: Option<String> =
        conn.query_row("SELECT receipt FROM sync_replacements WHERE upload_id=?", params![upload_id], |row| {
            row.get(0)
        })?;
    Ok(Some(if let Some(value) = stored {
        serde_json::from_str(&value)?
    } else {
        json!({"v":1,"id":upload_id,"state":"complete","publication":publication_value(&record)})
    }))
}
pub fn store_upload_receipt_in(
    conn: &Connection,
    owner: &str,
    namespace: &str,
    upload_id: &str,
    published: &fs::Metadata,
    digest: &str,
    body: &Value,
) -> Result<()> {
    validate_publication_in(conn, upload_id, published, digest)?;
    let identity = Identity::of(published);
    let encoded = serde_json::to_string(body)?;
    if !identity.regular()
        || identity.size > i64::MAX as u64
        || !valid_namespace(namespace)
        || digest.len() != 64
        || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        || encoded.len() > RECEIPT_MAX
        || body["id"].as_str() != Some(upload_id)
        || body["state"].as_str() != Some("complete")
    {
        bail!("sync-replacement-invalid-receipt")
    }
    let row=conn.query_row("SELECT u.owner_id,u.scope,p.source_device,p.source_inode,p.artifact_bytes,p.artifact_sha256 FROM upload_sessions u JOIN upload_publications p ON p.upload_id=u.id WHERE u.id=? AND u.state='complete' AND p.state='committed'",params![upload_id],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,i64>(2)?,row.get::<_,i64>(3)?,row.get::<_,i64>(4)?,row.get::<_,String>(5)?))).optional()?.context("sync-replacement-upload-not-committed")?;
    if row.0 != owner
        || crate::content_identity::namespace(owner, &row.1) != namespace
        || row.2 as u64 != identity.device
        || row.3 as u64 != identity.inode
        || u64::try_from(row.4).ok() != Some(identity.size)
        || row.5 != digest
    {
        bail!("sync-revision-conflict")
    }
    // Validate metadata fields when present in the caller's ordinary object DTO.
    // The caller also holds the path guard and verifies its current target FD
    // and digest before producing this projection/response.
    if let Some(object) = body.get("object") {
        for (name, value) in
            [("size", identity.size as i64), ("mtime_ns", identity.mtime_ns), ("ctime_ns", identity.ctime_ns)]
        {
            if object.get(name).is_some_and(|field| field.as_i64() != Some(value)) {
                bail!("sync-revision-conflict")
            }
        }
        if object
            .get("etag")
            .is_some_and(|value| value.as_str() != Some(crate::sync_catalog::metadata_etag(published).as_str()))
        {
            bail!("sync-revision-conflict")
        }
    }
    let old=conn.query_row("SELECT owner_id,namespace,source_device,source_inode,source_size,mtime_ns,ctime_ns,sha256,body FROM sync_upload_receipts WHERE upload_id=?",params![upload_id],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,i64>(2)?,row.get::<_,i64>(3)?,row.get::<_,i64>(4)?,row.get::<_,i64>(5)?,row.get::<_,i64>(6)?,row.get::<_,String>(7)?,row.get::<_,String>(8)?))).optional()?;
    if let Some(old) = old {
        if old
            != (
                owner.into(),
                namespace.into(),
                identity.device as i64,
                identity.inode as i64,
                identity.size as i64,
                identity.mtime_ns,
                identity.ctime_ns,
                digest.into(),
                encoded,
            )
        {
            bail!("sync-replacement-receipt-conflict")
        }
        return Ok(());
    }
    conn.execute("INSERT INTO sync_upload_receipts(upload_id,owner_id,namespace,source_device,source_inode,source_size,mtime_ns,ctime_ns,sha256,body,created) VALUES(?,?,?,?,?,?,?,?,?,?,?)",params![upload_id,owner,namespace,identity.device as i64,identity.inode as i64,identity.size as i64,identity.mtime_ns,identity.ctime_ns,digest,encoded,auth::now()])?;
    Ok(())
}
pub fn upload_receipt(config: &Config, owner: &str, upload_id: &str) -> Result<Option<Value>> {
    let conn = db::open_readonly(&config.db)?;
    let body: Option<String> = conn
        .query_row(
            "SELECT body FROM sync_upload_receipts WHERE upload_id=? AND owner_id=?",
            params![upload_id, owner],
            |row| row.get(0),
        )
        .optional()?;
    body.map(|text| {
        if text.len() > RECEIPT_MAX {
            bail!("sync-replacement-invalid-receipt")
        } else {
            Ok(serde_json::from_str(&text)?)
        }
    })
    .transpose()
}
/// Generic finalizer recovery, live-part length correction, expiry, cancellation
/// and part deletion must all skip these uploads. `preserved` has no old part
/// left; it may pass through the generic publication verifier and commit_in.
pub fn protects_in(conn: &Connection, upload_id: &str) -> Result<bool> {
    Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM sync_replacements WHERE upload_id=? AND state IN ('prepared','exchanged','blocked'))",params![upload_id],|row|row.get(0))?)
}

fn recover_one(config: &Config, guard: &PathGuard, mut record: Replacement) -> Result<&'static str> {
    require_guard(guard, &record)?;
    let directories = record_directories(config, &record)?;
    let source = entry(&directories.uploads, OsStr::new(&directories.part_name))?;
    let version = entry(&directories.versions, OsStr::new(&record.version_id))?;
    let target = entry(&directories.target, OsStr::new(&directories.target_name))?;
    if let Some(version) = version {
        if !record.displaced.as_ref().is_some_and(|value| value.inode_eq(&version)) {
            bail!("sync-replacement-version-collision")
        }
        if source.is_some() {
            bail!("sync-replacement-source-reappeared")
        }
    } else if let Some(source) = source {
        if record.incoming.inode_eq(&source) && record.displaced.is_none() {
            // EXCHANGE did not happen. Release only the recorded finalizer; a
            // later uploader fence cannot be reset by this recovery record.
            let mut conn = db::open(&config.db)?;
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            abort_in(&tx, &mut record, "sync-replacement-not-published")?;
            tx.commit()?;
            return Ok("aborted");
        }
        if let Some(displaced) = record.displaced.as_ref() {
            if !displaced.inode_eq(&source) {
                bail!("sync-replacement-displaced-changed")
            }
        } else {
            record.conflict = !record.previous.stable_eq(&source)
                || !target.as_ref().is_some_and(|value| record.incoming.stable_eq(value));
            record.displaced = Some(source);
            record.published = target.filter(|value| record.incoming.inode_eq(value));
            record.state = "exchanged".into();
            let mut conn = db::open(&config.db)?;
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            write_record_in(&tx, &record, None)?;
            tx.commit()?;
        }
        preserve_entry(&directories, &record)?;
    } else {
        bail!("sync-replacement-displaced-missing")
    }
    let outcome = finish_preservation(config, &directories, &mut record)?;
    if matches!(outcome, PublishOutcome::Published { .. }) {
        // The path lock proved no cooperative publisher is still using this
        // finalizer. Make the existing upload verifier eligible immediately.
        let conn = db::open(&config.db)?;
        conn.execute("UPDATE upload_sessions SET lease_expires=0 WHERE id=? AND owner_id=? AND generation=? AND lease_token=? AND lease_fence=? AND finalizing=1",params![record.upload_id,record.owner_id,record.generation,record.lease_token,record.lease_fence])?;
        Ok("preserved")
    } else {
        Ok("conflict")
    }
}
pub fn reconcile(config: &Config) -> Result<RecoveryReport> {
    let conn = db::open_readonly(&config.db)?;
    let rows=conn.prepare("SELECT payload,state FROM sync_replacements WHERE state IN ('prepared','exchanged','preserved','blocked') ORDER BY updated,upload_id LIMIT ?")?.query_map(params![RECOVERY_BATCH as i64],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(conn);
    let mut report = RecoveryReport::default();
    for (payload, state) in rows {
        let record = decode_record(payload, state)?;
        let guard = match lock_with_wait(config, &record.namespace, &record.relative, Duration::ZERO) {
            Ok(guard) => guard,
            Err(error) if error.to_string() == "sync-replacement-busy" => {
                report.busy += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        // Re-read after taking the lock; a publisher may have completed while
        // this batch was waiting for the per-path kernel lock.
        let conn = db::open_readonly(&config.db)?;
        let current = load_in(&conn, &record.upload_id)?;
        drop(conn);
        let Some(current) =
            current.filter(|value| matches!(value.state.as_str(), "prepared" | "exchanged" | "preserved" | "blocked"))
        else {
            continue;
        };
        match recover_one(config, &guard, current.clone()) {
            Ok("preserved") => report.preserved += 1,
            Ok("aborted") => report.aborted += 1,
            Ok("conflict") => report.conflicts += 1,
            Ok(_) => {}
            Err(error) => {
                let message = error.to_string();
                let reason = if message.starts_with("sync-replacement-") {
                    message.chars().take(96).collect::<String>()
                } else {
                    "sync-replacement-recovery-failed".into()
                };
                let mut conn = db::open(&config.db)?;
                let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                let Some(mut blocked) = load_in(&tx, &current.upload_id)? else {
                    tx.commit()?;
                    continue;
                };
                if !matches!(blocked.state.as_str(), "prepared" | "exchanged" | "preserved" | "blocked") {
                    tx.commit()?;
                    continue;
                }
                blocked.state = "blocked".into();
                write_record_in(&tx, &blocked, Some(&reason))?;
                tx.commit()?;
                report.blocked += 1;
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::io::Write;
    const OWNER: &str = "sync-preserve-user";
    const NAMESPACE: &str = "home:sync-preserve-user";
    const RELATIVE: &str = "folder/report.txt";
    const UPLOAD: &str = "preserve-upload";
    const TOKEN: &str = "finalizer-token";
    fn finalizer(source: &fs::Metadata) -> Finalizer<'_> {
        Finalizer { generation: 1, token: TOKEN, fence: 7, source_meta: source }
    }
    struct Fixture {
        _temp: tempfile::TempDir,
        config: Config,
        root: PathBuf,
        spec: UploadTargetSpec,
    }
    impl Fixture {
        fn part(&self) -> PathBuf {
            self.root.join(".uploads").join(format!("{UPLOAD}.part"))
        }
        fn target(&self) -> PathBuf {
            self.root.join(RELATIVE)
        }
        fn version(&self, record: &Replacement) -> PathBuf {
            self.root.join(".versions").join(&record.version_id)
        }
        fn prepare(&self) -> (PathGuard, Replacement) {
            let guard = lock(&self.config, NAMESPACE, RELATIVE).unwrap();
            let source = fs::metadata(self.part()).unwrap();
            let record = prepare(&self.config, &guard, &self.root, UPLOAD, &self.spec, finalizer(&source)).unwrap();
            (guard, record)
        }
    }
    fn fixture() -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        db::initialize(&config).unwrap();
        let root = config.root.join("homes").join(OWNER);
        fs::create_dir_all(root.join("folder")).unwrap();
        fs::create_dir_all(root.join(".uploads")).unwrap();
        let previous = b"previous original is longer than the upload";
        let incoming = b"new";
        let target = root.join(RELATIVE);
        let part = root.join(".uploads").join(format!("{UPLOAD}.part"));
        fs::write(&target, previous).unwrap();
        fs::write(&part, incoming).unwrap();
        let old = Identity::of(&fs::metadata(&target).unwrap());
        let source = fs::metadata(&part).unwrap();
        let digest = hex::encode(Sha256::digest(incoming));
        let now = auth::now();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,'user','fixture',1073741824,'active',?)",params![OWNER,OWNER,now]).unwrap();
        conn.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,received_bytes,state,expires,created,updated,approved,lease_token,lease_expires,generation,lease_fence,finalizing,final_path,artifact_bytes,artifact_sha256) VALUES(?,?,'home','folder','report.txt',?,?,'uploading',?,?,?,1,?,?,1,7,1,?,?,?)",params![UPLOAD,OWNER,incoming.len() as i64,incoming.len() as i64,now+3600,now,now,TOKEN,now+60,RELATIVE,incoming.len() as i64,digest]).unwrap();
        conn.execute("INSERT INTO upload_publications(upload_id,owner_id,scope,target_path,source_device,source_inode,artifact_bytes,artifact_sha256,state,created,updated) VALUES(?,?,'home',?,?,?,?,?,'prepared',?,?)",params![UPLOAD,OWNER,RELATIVE,source.dev() as i64,source.ino() as i64,incoming.len() as i64,digest,now,now]).unwrap();
        drop(conn);
        let spec = UploadTargetSpec {
            path: target,
            relative: RELATIVE.into(),
            file_id: Some("stable-file-id".into()),
            revision: 7,
            size: old.size,
            mtime_ns: old.mtime_ns,
            ctime_ns: old.ctime_ns,
            device: old.device,
            inode: old.inode,
        };
        Fixture { _temp: temp, config, root, spec }
    }
    fn journal_state(f: &Fixture) -> String {
        db::open_readonly(&f.config.db)
            .unwrap()
            .query_row("SELECT state FROM sync_replacements WHERE upload_id=?", params![UPLOAD], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn replacement_retains_the_same_inode_and_later_writes_from_an_existing_descriptor() {
        let fixture = fixture();
        let mut writer = OpenOptions::new().append(true).open(fixture.target()).unwrap();
        let old_inode = writer.metadata().unwrap().ino();
        let (guard, record) = fixture.prepare();
        assert_eq!(
            publish(&fixture.config, &guard, &record).unwrap(),
            PublishOutcome::Published { version_id: record.version_id.clone() }
        );
        assert_eq!(fs::metadata(fixture.version(&record)).unwrap().ino(), old_inode);
        assert!(!fixture.part().exists());
        assert_eq!(fs::read(fixture.target()).unwrap(), b"new");
        writer.write_all(b" + late writer bytes").unwrap();
        writer.sync_all().unwrap();
        assert_eq!(
            fs::read(fixture.version(&record)).unwrap(),
            b"previous original is longer than the upload + late writer bytes"
        );
        assert_eq!(fs::read(fixture.target()).unwrap(), b"new");
        let value = publication(&fixture.config, OWNER, UPLOAD).unwrap().unwrap();
        assert_eq!(value["preserved_version"]["mutable"], true);
        assert_eq!(value["preserved_version"]["automatic_retention"], false);
        let conn = db::open(&fixture.config.db).unwrap();
        let storage: String = conn
            .query_row("SELECT storage FROM versions WHERE id=?", params![record.version_id], |row| row.get(0))
            .unwrap();
        assert_eq!(storage, format!(".versions/{}", record.version_id));
        assert!(!protects_in(&conn, UPLOAD).unwrap());
        assert_eq!(journal_state(&fixture), "preserved");
    }

    #[test]
    fn crash_before_exchange_releases_only_the_original_finalizer_and_keeps_incoming_bytes() {
        let fixture = fixture();
        let (guard, record) = fixture.prepare();
        let result = publish_with_hook(&fixture.config, &guard, &record, |stage| {
            if matches!(stage, PublishStage::BeforeExchange) { bail!("simulated-crash") } else { Ok(()) }
        });
        assert!(result.is_err());
        drop(guard);
        let report = reconcile(&fixture.config).unwrap();
        assert_eq!(report.aborted, 1);
        assert_eq!(journal_state(&fixture), "aborted");
        assert_eq!(fs::read(fixture.part()).unwrap(), b"new");
        assert_eq!(fs::read(fixture.target()).unwrap(), b"previous original is longer than the upload");
        assert!(!fixture.version(&record).exists());
        let conn = db::open(&fixture.config.db).unwrap();
        let (finalizing, fence): (i64, i64) = conn
            .query_row("SELECT finalizing,lease_fence FROM upload_sessions WHERE id=?", params![UPLOAD], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!((finalizing, fence), (0, 8));
        assert!(!protects_in(&conn, UPLOAD).unwrap());
    }

    #[test]
    fn crash_after_exchange_recovers_the_displaced_part_before_any_size_correction() {
        let fixture = fixture();
        let (guard, record) = fixture.prepare();
        let result = publish_with_hook(&fixture.config, &guard, &record, |stage| {
            if matches!(stage, PublishStage::AfterExchange) { bail!("simulated-crash") } else { Ok(()) }
        });
        assert!(result.is_err());
        let conn = db::open(&fixture.config.db).unwrap();
        assert!(protects_in(&conn, UPLOAD).unwrap());
        drop(conn);
        assert_eq!(fs::read(fixture.part()).unwrap(), b"previous original is longer than the upload");
        drop(guard);
        let report = reconcile(&fixture.config).unwrap();
        assert_eq!(report.preserved, 1);
        assert_eq!(report.blocked, 0);
        assert!(!fixture.part().exists());
        assert_eq!(fs::read(fixture.version(&record)).unwrap(), b"previous original is longer than the upload");
        assert_eq!(fs::metadata(fixture.version(&record)).unwrap().ino(), fixture.spec.inode);
        assert_eq!(fs::read(fixture.target()).unwrap(), b"new");
        assert_eq!(journal_state(&fixture), "preserved");
        let conn = db::open(&fixture.config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT lease_expires FROM upload_sessions WHERE id=?", params![UPLOAD], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn crash_after_noreplace_move_registers_the_existing_version_without_copying() {
        let fixture = fixture();
        let (guard, record) = fixture.prepare();
        let result = publish_with_hook(&fixture.config, &guard, &record, |stage| {
            if matches!(stage, PublishStage::AfterPreserve) { bail!("simulated-crash") } else { Ok(()) }
        });
        assert!(result.is_err());
        assert_eq!(journal_state(&fixture), "exchanged");
        let conn = db::open(&fixture.config.db).unwrap();
        assert_eq!(conn.query_row("SELECT count(*) FROM versions", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
        drop(conn);
        assert!(!fixture.part().exists());
        drop(guard);
        assert_eq!(reconcile(&fixture.config).unwrap().preserved, 1);
        let version_meta = fs::metadata(fixture.version(&record)).unwrap();
        assert_eq!(version_meta.ino(), fixture.spec.inode);
        let mut conn = db::open(&fixture.config.db).unwrap();
        let tx = conn.transaction().unwrap();
        commit_in(&tx, UPLOAD, None).unwrap();
        tx.commit().unwrap();
        drop(conn);
        assert_eq!(journal_state(&fixture), "committed");
        assert_eq!(reconcile(&fixture.config).unwrap().preserved, 0);
    }

    #[test]
    fn a_racing_target_is_preserved_and_never_blindly_exchanged_back() {
        let fixture = fixture();
        let (guard, record) = fixture.prepare();
        let target = fixture.target();
        let moved = fixture.root.join("saved-by-racing-writer");
        let result = publish_with_hook(&fixture.config, &guard, &record, |stage| {
            if matches!(stage, PublishStage::BeforeExchange) {
                fs::rename(&target, &moved)?;
                fs::write(&target, b"racing writer's replacement")?;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(result, PublishOutcome::Conflict { version_id: record.version_id.clone() });
        assert_eq!(fs::read(fixture.target()).unwrap(), b"new");
        assert_eq!(fs::read(fixture.version(&record)).unwrap(), b"racing writer's replacement");
        assert_eq!(fs::read(moved).unwrap(), b"previous original is longer than the upload");
        assert!(!fixture.part().exists());
        assert_eq!(journal_state(&fixture), "conflict");
        let value = receipt(&fixture.config, OWNER, UPLOAD).unwrap().unwrap();
        assert_eq!(value["error"], "sync-revision-conflict");
        assert_eq!(value["publication"]["preserved_version"]["id"], record.version_id);
        let conn = db::open(&fixture.config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT state FROM upload_sessions WHERE id=?", params![UPLOAD], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "revoked"
        );
    }

    #[test]
    fn a_newer_writer_after_exchange_keeps_its_destination_and_the_displaced_inode_survives() {
        let fixture = fixture();
        let (guard, record) = fixture.prepare();
        let target = fixture.target();
        let incoming_saved = fixture.root.join("incoming-saved-by-writer");
        let result = publish_with_hook(&fixture.config, &guard, &record, |stage| {
            if matches!(stage, PublishStage::AfterExchange) {
                fs::rename(&target, &incoming_saved)?;
                fs::write(&target, b"newest destination")?;
            }
            Ok(())
        })
        .unwrap();
        assert!(matches!(result, PublishOutcome::Conflict { .. }));
        assert_eq!(fs::read(target).unwrap(), b"newest destination");
        assert_eq!(fs::read(incoming_saved).unwrap(), b"new");
        assert_eq!(fs::read(fixture.version(&record)).unwrap(), b"previous original is longer than the upload");
        let value = publication(&fixture.config, OWNER, UPLOAD).unwrap().unwrap();
        assert_eq!(value["source"]["inode"], record.incoming.inode);
        assert_ne!(value["source"]["inode"], fs::metadata(fixture.target()).unwrap().ino());
    }

    #[test]
    fn a_version_collision_blocks_cleanup_and_recovery_keeps_the_actual_displaced_identity() {
        let fixture = fixture();
        let (guard, record) = fixture.prepare();
        let version = fixture.version(&record);
        let result = publish_with_hook(&fixture.config, &guard, &record, |stage| {
            if matches!(stage, PublishStage::AfterExchange) {
                fs::write(&version, b"existing version collision")?;
            }
            Ok(())
        });
        assert!(result.is_err());
        drop(guard);
        let report = reconcile(&fixture.config).unwrap();
        assert_eq!(report.blocked, 1);
        assert_eq!(journal_state(&fixture), "blocked");
        let conn = db::open(&fixture.config.db).unwrap();
        assert!(protects_in(&conn, UPLOAD).unwrap());
        let current = load_in(&conn, UPLOAD).unwrap().unwrap();
        assert_eq!(current.displaced.unwrap().inode, fixture.spec.inode);
        drop(conn);
        assert_eq!(fs::read(fixture.part()).unwrap(), b"previous original is longer than the upload");
        assert_eq!(fs::read(&version).unwrap(), b"existing version collision");
        fs::remove_file(&version).unwrap();
        assert_eq!(reconcile(&fixture.config).unwrap().preserved, 1);
        assert_eq!(fs::read(&version).unwrap(), b"previous original is longer than the upload");
    }

    #[test]
    fn generic_startup_expiry_cancel_and_length_repair_keep_blocked_original_and_reservation() {
        let fixture = fixture();
        let (guard, record) = fixture.prepare();
        let version = fixture.version(&record);
        publish_with_hook(&fixture.config, &guard, &record, |stage| {
            if matches!(stage, PublishStage::AfterExchange) {
                fs::write(&version, b"existing collision")?;
            }
            Ok(())
        })
        .unwrap_err();
        drop(guard);
        assert_eq!(reconcile(&fixture.config).unwrap().blocked, 1);
        let conn = db::open(&fixture.config.db).unwrap();
        conn.execute("INSERT INTO quota_reservations(id,user_id,scope,bytes,created,expires) VALUES('blocked-reservation',?,'home',3,1,2)",params![OWNER]).unwrap();
        conn.execute("UPDATE upload_sessions SET finalizing=0,lease_token=NULL,lease_expires=0,expires=2,updated=1,reservation_id='blocked-reservation' WHERE id=?",params![UPLOAD]).unwrap();
        drop(conn);
        crate::uploads::reconcile_upload_sessions_on_startup(&fixture.config).unwrap();
        assert_eq!(fs::read(fixture.part()).unwrap(), b"previous original is longer than the upload");
        assert_eq!(fs::read(version).unwrap(), b"existing collision");
        let user = crate::public_files::principal(&fixture.config, OWNER, None).unwrap();
        let conn = db::open(&fixture.config.db).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'", []).unwrap();
        drop(conn);
        assert_eq!(
            crate::uploads::cancel(&fixture.config, &user, UPLOAD).unwrap_err().to_string(),
            "upload-lease-conflict"
        );
        let conn = db::open(&fixture.config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT state FROM upload_sessions WHERE id=?", params![UPLOAD], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "uploading"
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM quota_reservations WHERE id='blocked-reservation'", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn an_old_finalizer_cannot_prepare_or_publish_using_a_replacement_owners_fence() {
        let fixture = fixture();
        let guard = lock(&fixture.config, NAMESPACE, RELATIVE).unwrap();
        let source = fs::metadata(fixture.part()).unwrap();
        let wrong = Finalizer { generation: 0, token: TOKEN, fence: 7, source_meta: &source };
        assert_eq!(
            prepare(&fixture.config, &guard, &fixture.root, UPLOAD, &fixture.spec, wrong).unwrap_err().to_string(),
            "sync-replacement-lease-lost"
        );
        let record =
            prepare(&fixture.config, &guard, &fixture.root, UPLOAD, &fixture.spec, finalizer(&source)).unwrap();
        let conn = db::open(&fixture.config.db).unwrap();
        conn.execute("UPDATE upload_sessions SET lease_fence=8,lease_token='new-owner' WHERE id=?", params![UPLOAD])
            .unwrap();
        drop(conn);
        assert_eq!(publish(&fixture.config, &guard, &record).unwrap_err().to_string(), "sync-replacement-lease-lost");
        drop(guard);
        assert_eq!(reconcile(&fixture.config).unwrap().aborted, 1);
        let conn = db::open(&fixture.config.db).unwrap();
        let token: String = conn
            .query_row("SELECT lease_token FROM upload_sessions WHERE id=?", params![UPLOAD], |row| row.get(0))
            .unwrap();
        assert_eq!(token, "new-owner");
        assert_eq!(fs::read(fixture.target()).unwrap(), b"previous original is longer than the upload");
    }

    #[test]
    fn a_same_inode_same_size_change_after_hashing_cannot_be_adopted_as_the_incoming_version() {
        let fixture = fixture();
        let guard = lock(&fixture.config, NAMESPACE, RELATIVE).unwrap();
        let hashed_meta = fs::metadata(fixture.part()).unwrap();
        fs::write(fixture.part(), b"bad").unwrap();
        File::open(fixture.part())
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(hashed_meta.modified().unwrap()))
            .unwrap();
        assert_eq!(
            prepare(&fixture.config, &guard, &fixture.root, UPLOAD, &fixture.spec, finalizer(&hashed_meta))
                .unwrap_err()
                .to_string(),
            "sync-replacement-incoming-changed"
        );
        assert_eq!(fs::read(fixture.target()).unwrap(), b"previous original is longer than the upload");
        assert_eq!(fs::read(fixture.part()).unwrap(), b"bad");
        let conn = db::open(&fixture.config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM sync_replacements", [], |row| row.get::<_, i64>(0)).unwrap(),
            0
        );
    }

    #[test]
    fn committed_publication_metadata_is_fixed_even_if_the_path_changes_before_retry() {
        let fixture = fixture();
        let (guard, record) = fixture.prepare();
        publish(&fixture.config, &guard, &record).unwrap();
        let publication_before = publication(&fixture.config, OWNER, UPLOAD).unwrap().unwrap();
        let mut conn = db::open(&fixture.config.db).unwrap();
        let tx = conn.transaction().unwrap();
        commit_in(&tx, UPLOAD, None).unwrap();
        tx.commit().unwrap();
        drop(conn);
        drop(guard);
        fs::write(fixture.target(), b"a completely different later version").unwrap();
        let replay = receipt(&fixture.config, OWNER, UPLOAD).unwrap().unwrap();
        assert_eq!(replay["publication"], publication_before);
        assert!(receipt(&fixture.config, "another-user", UPLOAD).unwrap().is_none());
        let conn = db::open(&fixture.config.db).unwrap();
        conn.execute("DELETE FROM upload_sessions WHERE id=?", params![UPLOAD]).unwrap();
        drop(conn);
        assert_eq!(receipt(&fixture.config, OWNER, UPLOAD).unwrap().unwrap(), replay);
        let conn = db::open(&fixture.config.db).unwrap();
        let automatic:i64=conn.query_row("SELECT count(*) FROM versions WHERE NOT EXISTS (SELECT 1 FROM sync_replacements replacement WHERE replacement.version_id=versions.id)",[],|row|row.get(0)).unwrap();
        assert_eq!(automatic, 0);
    }

    #[test]
    fn first_upload_receipts_are_bound_to_the_published_identity_and_cannot_be_overwritten() {
        let fixture = fixture();
        fs::remove_file(fixture.target()).unwrap();
        fs::rename(fixture.part(), fixture.target()).unwrap();
        let published = fs::metadata(fixture.target()).unwrap();
        let identity = Identity::of(&published);
        let digest = hex::encode(Sha256::digest(b"new"));
        let response = json!({"v":1,"id":UPLOAD,"state":"complete","object":{"file_id":"created-file","revision":1,"path":RELATIVE,"size":3,"mtime_ns":identity.mtime_ns,"ctime_ns":identity.ctime_ns,"etag":crate::sync_catalog::metadata_etag(&published)}});
        let mut conn = db::open(&fixture.config.db).unwrap();
        let tx = conn.transaction().unwrap();
        tx.execute("UPDATE upload_sessions SET state='complete',finalizing=0 WHERE id=?", params![UPLOAD]).unwrap();
        tx.execute("UPDATE upload_publications SET state='committed' WHERE upload_id=?", params![UPLOAD]).unwrap();
        store_upload_receipt_in(&tx, OWNER, NAMESPACE, UPLOAD, &published, &digest, &response).unwrap();
        store_upload_receipt_in(&tx, OWNER, NAMESPACE, UPLOAD, &published, &digest, &response).unwrap();
        tx.commit().unwrap();
        drop(conn);
        assert_eq!(upload_receipt(&fixture.config, OWNER, UPLOAD).unwrap().unwrap(), response);
        let conn = db::open(&fixture.config.db).unwrap();
        let mut different = response.clone();
        different["object"]["revision"] = json!(2);
        assert_eq!(
            store_upload_receipt_in(&conn, OWNER, NAMESPACE, UPLOAD, &published, &digest, &different)
                .unwrap_err()
                .to_string(),
            "sync-replacement-receipt-conflict"
        );
        drop(conn);
        fs::write(fixture.target(), b"later writer bytes").unwrap();
        assert_eq!(upload_receipt(&fixture.config, OWNER, UPLOAD).unwrap().unwrap(), response);
        assert!(upload_receipt(&fixture.config, "other", UPLOAD).unwrap().is_none());
        let conn = db::open(&fixture.config.db).unwrap();
        conn.execute("DELETE FROM upload_sessions WHERE id=?", params![UPLOAD]).unwrap();
        drop(conn);
        assert_eq!(upload_receipt(&fixture.config, OWNER, UPLOAD).unwrap().unwrap(), response);
    }

    #[test]
    fn first_upload_receipt_rejects_a_different_inode_even_with_the_same_bytes() {
        let fixture = fixture();
        let other = fixture.root.join("other.txt");
        fs::write(&other, b"new").unwrap();
        let published = fs::metadata(&other).unwrap();
        let conn = db::open(&fixture.config.db).unwrap();
        conn.execute("UPDATE upload_sessions SET state='complete',finalizing=0 WHERE id=?", params![UPLOAD]).unwrap();
        conn.execute("UPDATE upload_publications SET state='committed' WHERE upload_id=?", params![UPLOAD]).unwrap();
        assert_eq!(
            store_upload_receipt_in(
                &conn,
                OWNER,
                NAMESPACE,
                UPLOAD,
                &published,
                &hex::encode(Sha256::digest(b"new")),
                &json!({"v":1,"id":UPLOAD,"state":"complete"})
            )
            .unwrap_err()
            .to_string(),
            "sync-revision-conflict"
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM sync_upload_receipts", [], |row| row.get::<_, i64>(0)).unwrap(),
            0
        );
    }

    #[test]
    fn locks_are_private_bounded_and_deduplicate_stripe_collisions_for_renames() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        let mut seen = std::collections::BTreeMap::new();
        let mut collision = None;
        for index in 0..20_000 {
            let path = format!("file-{index}");
            if let Some(previous) = seen.insert(stripe(NAMESPACE, &path), path.clone()) {
                collision = Some((previous, path));
                break;
            }
        }
        let (left, right) = collision.unwrap();
        let guards = lock_many(&config, NAMESPACE, &[&right, &left, &right]).unwrap();
        assert_eq!(guards.len(), 1);
        assert_eq!(
            lock_with_wait(&config, NAMESPACE, &left, Duration::ZERO).err().unwrap().to_string(),
            "sync-replacement-busy"
        );
        let directory = config.root.join(".sync-locks");
        assert_eq!(fs::metadata(&directory).unwrap().permissions().mode() & 0o777, 0o700);
        let files = fs::read_dir(&directory).unwrap().collect::<io::Result<Vec<_>>>().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(fs::metadata(files[0].path()).unwrap().permissions().mode() & 0o777, 0o600);
        drop(guards);
        assert!(lock_with_wait(&config, NAMESPACE, &left, Duration::ZERO).is_ok());
    }

    #[test]
    fn lock_child_probe() {
        let Some(root) = std::env::var_os("SHNAS_SYNC_REPLACEMENT_LOCK_TEST_ROOT") else { return };
        let config = Config::test(Path::new(&root));
        let started = Instant::now();
        assert_eq!(
            lock_with_wait(&config, NAMESPACE, RELATIVE, Duration::from_millis(100)).err().unwrap().to_string(),
            "sync-replacement-busy"
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }
    #[test]
    fn a_different_process_cannot_enter_the_same_path_while_the_guard_is_live() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        let guard = lock(&config, NAMESPACE, RELATIVE).unwrap();
        let executable =
            std::env::current_exe().or_else(|_| fs::canonicalize(std::env::args_os().next().unwrap())).unwrap();
        let output = std::process::Command::new(executable)
            .env_clear()
            .env("SHNAS_SYNC_REPLACEMENT_LOCK_TEST_ROOT", temp.path())
            .args(["--exact", "sync_replace::tests::lock_child_probe", "--nocapture"])
            .output()
            .unwrap();
        assert!(output.status.success(), "child probe failed: {}", String::from_utf8_lossy(&output.stderr));
        drop(guard);
        assert!(lock_with_wait(&config, NAMESPACE, RELATIVE, Duration::ZERO).is_ok());
    }

    #[test]
    fn a_symlinked_lock_directory_is_not_followed() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, config.root.join(".sync-locks")).unwrap();
        assert!(lock(&config, NAMESPACE, RELATIVE).is_err());
        assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
    }
}
