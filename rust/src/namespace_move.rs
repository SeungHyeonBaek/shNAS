//! Durable namespace relocation. Namespace IDs stay stable while a verified
//! physical root is switched. A copied tree alone never authorizes a cutover:
//! the source must first be protected against existing writers by the kernel.
//! The source is retained after commit; this module has no source deletion API.

use crate::{
    auth,
    config::Config,
    db, jobs, security, security_stepup,
    storage_backend::{
        native::{self, TargetIdentity},
        BackendKind,
    },
};
use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

#[path = "namespace_move_jobs.rs"]
mod api;
#[path = "namespace_move_fs.rs"]
mod tree;
#[cfg(test)]
pub(crate) use api::test_api_fixture;
pub use api::{enqueue, job_status, prepare, run_cli, status};

const KIND: &str = "storage.move";
const REVIEW_TTL: i64 = 300;
const OBSERVATION_TTL: i64 = 300;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    path: PathBuf,
    backend: BackendKind,
    dataset: Option<String>,
    native_id: String,
    filesystem_id: String,
}
impl Endpoint {
    fn matches(&self, identity: &TargetIdentity) -> bool {
        self.path == identity.path
            && self.backend == identity.backend
            && self.dataset == identity.dataset
            && self.native_id == identity.native_id
            && self.filesystem_id == identity.filesystem_id
    }
    fn inspect(&self) -> Result<TargetIdentity> {
        native::protected_ancestors(self.path.parent().context("namespace-move-path-invalid")?)?;
        let identity = native::inspect_target(&self.path)?;
        if !self.matches(&identity) {
            bail!("namespace-move-native-identity-changed");
        }
        Ok(identity)
    }
}
fn default_bytes() -> u64 {
    1024 * 1024 * 1024 * 1024
}
fn default_entries() -> usize {
    100_000
}
fn default_retention() -> i64 {
    30 * 86400
}
fn default_deadline() -> u64 {
    3600
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveBinding {
    namespace: String,
    target_id: String,
    generation: i64,
    source: Endpoint,
    target: Endpoint,
    external_exports: ExternalExports,
    #[serde(default = "default_bytes")]
    max_bytes: u64,
    #[serde(default = "default_entries")]
    max_entries: usize,
    #[serde(default = "default_retention")]
    retention_seconds: i64,
    #[serde(default = "default_deadline")]
    deadline_seconds: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ExternalExports {
    None,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    v: u8,
    bindings: Vec<MoveBinding>,
}
struct LoadedPolicy {
    policy: Policy,
    sha256: String,
}

fn namespace_valid(value: &str) -> bool {
    value == "shared"
        || value
            .split_once(':')
            .is_some_and(|(kind, id)| matches!(kind, "home" | "team") && safe_id(id))
}
fn safe_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !matches!(value, "." | "..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn checked_id(value: &str) -> Result<()> {
    if uuid::Uuid::parse_str(value)
        .ok()
        .is_none_or(|id| id.to_string() != value)
    {
        bail!("namespace-move-id-invalid");
    }
    Ok(())
}
fn relative_root(config: &Config, path: &Path) -> Result<String> {
    let relative = path
        .strip_prefix(&config.root)
        .context("namespace-move-path-outside-root")?;
    if relative.as_os_str().is_empty()
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        bail!("namespace-move-path-invalid");
    }
    let text = relative.to_str().context("namespace-move-path-invalid")?;
    if text.len() > 4096 || text.chars().any(char::is_control) {
        bail!("namespace-move-path-invalid");
    }
    Ok(text.into())
}
fn checked_relative(value: &str) -> Result<PathBuf> {
    let path = Path::new(value);
    if value.is_empty()
        || value.len() > 4096
        || value.chars().any(char::is_control)
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        bail!("namespace-move-path-invalid");
    }
    Ok(path.into())
}
fn stable_identity(left: &TargetIdentity, right: &TargetIdentity) -> bool {
    left.path == right.path
        && left.backend == right.backend
        && left.dataset == right.dataset
        && left.native_id == right.native_id
        && left.filesystem_id == right.filesystem_id
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Location {
    namespace: String,
    generation: i64,
    relative_root: String,
    identity: TargetIdentity,
    move_id: String,
    state: String,
    updated: i64,
}
fn location_mac(config: &Config, value: &Location) -> Result<[u8; 32]> {
    let mut data = b"shnas/namespace-location/v1\0".to_vec();
    data.extend(serde_json::to_vec(value)?);
    Ok(security::hmac_sha256(config.secret.as_ref(), &data))
}
fn location(conn: &Connection, config: &Config, namespace: &str) -> Result<Option<Location>> {
    let row=conn.query_row("SELECT generation,relative_root,identity_json,move_id,state,updated,record_mac FROM namespace_locations WHERE namespace=?",params![namespace],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?,row.get::<_,String>(4)?,row.get::<_,i64>(5)?,row.get::<_,Vec<u8>>(6)?))).optional()?;
    let Some((generation, relative_root, identity, move_id, state, updated, mac)) = row else {
        return Ok(None);
    };
    if identity.len() > 16 * 1024
        || generation <= 0
        || !matches!(state.as_str(), "active" | "activating")
    {
        bail!("namespace-location-invalid");
    }
    checked_id(&move_id)?;
    checked_relative(&relative_root)?;
    let record = Location {
        namespace: namespace.into(),
        generation,
        relative_root,
        identity: serde_json::from_str(&identity).context("namespace-location-invalid")?,
        move_id,
        state,
        updated,
    };
    let expected = location_mac(config, &record)?;
    if mac.len() != 32 || !bool::from(mac.ct_eq(expected.as_slice())) {
        bail!("namespace-location-authentication-failed");
    }
    Ok(Some(record))
}
fn write_location(
    conn: &rusqlite::Transaction<'_>,
    config: &Config,
    value: &Location,
) -> Result<()> {
    let mac = location_mac(config, value)?;
    conn.execute("INSERT INTO namespace_locations(namespace,generation,relative_root,identity_json,move_id,state,updated,record_mac) VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(namespace) DO UPDATE SET generation=excluded.generation,relative_root=excluded.relative_root,identity_json=excluded.identity_json,move_id=excluded.move_id,state=excluded.state,updated=excluded.updated,record_mac=excluded.record_mac",params![value.namespace,value.generation,value.relative_root,serde_json::to_string(&value.identity)?,value.move_id,value.state,value.updated,mac.as_slice()])?;
    // A native capability observation belongs to a physical root, not merely
    // its stable namespace ID. Re-observation against the current host policy
    // is required after publication or an explicit mount identity refresh.
    conn.execute("UPDATE native_storage_bindings SET state='unavailable',reason='namespace-location-changed' WHERE namespace=?", params![value.namespace])?;
    // Fence walks and extraction that began on the retained source. The signed
    // location and all catalog invalidations must become visible together.
    crate::catalog::invalidate_root_in(
        conn,
        &value.namespace,
        &format!("namespace-location:{}", hex::encode(mac)),
    )?;
    Ok(())
}

/// Compare this token in the same short transaction that publishes an
/// observation. It performs no filesystem or subprocess work. It is not an
/// authorization decision: callers must separately resolve the current root.
pub(crate) fn root_observation_token(
    conn: &Connection,
    config: &Config,
    namespace: &str,
) -> Result<Vec<u8>> {
    let legacy = default_root(conn, config, namespace)?;
    let mapped = location(conn, config, namespace)?;
    let barrier = conn
        .query_row(
            "SELECT move_id,source_generation FROM namespace_write_barriers WHERE namespace=?",
            params![namespace],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()?;
    Ok(serde_json::to_vec(&(legacy, mapped, barrier))?)
}

/// Cross-module regression fixtures publish a signed record through the real
/// writer. This helper never claims a native filesystem was inspected.
#[cfg(test)]
pub(crate) fn test_publish_root(
    config: &Config,
    namespace: &str,
    target: &TargetIdentity,
) -> Result<()> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    write_location(
        &tx,
        config,
        &Location {
            namespace: namespace.into(),
            generation: 1,
            relative_root: relative_root(config, &target.path)?,
            identity: target.clone(),
            move_id: uuid::Uuid::new_v4().to_string(),
            state: "active".into(),
            updated: auth::now(),
        },
    )?;
    tx.commit()?;
    Ok(())
}

/// Add this after a caller's existing current-principal/current-ACL decision.
/// Unmapped namespaces preserve their legacy root. A corrupt/stale mapping
/// never silently falls back to the old source, which could split writes.
pub fn resolve_root(
    conn: &Connection,
    config: &Config,
    namespace: &str,
    default_root: &Path,
    write: bool,
) -> Result<PathBuf> {
    if !namespace_valid(namespace) {
        bail!("namespace-move-namespace-invalid");
    }
    relative_root(config, default_root)?;
    if write
        && conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM namespace_write_barriers WHERE namespace=?)",
            params![namespace],
            |row| row.get::<_, bool>(0),
        )?
    {
        bail!("namespace-move-write-barrier");
    }
    let Some(mapped) = location(conn, config, namespace)? else {
        return Ok(default_root.into());
    };
    if mapped.state != "active" {
        bail!("namespace-move-activating");
    }
    let root = config.root.join(checked_relative(&mapped.relative_root)?);
    let file = native::checked_directory(&root)?;
    let meta = file.metadata()?;
    if meta.dev() != mapped.identity.device || meta.ino() != mapped.identity.inode {
        bail!("namespace-location-identity-changed");
    }
    Ok(root)
}
fn default_root(conn: &Connection, config: &Config, namespace: &str) -> Result<PathBuf> {
    if !namespace_valid(namespace) {
        bail!("namespace-move-namespace-invalid");
    }
    if namespace == "shared" {
        return Ok(config.root.join("shared"));
    }
    if let Some(owner) = namespace.strip_prefix("home:") {
        if !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM users WHERE id=?)",
            params![owner],
            |row| row.get::<_, bool>(0),
        )? {
            bail!("user-not-found");
        }
        return Ok(config.root.join("homes").join(owner));
    }
    let team = namespace
        .strip_prefix("team:")
        .context("namespace-move-namespace-invalid")?;
    let storage = conn
        .query_row(
            "SELECT storage FROM team_folders WHERE id=?",
            params![team],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .context("folder-not-found")?;
    let root = config.root.join("teams").join(checked_relative(&storage)?);
    relative_root(config, &root)?;
    Ok(root)
}
/// Background workers use namespace IDs, not a cached path from before a move.
pub fn namespace_root(config: &Config, namespace: &str, write: bool) -> Result<PathBuf> {
    let conn = db::open_readonly(&config.db)?;
    namespace_root_in(&conn, config, namespace, write)
}
/// Transaction-aware variant for mutations and background jobs. This does not
/// replace the caller's current user/namespace permission check.
pub fn namespace_root_in(
    conn: &Connection,
    config: &Config,
    namespace: &str,
    write: bool,
) -> Result<PathBuf> {
    resolve_root(
        conn,
        config,
        namespace,
        &default_root(conn, config, namespace)?,
        write,
    )
}
/// Existing deletion code must use a retention-aware purge before it can
/// delete either a migrated destination or a deliberately retained source.
pub fn require_deletion_allowed(conn: &Connection, namespace: &str) -> Result<()> {
    if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM namespace_moves WHERE namespace=? AND phase!='cancelled') OR EXISTS(SELECT 1 FROM namespace_locations WHERE namespace=?)",
        params![namespace, namespace],
        |row| row.get::<_, bool>(0),
    )? {
        bail!("namespace-move-retention-active");
    }
    Ok(())
}

/// An explicitly invoked host-root operation may refresh ephemeral mount
/// identity after a completed move and remount. This never changes namespace
/// generation/path, activates an unfinished move, or falls back to its source.
/// Stable native IDs and the current root-owned policy must still agree.
pub fn refresh_locations(config: &Config) -> Result<Value> {
    if unsafe { libc::geteuid() } != 0 {
        bail!("namespace-move-host-root-required");
    }
    let policy = load_policy(config)?;
    let conn = db::open_readonly(&config.db)?;
    let namespaces = conn
        .prepare("SELECT namespace FROM namespace_locations ORDER BY namespace")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if namespaces.len() > 256 {
        bail!("namespace-location-refresh-budget");
    }
    drop(conn);
    let mut output = Vec::new();
    for namespace in namespaces {
        let result = (|| -> Result<Value> {
            let conn = db::open_readonly(&config.db)?;
            let original =
                location(&conn, config, &namespace)?.context("namespace-location-missing")?;
            if original.state != "active" {
                bail!("namespace-move-activating-review-required");
            }
            let completed:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM namespace_moves WHERE id=? AND namespace=? AND phase='committed' AND target_generation=? AND target_relative=?)",params![original.move_id,namespace,original.generation,original.relative_root],|row|row.get(0))?;
            if !completed {
                bail!("namespace-location-completed-move-required");
            }
            let binding = policy
                .policy
                .bindings
                .iter()
                .find(|binding| {
                    binding.namespace == namespace && binding.target.matches(&original.identity)
                })
                .context("namespace-location-root-policy-binding-required")?;
            if relative_root(config, &binding.target.path)? != original.relative_root {
                bail!("namespace-location-root-policy-binding-required");
            }
            drop(conn);
            let native_lock = native::registered_namespace_lock(&namespace)?;
            private_container(binding, true)?;
            let source = binding.source.inspect()?;
            let target = binding.target.inspect()?;
            if !native::read_only(&source)? || native::read_only(&target)? {
                bail!("namespace-location-readonly-contract-changed");
            }
            if target.mount.security_options != original.identity.mount.security_options {
                bail!("namespace-location-mount-security-changed");
            }
            if native::checked_directory(&source.path)?.metadata()?.uid() != 0
                || native::checked_directory(&target.path)?.metadata()?.uid() != 0
            {
                bail!("namespace-location-root-owner-required");
            }
            if load_policy(config)?.sha256 != policy.sha256 {
                bail!("namespace-move-root-policy-changed");
            }
            native_lock.check()?;
            let pin = native::checked_directory(&target.path)?;
            let meta = pin.metadata()?;
            if meta.dev() != target.device || meta.ino() != target.inode {
                bail!("namespace-location-identity-changed");
            }
            let mut conn = db::open(&config.db)?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current =
                location(&tx, config, &namespace)?.context("namespace-location-missing")?;
            if serde_json::to_vec(&current)? != serde_json::to_vec(&original)? {
                bail!("namespace-location-generation-changed");
            }
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM namespace_write_barriers WHERE namespace=?)",
                params![namespace],
                |row| row.get::<_, bool>(0),
            )? {
                bail!("namespace-move-write-barrier");
            }
            let changed = current.identity != target;
            let mut refreshed = current;
            refreshed.identity = target;
            refreshed.updated = auth::now();
            write_location(&tx, config, &refreshed)?;
            tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(NULL,'storage.move.location-refreshed',?,?,?)",params![namespace,json!({"move_id":original.move_id,"generation":original.generation,"mount_identity_changed":changed,"native_identity_verified":true,"path_changed":false}).to_string(),auth::now()])?;
            tx.commit()?;
            jobs::wake(config);
            Ok(
                json!({"namespace":namespace,"state":if changed{"refreshed"}else{"verified"},"generation":original.generation,"relative_root":original.relative_root,"native_identity_verified":true}),
            )
        })();
        output.push(match result{Ok(value)=>value,Err(error)=>json!({"namespace":namespace,"state":"unavailable","reason":error.to_string().chars().take(256).collect::<String>()})});
    }
    Ok(
        json!({"v":1,"locations":output,"filesystem_modified":false,"unfinished_moves_activated":false}),
    )
}

fn validate_policy(config: &Config, policy: &Policy) -> Result<()> {
    if policy.v != 1 || policy.bindings.is_empty() || policy.bindings.len() > 256 {
        bail!("namespace-move-policy-invalid");
    }
    let mut targets = BTreeSet::new();
    for binding in &policy.bindings {
        if !namespace_valid(&binding.namespace)
            || !safe_id(&binding.target_id)
            || !targets.insert((binding.namespace.clone(), binding.target_id.clone()))
            || binding.generation <= 0
            || binding.max_bytes == 0
            || binding.max_bytes > 16 * 1024 * 1024 * 1024 * 1024
            || !(1..=1_000_000).contains(&binding.max_entries)
            || !(86400..=10 * 365 * 86400).contains(&binding.retention_seconds)
            || !(10..=86400).contains(&binding.deadline_seconds)
        {
            bail!("namespace-move-policy-invalid");
        }
        for endpoint in [&binding.source, &binding.target] {
            relative_root(config, &endpoint.path)?;
            if !matches!(endpoint.backend, BackendKind::Btrfs | BackendKind::Zfs)
                || endpoint.native_id.is_empty()
                || endpoint.native_id.len() > 128
                || endpoint.filesystem_id.is_empty()
                || endpoint.filesystem_id.len() > 128
            {
                bail!("namespace-move-kernel-barrier-unsupported");
            }
            if endpoint.backend == BackendKind::Zfs
                && endpoint
                    .dataset
                    .as_deref()
                    .is_none_or(|value| !value.split('/').all(safe_id))
            {
                bail!("namespace-move-dataset-invalid");
            }
            if endpoint.backend == BackendKind::Btrfs && endpoint.dataset.is_some() {
                bail!("namespace-move-dataset-invalid");
            }
        }
        let parent = binding
            .target
            .path
            .parent()
            .context("namespace-move-private-container-required")?;
        if parent == config.root
            || binding.source.path.starts_with(parent)
            || parent.starts_with(&binding.source.path)
        {
            bail!("namespace-move-source-target-overlap");
        }
    }
    for (i, left) in policy.bindings.iter().enumerate() {
        for right in &policy.bindings[i + 1..] {
            let a = left
                .target
                .path
                .parent()
                .context("namespace-move-path-invalid")?;
            let b = right
                .target
                .path
                .parent()
                .context("namespace-move-path-invalid")?;
            if a.starts_with(b)
                || b.starts_with(a)
                || a.starts_with(&right.source.path)
                || right.source.path.starts_with(a)
                || b.starts_with(&left.source.path)
                || left.source.path.starts_with(b)
            {
                bail!("namespace-move-policy-target-overlap");
            }
        }
    }
    Ok(())
}
fn load_policy(config: &Config) -> Result<LoadedPolicy> {
    let path = std::env::var_os("NAS_NAMESPACE_MOVE_POLICY")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/etc/shnas/namespace-moves.json"));
    let raw = native::root_policy_bytes(&path)?;
    let policy: Policy = serde_json::from_slice(&raw).context("namespace-move-policy-invalid")?;
    validate_policy(config, &policy)?;
    Ok(LoadedPolicy {
        policy,
        sha256: hex::encode(security::sha256(&raw)),
    })
}
fn private_container(binding: &MoveBinding, active: bool) -> Result<File> {
    let parent = binding
        .target
        .path
        .parent()
        .context("namespace-move-private-container-required")?;
    native::protected_ancestors(parent)?;
    let file = native::checked_directory(parent)?;
    let meta = file.metadata()?;
    if meta.uid() != 0 || meta.mode() & 0o777 != if active { 0o755 } else { 0o700 } {
        bail!("namespace-move-private-container-required");
    }
    let names = fs::read_dir(parent)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<std::io::Result<Vec<_>>>()?;
    if names.len() != 1 || Some(names[0].as_os_str()) != binding.target.path.file_name() {
        bail!("namespace-move-container-not-dedicated");
    }
    Ok(file)
}
fn same_live_source(
    config: &Config,
    conn: &Connection,
    binding: &MoveBinding,
    allow_activating: bool,
) -> Result<i64> {
    let mapped = location(conn, config, &binding.namespace)?;
    let (root, generation) = if let Some(mapped) = mapped {
        if mapped.state != "active" && !allow_activating {
            bail!("namespace-move-activating");
        }
        (
            config.root.join(checked_relative(&mapped.relative_root)?),
            mapped.generation,
        )
    } else {
        (default_root(conn, config, &binding.namespace)?, 0)
    };
    if fs::canonicalize(root)? != binding.source.path {
        bail!("namespace-move-source-location-changed");
    }
    Ok(generation)
}
fn disjoint_namespaces(config: &Config, conn: &Connection, binding: &MoveBinding) -> Result<()> {
    let mut namespaces = vec!["shared".to_owned()];
    for (sql, prefix) in [
        ("SELECT id FROM users", "home:"),
        ("SELECT id FROM team_folders", "team:"),
    ] {
        let mut query = conn.prepare(sql)?;
        for row in query.query_map([], |row| row.get::<_, String>(0))? {
            namespaces.push(format!("{prefix}{}", row?));
        }
    }
    let parent = binding
        .target
        .path
        .parent()
        .context("namespace-move-private-container-required")?;
    for namespace in namespaces {
        if namespace == binding.namespace {
            continue;
        }
        let original = default_root(conn, config, &namespace)?;
        let root = location(conn, config, &namespace)?
            .map(|location| config.root.join(location.relative_root))
            .unwrap_or(original);
        if parent.starts_with(&root)
            || root.starts_with(parent)
            || binding.source.path.starts_with(&root)
            || root.starts_with(&binding.source.path)
        {
            bail!("namespace-move-namespace-overlap");
        }
    }
    Ok(())
}
fn free_bytes(path: &Path) -> Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(name.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let stat = unsafe { stat.assume_init() };
    (stat.f_bavail as u64)
        .checked_mul(stat.f_frsize as u64)
        .context("namespace-move-size-overflow")
}
fn same_quota_contract(source: &TargetIdentity, target: &TargetIdentity) -> Result<Value> {
    // Dataset properties alone cannot establish the encryption contract of
    // two different block-storage stacks. Keep the initial adapter within one
    // filesystem/pool until a verified LUKS/vdev adapter can attest both sides.
    if source.backend != target.backend || source.filesystem_id != target.filesystem_id {
        bail!("namespace-move-cross-filesystem-encryption-unverified");
    }
    if source.mount.security_options != target.mount.security_options {
        bail!("namespace-move-mount-security-mismatch");
    }
    let a = native::migration_quota_contract(source)?;
    let b = native::migration_quota_contract(target)?;
    if a != b {
        bail!("namespace-move-quota-or-encryption-mismatch");
    }
    Ok(a)
}

/// Root-only, read-only filesystem preflight. Observation writes only the
/// product database; it does not create a pool/subvolume or change a property.
pub fn observe(config: &Config) -> Result<Value> {
    if unsafe { libc::geteuid() } != 0 {
        bail!("namespace-move-host-root-required");
    }
    let policy = load_policy(config)?;
    let conn = db::open_readonly(&config.db)?;
    let mut rows = Vec::new();
    for binding in &policy.policy.bindings {
        let result = (|| -> Result<(TargetIdentity, TargetIdentity, Value)> {
            if binding.namespace == "shared" {
                bail!("namespace-move-smb-remap-unimplemented");
            }
            let generation = same_live_source(config, &conn, binding, false)?;
            disjoint_namespaces(config, &conn, binding)?;
            let source = binding.source.inspect()?;
            let target = binding.target.inspect()?;
            private_container(binding, false)?;
            native::single_native_scope(&source)?;
            native::single_native_scope(&target)?;
            if native::checked_directory(&source.path)?.metadata()?.uid() != 0 {
                bail!("namespace-move-source-root-owner-required");
            }
            if native::read_only(&source)? || native::read_only(&target)? {
                bail!("namespace-move-preexisting-readonly");
            }
            let quota = same_quota_contract(&source, &target)?;
            if fs::read_dir(&target.path)?.next().is_some() {
                bail!("namespace-move-target-not-empty");
            }
            let tree = tree::Root::open(&source.path, source.backend)?;
            let deadline = Instant::now() + Duration::from_secs(binding.deadline_seconds.min(300));
            let manifest = tree::scan(
                &tree,
                binding.max_entries,
                binding.max_bytes,
                false,
                &mut || {
                    if Instant::now() >= deadline {
                        bail!("namespace-move-deadline");
                    }
                    Ok(())
                },
            )?;
            let available = free_bytes(&target.path)?;
            let estimate = manifest
                .bytes
                .checked_add((manifest.entries.len() as u64).saturating_mul(16384))
                .context("namespace-move-size-overflow")?;
            if available < estimate {
                bail!("namespace-move-insufficient-space");
            }
            Ok((
                source,
                target,
                json!({"source_generation":generation,"files":manifest.files,"entries":manifest.entries.len(),"logical_bytes":manifest.bytes,"estimated_required_bytes":estimate,"free_bytes":available,"space_reserved":false,"kernel_existing_writer_tested":false,"hash_verified":false,"metadata_scope":["uid","gid","mode","mtime-nanoseconds","posix-acl","user-xattrs","hardlinks","symlinks","raw-byte-names"],"quota_properties_matched":true,"quota_contract":quota,"write_denial_verified":false,"outer_encryption_boundary_verified":true,"outer_encryption_contract":"same-filesystem-or-pool","external_exports":"denied-by-root-policy","external_export_discovery_complete":false}),
            ))
        })();
        rows.push((binding.clone(), result));
    }
    drop(conn);
    if load_policy(config)?.sha256 != policy.sha256 {
        bail!("namespace-move-policy-changed");
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let now = auth::now();
    tx.execute("UPDATE namespace_move_targets SET state='unavailable',reason='not-in-current-root-policy',observed=?",params![now])?;
    let mut output = Vec::new();
    for (binding, result) in rows {
        let (source, target, preflight, state, reason) = match result {
            Ok((source, target, preflight)) => (
                serde_json::to_string(&source)?,
                serde_json::to_string(&target)?,
                preflight,
                "ready",
                String::new(),
            ),
            Err(error) => (
                "{}".into(),
                "{}".into(),
                json!({}),
                "unavailable",
                error.to_string().chars().take(256).collect(),
            ),
        };
        tx.execute("INSERT INTO namespace_move_targets(namespace,target_id,policy_sha256,policy_generation,contract_json,source_identity_json,target_identity_json,source_relative,target_relative,preflight_json,state,reason,observed) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(namespace,target_id) DO UPDATE SET policy_sha256=excluded.policy_sha256,policy_generation=excluded.policy_generation,contract_json=excluded.contract_json,source_identity_json=excluded.source_identity_json,target_identity_json=excluded.target_identity_json,source_relative=excluded.source_relative,target_relative=excluded.target_relative,preflight_json=excluded.preflight_json,state=excluded.state,reason=excluded.reason,observed=excluded.observed",params![binding.namespace,binding.target_id,policy.sha256,binding.generation,serde_json::to_string(&binding)?,source,target,relative_root(config,&binding.source.path)?,relative_root(config,&binding.target.path)?,preflight.to_string(),state,reason,now])?;
        output.push(json!({"namespace":binding.namespace,"target_id":binding.target_id,"state":state,"reason":reason,"preflight":preflight}));
    }
    tx.commit()?;
    Ok(json!({"v":1,"targets":output,"filesystem_modified":false}))
}

/// Called inside the schema migration transaction. The records intentionally
/// survive user deletion: a suspended/frozen move still needs safe recovery.
pub fn migrate_namespace_moves(conn: &Connection) -> Result<()> {
    conn.execute_batch(include_str!("schema80_namespace_moves.sql"))?;
    Ok(())
}
