//! Native storage jobs cross a privilege boundary. The API supplies a namespace
//! and a closed operation DTO; the host worker resolves it against a root-owned
//! policy and revalidates the mounted dataset/subvolume before every operation.
//! Filesystem snapshot consistency does not imply a simultaneous application DB
//! recovery point, and native snapshots on one pool are not independent backups.

use super::BackendKind;
use crate::{auth, config::Config, db, jobs, render_process, security};
use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Component, Path, PathBuf},
    process::Command,
    time::Duration,
};

const POLICY_MAX: usize = 256 * 1024;
const PROBE_MAX: usize = 1024 * 1024;
const KIND: &str = "storage.native";

#[path = "storage_native_actions.rs"]
mod actions;
#[path = "storage_native_jobs.rs"]
mod api;
pub use api::{enqueue, job_status, list_snapshots, prepare, run_cli, status};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Operation {
    Snapshot,
    Clone,
    RestoreClone,
    Scrub,
    Quota,
    Send,
    Receive,
    Resume,
}
impl Operation {
    fn name(self) -> &'static str {
        match self {
            Self::Snapshot => "snapshot",
            Self::Clone => "clone",
            Self::RestoreClone => "restore-clone",
            Self::Scrub => "scrub",
            Self::Quota => "quota",
            Self::Send => "send",
            Self::Receive => "receive",
            Self::Resume => "resume",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeRequest {
    pub v: u8,
    pub scope: String,
    pub operation: Operation,
    #[serde(default)]
    pub label: String,
    pub snapshot_id: Option<String>,
    pub stream_id: Option<String>,
    pub receive_id: Option<String>,
    pub quota_bytes: Option<u64>,
}
impl NativeRequest {
    fn validate(&self) -> Result<()> {
        if self.v != 1
            || self.scope.len() > 256
            || self.label.chars().count() > 120
            || self.label.chars().any(char::is_control)
        {
            bail!("storage-request-invalid");
        }
        for id in [&self.snapshot_id, &self.stream_id, &self.receive_id]
            .into_iter()
            .flatten()
        {
            private_id(id)?;
        }
        let supplied = (
            self.snapshot_id.is_some(),
            self.stream_id.is_some(),
            self.receive_id.is_some(),
            self.quota_bytes.is_some(),
        );
        let allowed = match self.operation {
            Operation::Snapshot | Operation::Scrub => (false, false, false, false),
            Operation::Clone | Operation::RestoreClone | Operation::Send => {
                (true, false, false, false)
            }
            Operation::Quota => (false, false, false, true),
            Operation::Receive => (false, true, false, false),
            Operation::Resume => (false, false, true, false),
        };
        if supplied != allowed
            || self
                .quota_bytes
                .is_some_and(|value| value == 0 || value > i64::MAX as u64)
            || (!matches!(self.operation, Operation::Snapshot) && !self.label.is_empty())
        {
            bail!("storage-request-options-invalid");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prepared {
    pub v: u8,
    pub request: NativeRequest,
    pub namespace: String,
    pub user_id: String,
    pub resource_id: String,
    pub generation: i64,
    pub policy_sha256: String,
    pub identity: TargetIdentity,
    pub issued: i64,
    pub expires: i64,
}
impl Prepared {
    fn target(&self) -> Result<String> {
        Ok(hex::encode(security::sha256(&serde_json::to_vec(self)?)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MountIdentity {
    #[serde(with = "decimal_identity")]
    pub mount_id: u64,
    pub major_minor: String,
    pub root: String,
    pub mountpoint: PathBuf,
    pub filesystem: String,
    pub source: String,
    /// Per-mount execution/device/symlink and security-label restrictions.
    /// rw/ro is deliberately separate: changing the native readonly property
    /// is itself an approved operation and must not invalidate its identity.
    #[serde(default)]
    pub security_options: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetIdentity {
    pub path: PathBuf,
    #[serde(with = "decimal_identity")]
    pub device: u64,
    #[serde(with = "decimal_identity")]
    pub inode: u64,
    pub mount: MountIdentity,
    pub backend: BackendKind,
    pub dataset: Option<String>,
    pub native_id: String,
    pub filesystem_id: String,
}

// JavaScript cannot round-trip arbitrary u64 inode/device numbers. The review
// hash must survive an API/browser/API round trip without changing identity.
mod decimal_identity {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let text = String::deserialize(deserializer)?;
        if text.is_empty()
            || text.len() > 20
            || !text.bytes().all(|byte| byte.is_ascii_digit())
            || (text.len() > 1 && text.starts_with('0'))
        {
            return Err(serde::de::Error::custom("invalid-storage-identity-number"));
        }
        text.parse::<u64>().map_err(serde::de::Error::custom)
    }
}

fn safe_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !matches!(value, "." | "..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
fn valid_dataset(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value.split('/').all(safe_component)
        && !value.starts_with('-')
}
fn namespace_valid(value: &str) -> bool {
    value == "shared"
        || value
            .split_once(':')
            .is_some_and(|(kind, id)| matches!(kind, "home" | "team") && safe_component(id))
}
fn private_id(value: &str) -> Result<()> {
    let parsed = uuid::Uuid::parse_str(value).context("storage-id-invalid")?;
    if parsed.hyphenated().to_string() != value {
        bail!("storage-id-invalid");
    }
    Ok(())
}
fn safe_absolute(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || path == Path::new("/")
        || path.as_os_str().len() > 4096
        || path.components().any(|part| {
            matches!(
                part,
                Component::ParentDir | Component::CurDir | Component::Prefix(_)
            )
        })
        || path
            .to_str()
            .is_none_or(|text| text.chars().any(char::is_control))
    {
        bail!("storage-path-invalid");
    }
    for denied in ["/proc", "/sys", "/dev"] {
        if path.starts_with(denied) {
            bail!("storage-path-invalid");
        }
    }
    Ok(())
}
fn canonical_directory(path: &Path) -> Result<(File, fs::Metadata)> {
    safe_absolute(path)?;
    open_canonical_directory(path)
}
fn open_canonical_directory(path: &Path) -> Result<(File, fs::Metadata)> {
    // Reject symlinks in every component, not only the final directory.
    let mut prefix = PathBuf::from("/");
    for part in path.components() {
        if let Component::Normal(part) = part {
            prefix.push(part);
            let metadata = fs::symlink_metadata(&prefix)?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                bail!("storage-path-symlink");
            }
        }
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let metadata = file.metadata()?;
    let current = fs::symlink_metadata(path)?;
    if !metadata.is_dir()
        || metadata.dev() != current.dev()
        || metadata.ino() != current.ino()
        || fs::canonicalize(path)? != path
    {
        bail!("storage-path-changed");
    }
    Ok((file, metadata))
}
fn unescape_mount(value: &str) -> Result<String> {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'\\' {
            if at + 3 >= bytes.len()
                || !bytes[at + 1..at + 4]
                    .iter()
                    .all(|v| matches!(v, b'0'..=b'7'))
            {
                bail!("storage-mountinfo-invalid");
            }
            let value = u16::from(bytes[at + 1] - b'0') * 64
                + u16::from(bytes[at + 2] - b'0') * 8
                + u16::from(bytes[at + 3] - b'0');
            if value == 0 || value > 255 {
                bail!("storage-mountinfo-invalid");
            }
            output.push(value as u8);
            at += 4;
        } else {
            output.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(output).context("storage-mountinfo-invalid")
}
fn mount_for(path: &Path, text: &str) -> Result<MountIdentity> {
    if text.len() > PROBE_MAX {
        bail!("storage-mountinfo-too-large");
    }
    let mut found = None;
    for line in text.lines() {
        let Some((before, after)) = line.split_once(" - ") else {
            bail!("storage-mountinfo-invalid");
        };
        let left = before.split_whitespace().collect::<Vec<_>>();
        let right = after.split_whitespace().collect::<Vec<_>>();
        if left.len() < 6 || right.len() < 3 {
            bail!("storage-mountinfo-invalid");
        }
        let mountpoint = PathBuf::from(unescape_mount(left[4])?);
        if !path.starts_with(&mountpoint) {
            continue;
        }
        let security_options = left[5]
            .split(',')
            .chain(right[2].split(','))
            .filter(|value| {
                matches!(
                    *value,
                    "nosuid" | "nodev" | "noexec" | "nosymfollow" | "acl" | "noacl"
                ) || ["context=", "fscontext=", "defcontext=", "rootcontext="]
                    .iter()
                    .any(|prefix| value.starts_with(prefix))
            })
            .map(str::to_owned)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let identity = MountIdentity {
            mount_id: left[0].parse().context("storage-mountinfo-invalid")?,
            major_minor: left[2].into(),
            root: unescape_mount(left[3])?,
            mountpoint,
            filesystem: right[0].into(),
            source: unescape_mount(right[1])?,
            security_options,
        };
        if found.as_ref().is_none_or(|previous: &MountIdentity| {
            identity.mountpoint.components().count() > previous.mountpoint.components().count()
                || (identity.mountpoint == previous.mountpoint
                    && identity.mount_id > previous.mount_id)
        }) {
            found = Some(identity);
        }
    }
    found.context("storage-mount-unresolved")
}
fn bounded_text(path: &Path, max: usize) -> Result<String> {
    let file = File::open(path)?;
    let mut data = Vec::new();
    file.take((max + 1) as u64).read_to_end(&mut data)?;
    if data.len() > max {
        bail!("storage-probe-too-large");
    }
    String::from_utf8(data).context("storage-probe-invalid")
}
fn tool(program: &str) -> Result<&'static str> {
    let candidates: &[&str] = match program {
        "zfs" => &["/usr/sbin/zfs", "/sbin/zfs"],
        "zpool" => &["/usr/sbin/zpool", "/sbin/zpool"],
        "btrfs" => &["/usr/bin/btrfs", "/usr/sbin/btrfs", "/sbin/btrfs"],
        _ => bail!("storage-command-not-allowed"),
    };
    for path in candidates {
        if fs::metadata(path).ok().is_some_and(|metadata| {
            metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
        }) {
            return Ok(path);
        }
    }
    bail!("storage-tool-missing:{program}")
}
fn command(program: &str, args: &[String]) -> Result<Command> {
    if args.len() > 32
        || args
            .iter()
            .any(|arg| arg.len() > 4096 || arg.chars().any(char::is_control))
    {
        bail!("storage-command-invalid");
    }
    let mut command = Command::new(tool(program)?);
    command.args(args);
    Ok(command)
}
fn run_text(program: &str, args: &[String], duration: Duration) -> Result<String> {
    let output = render_process::run_blocking(command(program, args)?, duration, PROBE_MAX)?;
    if !output.status.success() {
        bail!("storage-command-failed:{program}");
    }
    String::from_utf8(output.stdout).context("storage-command-output-invalid")
}
fn probe(program: &str, args: &[&str]) -> Result<String> {
    run_text(
        program,
        &args
            .iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>(),
        Duration::from_secs(10),
    )
}
fn zfs_properties(dataset: &str, names: &str) -> Result<BTreeMap<String, String>> {
    if !valid_dataset(dataset)
        || !names.split(',').all(|name| {
            matches!(
                name,
                "guid"
                    | "mountpoint"
                    | "mounted"
                    | "type"
                    | "quota"
                    | "refquota"
                    | "checksum"
                    | "readonly"
                    | "encryption"
                    | "keystatus"
                    | "receive_resume_token"
                    | "origin"
                    | "defaultuserquota"
                    | "defaultuserobjquota"
                    | "defaultgroupquota"
                    | "defaultgroupobjquota"
                    | "defaultprojectquota"
                    | "defaultprojectobjquota"
                    | "acltype"
                    | "aclmode"
                    | "aclinherit"
                    | "xattr"
                    | "casesensitivity"
                    | "normalization"
                    | "utf8only"
                    | "devices"
                    | "exec"
                    | "setuid"
                    | "compression"
                    | "sharenfs"
                    | "sharesmb"
            )
        })
    {
        bail!("storage-property-invalid");
    }
    let text = probe(
        "zfs",
        &["get", "-H", "-p", "-o", "property,value", names, dataset],
    )?;
    let mut values = BTreeMap::new();
    for line in text.lines() {
        let Some((name, value)) = line.split_once('\t') else {
            bail!("storage-property-output-invalid");
        };
        if !names.split(',').any(|requested| requested == name)
            || values.insert(name.into(), value.into()).is_some()
        {
            bail!("storage-property-output-invalid");
        }
    }
    if values.len() != names.split(',').count() {
        bail!("storage-property-output-incomplete");
    }
    Ok(values)
}
fn btrfs_show(path: &Path) -> Result<BTreeMap<String, String>> {
    let text = probe(
        "btrfs",
        &[
            "subvolume",
            "show",
            path.to_str().context("storage-path-invalid")?,
        ],
    )?;
    let mut result: BTreeMap<String, String> = BTreeMap::new();
    for line in text.lines() {
        if let Some((key, value)) = line.trim().split_once(':') {
            if [
                "UUID",
                "Parent UUID",
                "Received UUID",
                "Subvolume ID",
                "Flags",
            ]
            .contains(&key)
            {
                result.insert(key.into(), value.trim().into());
            }
        }
    }
    if result
        .get("Subvolume ID")
        .and_then(|value| value.parse::<u64>().ok())
        .is_none()
        || result
            .get("UUID")
            .is_none_or(|value| uuid::Uuid::parse_str(value).is_err())
    {
        bail!("storage-subvolume-output-invalid");
    }
    Ok(result)
}

fn btrfs_filesystem_query(
    path: &Path,
    expected: &MountIdentity,
    mounts: &str,
) -> Result<[String; 4]> {
    if expected.filesystem != "btrfs"
        || mount_for(path, mounts)? != *expected
        || mount_for(&expected.mountpoint, mounts)? != *expected
    {
        bail!("storage-filesystem-identity-mismatch");
    }
    // btrfs-progs accepts a mountpoint for this query, not an arbitrary
    // directory or an unmounted subvolume root inside that filesystem.
    Ok([
        "filesystem".into(),
        "show".into(),
        "--raw".into(),
        expected
            .mountpoint
            .to_str()
            .context("storage-path-invalid")?
            .into(),
    ])
}

fn btrfs_filesystem_id(output: &str) -> Result<String> {
    let mut ids = output
        .lines()
        .filter_map(|line| line.split_once("uuid:").map(|(_, value)| value.trim()));
    let id = ids.next().context("storage-filesystem-uuid-missing")?;
    uuid::Uuid::parse_str(id).context("storage-filesystem-uuid-invalid")?;
    if ids.next().is_some() {
        bail!("storage-filesystem-uuid-ambiguous");
    }
    Ok(id.into())
}

fn btrfs_filesystem_uuid(path: &Path, mount: &MountIdentity) -> Result<String> {
    let (_source, source_metadata) = canonical_directory(path)?;
    // A namespace may be a subvolume on a Btrfs root filesystem. Permit '/'
    // solely as the observed read-only query mountpoint, never as a policy
    // namespace, private destination, or operation target.
    let (_root, root_metadata) = if mount.mountpoint == Path::new("/") {
        open_canonical_directory(&mount.mountpoint)?
    } else {
        canonical_directory(&mount.mountpoint)?
    };
    let args = btrfs_filesystem_query(
        path,
        mount,
        &bounded_text(Path::new("/proc/self/mountinfo"), PROBE_MAX)?,
    )?;
    if super::filesystem_type(path)? != "btrfs"
        || super::filesystem_type(&mount.mountpoint)? != "btrfs"
    {
        bail!("storage-filesystem-identity-mismatch");
    }
    let shown = run_text("btrfs", &args, Duration::from_secs(10))?;
    // The subprocess uses a pathname, so verify both retained directories and
    // the selected mount again before trusting its UUID. Subvolumes may have
    // distinct st_dev values; compare each to its own retained descriptor.
    btrfs_filesystem_query(
        path,
        mount,
        &bounded_text(Path::new("/proc/self/mountinfo"), PROBE_MAX)?,
    )?;
    for (path, retained) in [(path, source_metadata), (&mount.mountpoint, root_metadata)] {
        let current = fs::symlink_metadata(path)?;
        if current.dev() != retained.dev() || current.ino() != retained.ino() {
            bail!("storage-path-changed");
        }
    }
    btrfs_filesystem_id(&shown)
}

/// Read-only, path-specific discovery. Ordinary directories inside a ZFS
/// dataset are refused: snapshotting the parent would cross namespace scope.
pub fn inspect_target(path: &Path) -> Result<TargetIdentity> {
    let (_retained, metadata) = canonical_directory(path)?;
    let mount = mount_for(
        path,
        &bounded_text(Path::new("/proc/self/mountinfo"), PROBE_MAX)?,
    )?;
    let backend = super::kind_from_filesystem(&mount.filesystem);
    if super::kind_from_filesystem(&super::filesystem_type(path)?) != backend {
        bail!("storage-filesystem-identity-mismatch");
    }
    let (dataset, native_id, filesystem_id) = match backend {
        BackendKind::Zfs => {
            if mount.mountpoint != path || mount.root != "/" || !valid_dataset(&mount.source) {
                bail!("storage-dataset-root-required");
            }
            let properties = zfs_properties(&mount.source, "guid,mountpoint,mounted,type")?;
            if properties["type"] != "filesystem"
                || properties["mounted"] != "yes"
                || Path::new(&properties["mountpoint"]) != path
                || properties["guid"].parse::<u64>().is_err()
            {
                bail!("storage-dataset-identity-mismatch");
            }
            let pool = mount
                .source
                .split('/')
                .next()
                .context("storage-pool-missing")?;
            let pool_guid = probe("zpool", &["get", "-H", "-p", "-o", "value", "guid", pool])?;
            let pool_guid = pool_guid.trim();
            pool_guid
                .parse::<u64>()
                .context("storage-pool-guid-invalid")?;
            (
                Some(mount.source.clone()),
                properties["guid"].clone(),
                pool_guid.into(),
            )
        }
        BackendKind::Btrfs => {
            if metadata.ino() != 256 {
                bail!("storage-subvolume-root-required");
            }
            let properties = btrfs_show(path)?;
            let filesystem_id = btrfs_filesystem_uuid(path, &mount)?;
            (
                None,
                format!("{}:{}", properties["Subvolume ID"], properties["UUID"]),
                filesystem_id,
            )
        }
        _ => bail!("storage-native-backend-unsupported"),
    };
    let visible = fs::symlink_metadata(path)?;
    if visible.dev() != metadata.dev() || visible.ino() != metadata.ino() {
        bail!("storage-path-changed");
    }
    Ok(TargetIdentity {
        path: path.into(),
        device: metadata.dev(),
        inode: metadata.ino(),
        mount,
        backend,
        dataset,
        native_id,
        filesystem_id,
    })
}

fn default_timeout() -> u64 {
    600
}
fn default_stream_max() -> u64 {
    64 * 1024 * 1024 * 1024
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyBinding {
    pub namespace: String,
    pub backend: BackendKind,
    pub path: PathBuf,
    pub generation: i64,
    pub dataset: Option<String>,
    /// Exact GUID or subvolume ID:UUID emitted by inspect_target.
    pub native_id: String,
    pub private_root: PathBuf,
    pub recovery_dataset: Option<String>,
    pub operations: BTreeSet<String>,
    pub recovery_native_id: Option<String>,
    pub quota_ceiling_bytes: Option<u64>,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
    #[serde(default = "default_stream_max")]
    pub stream_max_bytes: u64,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    version: u8,
    bindings: Vec<PolicyBinding>,
}
#[derive(Clone)]
struct LoadedPolicy {
    policy: Policy,
    sha256: String,
}

fn validate_policy(policy: &Policy) -> Result<()> {
    if policy.version != 1 || policy.bindings.is_empty() || policy.bindings.len() > 256 {
        bail!("storage-policy-invalid");
    }
    let mut namespaces = BTreeSet::new();
    for binding in &policy.bindings {
        if !namespace_valid(&binding.namespace)
            || !namespaces.insert(binding.namespace.clone())
            || !matches!(binding.backend, BackendKind::Zfs | BackendKind::Btrfs)
            || binding.generation <= 0
            || binding.native_id.is_empty()
            || binding.native_id.len() > 128
            || binding.native_id.chars().any(char::is_control)
        {
            bail!("storage-policy-binding-invalid");
        }
        safe_absolute(&binding.path)?;
        safe_absolute(&binding.private_root)?;
        if binding.path.starts_with(&binding.private_root)
            || binding.private_root.starts_with(&binding.path)
            || !(10..=7200).contains(&binding.timeout_seconds)
            || binding.stream_max_bytes == 0
            || binding.stream_max_bytes > 16 * 1024 * 1024 * 1024 * 1024
            || binding
                .quota_ceiling_bytes
                .is_some_and(|bytes| bytes == 0 || bytes > i64::MAX as u64)
        {
            bail!("storage-policy-budget-invalid");
        }
        if binding.operations.is_empty()
            || binding.operations.iter().any(|operation| {
                !matches!(
                    operation.as_str(),
                    "snapshot"
                        | "clone"
                        | "restore-clone"
                        | "scrub"
                        | "quota"
                        | "send"
                        | "receive"
                        | "resume"
                )
            })
        {
            bail!("storage-policy-operation-invalid");
        }
        if binding.operations.contains("quota") && binding.quota_ceiling_bytes.is_none() {
            bail!("storage-policy-quota-ceiling-required");
        }
        match binding.backend {
            BackendKind::Zfs => {
                let dataset = binding
                    .dataset
                    .as_deref()
                    .filter(|value| valid_dataset(value))
                    .context("storage-policy-dataset-required")?;
                if binding.native_id.parse::<u64>().is_err() {
                    bail!("storage-policy-dataset-guid-invalid");
                }
                if binding.operations.iter().any(|operation| {
                    matches!(
                        operation.as_str(),
                        "clone" | "restore-clone" | "receive" | "resume"
                    )
                }) {
                    let recovery = binding
                        .recovery_dataset
                        .as_deref()
                        .filter(|value| valid_dataset(value))
                        .context("storage-policy-recovery-dataset-required")?;
                    if binding
                        .recovery_native_id
                        .as_deref()
                        .and_then(|value| value.parse::<u64>().ok())
                        .is_none()
                    {
                        bail!("storage-policy-recovery-guid-required");
                    }
                    if recovery == dataset
                        || recovery.starts_with(&format!("{dataset}/"))
                        || dataset.starts_with(&format!("{recovery}/"))
                    {
                        bail!("storage-policy-recovery-overlaps-live");
                    }
                }
            }
            BackendKind::Btrfs => {
                if binding.dataset.is_some()
                    || binding.recovery_dataset.is_some()
                    || binding.recovery_native_id.is_some()
                {
                    bail!("storage-policy-dataset-invalid");
                }
                let (id, uuid) = binding
                    .native_id
                    .split_once(':')
                    .context("storage-policy-subvolume-id-invalid")?;
                if id.parse::<u64>().is_err() || uuid::Uuid::parse_str(uuid).is_err() {
                    bail!("storage-policy-subvolume-id-invalid");
                }
            }
            _ => bail!("storage-native-backend-unsupported"),
        }
    }
    for (index, left) in policy.bindings.iter().enumerate() {
        for right in &policy.bindings[index + 1..] {
            if left.path.starts_with(&right.path)
                || right.path.starts_with(&left.path)
                || left.private_root.starts_with(&right.path)
                || right.private_root.starts_with(&left.path)
                || left.private_root.starts_with(&right.private_root)
                || right.private_root.starts_with(&left.private_root)
            {
                bail!("storage-policy-namespace-overlap");
            }
            for recovery in [
                left.recovery_dataset.as_deref(),
                right.recovery_dataset.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                for live in [left.dataset.as_deref(), right.dataset.as_deref()]
                    .into_iter()
                    .flatten()
                {
                    if recovery == live
                        || recovery.starts_with(&format!("{live}/"))
                        || live.starts_with(&format!("{recovery}/"))
                    {
                        bail!("storage-policy-recovery-overlaps-live");
                    }
                }
            }
        }
    }
    Ok(())
}
fn private_ancestors(path: &Path) -> Result<()> {
    let mut prefix = PathBuf::from("/");
    for part in path.components() {
        if let Component::Normal(part) = part {
            prefix.push(part);
            let metadata = fs::symlink_metadata(&prefix)?;
            if !metadata.is_dir()
                || metadata.file_type().is_symlink()
                || metadata.uid() != 0
                || (metadata.mode() & 0o022 != 0 && metadata.mode() & 0o1000 == 0)
            {
                bail!("storage-root-policy-directory-unsafe");
            }
        }
    }
    Ok(())
}
pub(crate) fn protected_ancestors(path: &Path) -> Result<()> {
    safe_absolute(path)?;
    private_ancestors(path)
}
pub(crate) fn checked_directory(path: &Path) -> Result<File> {
    Ok(canonical_directory(path)?.0)
}
pub(crate) fn root_policy_bytes(path: &Path) -> Result<Vec<u8>> {
    safe_absolute(path)?;
    private_ancestors(path.parent().context("storage-policy-path-invalid")?)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
        .context("storage-policy-unavailable")?;
    let before = file.metadata()?;
    if !before.is_file()
        || before.uid() != 0
        || before.nlink() != 1
        || before.mode() & 0o077 != 0
        || before.len() > POLICY_MAX as u64
    {
        bail!("storage-root-policy-unsafe");
    }
    let mut raw = Vec::new();
    file.take((POLICY_MAX + 1) as u64).read_to_end(&mut raw)?;
    if raw.len() > POLICY_MAX {
        bail!("storage-policy-too-large");
    }
    let after = fs::symlink_metadata(path)?;
    if before.dev() != after.dev()
        || before.ino() != after.ino()
        || before.len() != after.len()
        || before.mtime() != after.mtime()
        || before.mtime_nsec() != after.mtime_nsec()
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
        || before.uid() != after.uid()
        || before.mode() != after.mode()
        || before.nlink() != after.nlink()
    {
        bail!("storage-policy-changed");
    }
    Ok(raw)
}
fn load_policy_from(path: &Path) -> Result<LoadedPolicy> {
    let raw = root_policy_bytes(path)?;
    let policy: Policy = serde_json::from_slice(&raw).context("storage-policy-invalid")?;
    validate_policy(&policy)?;
    Ok(LoadedPolicy {
        policy,
        sha256: hex::encode(security::sha256(&raw)),
    })
}

/// Typed namespace-move primitive. This is never exposed as arbitrary argv and
/// the caller must hold the root-owned namespace policy and execution fence.
pub(crate) fn read_only(identity: &TargetIdentity) -> Result<bool> {
    if inspect_target(&identity.path)? != *identity {
        bail!("storage-binding-identity-changed");
    }
    match identity.backend {
        BackendKind::Btrfs => match probe(
            "btrfs",
            &[
                "property",
                "get",
                "-ts",
                identity.path.to_str().context("storage-path-invalid")?,
                "ro",
            ],
        )?
        .trim()
        {
            "ro=true" => Ok(true),
            "ro=false" => Ok(false),
            _ => bail!("storage-readonly-observation-invalid"),
        },
        BackendKind::Zfs => match zfs_properties(
            identity
                .dataset
                .as_deref()
                .context("storage-policy-dataset-required")?,
            "readonly",
        )?["readonly"]
            .as_str()
        {
            "on" => Ok(true),
            "off" => Ok(false),
            _ => bail!("storage-readonly-observation-invalid"),
        },
        _ => bail!("storage-kernel-readonly-unsupported"),
    }
}
pub(crate) fn set_read_only(identity: &TargetIdentity, read_only_value: bool) -> Result<()> {
    private_ancestors(identity.path.parent().context("storage-path-invalid")?)?;
    if inspect_target(&identity.path)? != *identity {
        bail!("storage-binding-identity-changed");
    }
    match identity.backend {
        BackendKind::Btrfs => {
            probe(
                "btrfs",
                &[
                    "property",
                    "set",
                    "-ts",
                    identity.path.to_str().context("storage-path-invalid")?,
                    "ro",
                    if read_only_value { "true" } else { "false" },
                ],
            )?;
        }
        BackendKind::Zfs => {
            probe(
                "zfs",
                &[
                    "set",
                    if read_only_value {
                        "readonly=on"
                    } else {
                        "readonly=off"
                    },
                    identity
                        .dataset
                        .as_deref()
                        .context("storage-policy-dataset-required")?,
                ],
            )?;
        }
        _ => bail!("storage-kernel-readonly-unsupported"),
    }
    if read_only(identity)? != read_only_value {
        bail!("storage-readonly-postcondition-failed");
    }
    Ok(())
}
pub(crate) fn single_native_scope(identity: &TargetIdentity) -> Result<()> {
    if inspect_target(&identity.path)? != *identity {
        bail!("storage-binding-identity-changed");
    }
    match identity.backend {
        BackendKind::Btrfs => {
            if !probe(
                "btrfs",
                &[
                    "subvolume",
                    "list",
                    "-o",
                    identity.path.to_str().context("storage-path-invalid")?,
                ],
            )?
            .trim()
            .is_empty()
            {
                bail!("storage-nested-subvolume-unsupported");
            }
        }
        BackendKind::Zfs => {
            let dataset = identity
                .dataset
                .as_deref()
                .context("storage-policy-dataset-required")?;
            let output = probe(
                "zfs",
                &[
                    "list",
                    "-H",
                    "-o",
                    "name",
                    "-r",
                    "-t",
                    "filesystem,volume",
                    dataset,
                ],
            )?;
            if output.lines().collect::<Vec<_>>() != vec![dataset] {
                bail!("storage-child-dataset-unsupported");
            }
        }
        _ => bail!("storage-native-backend-unsupported"),
    }
    Ok(())
}
struct BtrfsQgroupLimits {
    referenced: Option<u64>,
    exclusive: Option<u64>,
    has_parent: bool,
}

fn parse_btrfs_qgroup_limits(output: &str, id: &str, parents: bool) -> Result<BtrfsQgroupLimits> {
    fn raw_u64(raw: &str) -> Result<u64> {
        if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
            bail!("storage-quota-output-invalid");
        }
        let value = raw.parse::<u64>().context("storage-quota-output-invalid")?;
        if value.to_string() != raw {
            bail!("storage-quota-output-invalid");
        }
        Ok(value)
    }
    fn limit(raw: &str) -> Result<Option<u64>> {
        if raw == "none" {
            Ok(None)
        } else {
            Ok(Some(raw_u64(raw)?))
        }
    }

    raw_u64(id).context("storage-subvolume-id-invalid")?;
    let wanted = format!("0/{id}");
    let lines = output.lines().collect::<Vec<_>>();
    let headers = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| {
            matches!(
                line.split_whitespace().next(),
                Some("qgroupid" | "Qgroupid")
            )
        })
        .collect::<Vec<_>>();
    if headers.len() != 1 {
        bail!("storage-quota-output-invalid");
    }
    let (header_line, header) = headers[0];
    if lines[..header_line]
        .iter()
        .any(|line| !matches!(line.trim(), "" | "Syncing..."))
    {
        bail!("storage-quota-output-invalid");
    }
    let columns = header.split_whitespace().collect::<Vec<_>>();
    // btrfs-progs 6.6.3 uses multi-word headings and a trailing Path column.
    // Only these known column orders are accepted. In particular, splitting
    // the new headings into words must not shift quota/parent column indexes.
    let (suffix, parent_name, path_name) =
        if columns.starts_with(&["qgroupid", "rfer", "excl", "max_rfer", "max_excl"]) {
            (&columns[5..], "parent", "path")
        } else if columns.starts_with(&[
            "Qgroupid",
            "Referenced",
            "Exclusive",
            "Max",
            "referenced",
            "Max",
            "exclusive",
        ]) {
            (&columns[7..], "Parent", "Path")
        } else {
            bail!("storage-quota-output-invalid");
        };
    let suffix = if parents {
        suffix
            .strip_prefix(&[parent_name])
            .context("storage-quota-output-invalid")?
    } else {
        suffix
    };
    let has_path = match suffix {
        [] => false,
        [column] if *column == path_name => true,
        _ => bail!("storage-quota-output-invalid"),
    };
    let fixed_columns = 5 + usize::from(parents);
    let table_columns = fixed_columns + usize::from(has_path);
    let mut separator = false;
    let mut found = None;
    for line in &lines[header_line + 1..] {
        let parts = line.split_whitespace().collect::<Vec<_>>();
        if parts.is_empty() {
            continue;
        }
        if !separator {
            if parts.len() != table_columns
                || !parts
                    .iter()
                    .all(|part| part.bytes().all(|byte| byte == b'-'))
            {
                bail!("storage-quota-output-invalid");
            }
            separator = true;
            continue;
        }
        // Path is display-only and can contain whitespace. It never supplies
        // an identity, limit, or parent; those are the fixed leading columns.
        if parts.len() < table_columns || (!has_path && parts.len() != table_columns) {
            bail!("storage-quota-output-invalid");
        }
        let (level, qgroup_id) = parts[0]
            .split_once('/')
            .context("storage-quota-output-invalid")?;
        raw_u64(level)?;
        raw_u64(qgroup_id)?;
        raw_u64(parts[1])?;
        raw_u64(parts[2])?;
        let referenced = limit(parts[3])?;
        let exclusive = limit(parts[4])?;
        if parts[0] == wanted {
            if found.is_some() {
                bail!("storage-quota-output-invalid");
            }
            found = Some(BtrfsQgroupLimits {
                referenced,
                exclusive,
                has_parent: parents && !matches!(parts[5], "-" | "---" | "none"),
            });
        }
    }
    found.context("storage-quota-not-enabled")
}

fn btrfs_migration_quota_contract(output: &str, id: &str) -> Result<Value> {
    let limits = parse_btrfs_qgroup_limits(output, id, true)?;
    if limits.has_parent {
        bail!("storage-migration-parent-qgroup-unsupported");
    }
    Ok(
        json!({"backend":"btrfs","referenced_limit":limits.referenced,"exclusive_limit":limits.exclusive,"parent_qgroups":[],"accounting_consistent":true}),
    )
}

pub(crate) fn migration_quota_contract(identity: &TargetIdentity) -> Result<Value> {
    if inspect_target(&identity.path)? != *identity {
        bail!("storage-binding-identity-changed");
    }
    match identity.backend {
        BackendKind::Btrfs => {
            let output = render_process::run_blocking(
                command(
                    "btrfs",
                    &[
                        "qgroup".into(),
                        "show".into(),
                        "--raw".into(),
                        "-r".into(),
                        "-e".into(),
                        "-p".into(),
                        "--sync".into(),
                        identity
                            .path
                            .to_str()
                            .context("storage-path-invalid")?
                            .into(),
                    ],
                )?,
                Duration::from_secs(10),
                PROBE_MAX,
            )?;
            if !output.status.success() || !output.stderr.is_empty() {
                bail!("storage-quota-accounting-unverified");
            }
            let text = String::from_utf8(output.stdout).context("storage-quota-output-invalid")?;
            btrfs_migration_quota_contract(
                &text,
                identity
                    .native_id
                    .split_once(':')
                    .context("storage-subvolume-id-invalid")?
                    .0,
            )
        }
        BackendKind::Zfs => {
            let dataset = identity
                .dataset
                .as_deref()
                .context("storage-policy-dataset-required")?;
            let properties=zfs_properties(dataset,"quota,refquota,encryption,keystatus,defaultuserquota,defaultuserobjquota,defaultgroupquota,defaultgroupobjquota,defaultprojectquota,defaultprojectobjquota,acltype,aclmode,aclinherit,xattr,casesensitivity,normalization,utf8only,devices,exec,setuid,compression,sharenfs,sharesmb")?;
            if properties["sharenfs"] != "off" || properties["sharesmb"] != "off" {
                bail!("storage-migration-native-export-unsupported");
            }
            // A dataset quota does not erase an ancestor's quota. Moving out
            // of such a hierarchy needs an explicit aggregate-quota adapter.
            let mut ancestor = dataset.to_owned();
            let mut depth = 0;
            while let Some((parent, _)) = ancestor.rsplit_once('/') {
                depth += 1;
                if depth > 32 {
                    bail!("storage-migration-dataset-depth");
                }
                let parent = parent.to_owned();
                let limits = zfs_properties(&parent, "quota,refquota")?;
                if limits.values().any(|v| !matches!(v.as_str(), "none" | "0")) {
                    bail!("storage-migration-ancestor-quota-unsupported");
                }
                ancestor = parent;
            }
            let mut principals = BTreeMap::new();
            // User/group/project limits are filesystem policy too. Older tools
            // without the complete readback fail closed instead of dropping it.
            for kind in ["userspace", "groupspace", "projectspace"] {
                let raw = probe(
                    "zfs",
                    &[
                        kind,
                        "-H",
                        "-p",
                        "-n",
                        "-o",
                        "type,name,quota,objquota",
                        dataset,
                    ],
                )?;
                let mut rows = Vec::new();
                for line in raw.lines() {
                    let fields = line.split('\t').collect::<Vec<_>>();
                    if fields.len() != 4 {
                        bail!("storage-quota-output-invalid");
                    }
                    let limit = |v: &str| -> Result<Option<u64>> {
                        if matches!(v, "none" | "0") {
                            Ok(None)
                        } else {
                            Ok(Some(v.parse().context("storage-quota-output-invalid")?))
                        }
                    };
                    let bytes = limit(fields[2])?;
                    let objects = limit(fields[3])?;
                    if bytes.is_some() || objects.is_some() {
                        rows.push((fields[0].to_owned(), fields[1].to_owned(), bytes, objects));
                    }
                }
                rows.sort();
                principals.insert(kind, rows);
            }
            Ok(json!({"backend":"zfs","properties":properties,"principal_limits":principals}))
        }
        _ => bail!("storage-native-quota-unsupported"),
    }
}
fn load_policy() -> Result<LoadedPolicy> {
    let path = std::env::var_os("NAS_NATIVE_STORAGE_POLICY")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/etc/shnas/native-storage.json"));
    load_policy_from(&path)
}
pub(crate) struct RegisteredNamespaceLock {
    _file: File,
    policy_sha256: String,
    namespace: String,
    private_root: PathBuf,
}
impl RegisteredNamespaceLock {
    pub(crate) fn check(&self) -> Result<()> {
        let loaded = load_policy()?;
        if loaded.sha256 != self.policy_sha256
            || !loaded.policy.bindings.iter().any(|binding| {
                binding.namespace == self.namespace && binding.private_root == self.private_root
            })
        {
            bail!("storage-namespace-lock-policy-changed");
        }
        Ok(())
    }
}
pub(crate) fn registered_namespace_lock(namespace: &str) -> Result<RegisteredNamespaceLock> {
    let policy = load_policy()?;
    let binding = policy
        .policy
        .bindings
        .iter()
        .find(|binding| binding.namespace == namespace)
        .context("storage-policy-binding-missing")?;
    Ok(RegisteredNamespaceLock {
        _file: api::binding_lock(binding)?,
        policy_sha256: policy.sha256,
        namespace: namespace.into(),
        private_root: binding.private_root.clone(),
    })
}
fn revalidate(
    binding: &PolicyBinding,
    expected: Option<&TargetIdentity>,
) -> Result<TargetIdentity> {
    // External tools accept paths, so the live directory's name and every
    // ancestor must be protected against replacement by unprivileged writers.
    private_ancestors(binding.path.parent().context("storage-path-invalid")?)?;
    let actual = inspect_target(&binding.path)?;
    if actual.backend != binding.backend
        || actual.dataset != binding.dataset
        || actual.native_id != binding.native_id
        || expected.is_some_and(|expected| expected != &actual)
    {
        bail!("storage-binding-identity-changed");
    }
    Ok(actual)
}
fn private_directory(path: &Path) -> Result<()> {
    safe_absolute(path)?;
    if !path.exists() {
        let parent = path.parent().context("storage-private-path-invalid")?;
        private_ancestors(parent)?;
        fs::DirBuilder::new().mode(0o700).create(path)?;
    }
    private_ancestors(path)?;
    let (_, metadata) = canonical_directory(path)?;
    if metadata.uid() != 0 || metadata.mode() & 0o077 != 0 {
        bail!("storage-private-directory-unsafe");
    }
    Ok(())
}
fn storage_directory(binding: &PolicyBinding, kind: &str) -> Result<PathBuf> {
    if !matches!(kind, "snapshots" | "clones" | "streams" | "receives") {
        bail!("storage-private-kind-invalid");
    }
    private_directory(&binding.private_root)?;
    let path = binding.private_root.join(kind);
    private_directory(&path)?;
    Ok(path)
}
fn snapshot_name(id: &str) -> Result<String> {
    private_id(id)?;
    Ok(format!("shnas-{id}"))
}
fn snapshot_ref(binding: &PolicyBinding, id: &str) -> Result<String> {
    let name = snapshot_name(id)?;
    match binding.backend {
        BackendKind::Zfs => Ok(format!(
            "{}@{name}",
            binding
                .dataset
                .as_deref()
                .context("storage-policy-dataset-required")?
        )),
        BackendKind::Btrfs => Ok(storage_directory(binding, "snapshots")?
            .join(name)
            .to_str()
            .context("storage-path-invalid")?
            .into()),
        _ => bail!("storage-native-backend-unsupported"),
    }
}
fn native_snapshot_properties(binding: &PolicyBinding, id: &str) -> Result<Value> {
    let reference = snapshot_ref(binding, id)?;
    match binding.backend {
        BackendKind::Zfs => {
            // Snapshot GUID, exact name and type are checked together. Listing a
            // similarly prefixed child dataset must never count as this snapshot.
            let output = probe(
                "zfs",
                &[
                    "list",
                    "-H",
                    "-p",
                    "-o",
                    "name,type,guid,used,creation",
                    "-t",
                    "snapshot",
                    &reference,
                ],
            )?;
            let rows = output.lines().collect::<Vec<_>>();
            if rows.len() != 1 {
                bail!("storage-snapshot-observation-invalid");
            }
            let parts = rows[0].split('\t').collect::<Vec<_>>();
            if parts.len() != 5
                || parts[0] != reference
                || parts[1] != "snapshot"
                || parts[2].parse::<u64>().is_err()
            {
                bail!("storage-snapshot-observation-invalid");
            }
            Ok(
                json!({"native_ref":reference,"native_id":parts[2],"bytes":parts[3].parse::<u64>().unwrap_or(0),"created":parts[4].parse::<i64>().unwrap_or(0),"readonly":true,"consistency":"filesystem-only","application_recovery_point":false}),
            )
        }
        BackendKind::Btrfs => {
            let path = Path::new(&reference);
            let (_, metadata) = canonical_directory(path)?;
            if metadata.ino() != 256 {
                bail!("storage-snapshot-subvolume-required");
            }
            let properties = btrfs_show(path)?;
            if properties
                .get("Flags")
                .is_none_or(|value| !value.split_whitespace().any(|part| part == "readonly"))
            {
                bail!("storage-snapshot-not-readonly");
            }
            let expected = binding
                .native_id
                .split_once(':')
                .context("storage-policy-subvolume-id-invalid")?
                .1;
            if properties.get("Parent UUID").map(String::as_str) != Some(expected) {
                bail!("storage-snapshot-origin-mismatch");
            }
            Ok(
                json!({"native_ref":reference,"native_id":properties["UUID"],"readonly":true,"consistency":"filesystem-only","application_recovery_point":false}),
            )
        }
        _ => bail!("storage-native-backend-unsupported"),
    }
}

fn backend_version(backend: BackendKind) -> Option<String> {
    let output = match backend {
        BackendKind::Zfs => probe("zfs", &["version"]),
        BackendKind::Btrfs => probe("btrfs", &["version"]),
        _ => return None,
    }
    .ok()?;
    Some(
        output
            .lines()
            .take(2)
            .collect::<Vec<_>>()
            .join("; ")
            .chars()
            .take(256)
            .collect(),
    )
}
fn observed_namespace_root(config: &Config, binding: &PolicyBinding) -> Result<Vec<u8>> {
    let conn = db::open_readonly(&config.db)?;
    let tx = conn.unchecked_transaction()?;
    let token = crate::namespace_move::root_observation_token(&tx, config, &binding.namespace)?;
    let root = crate::namespace_move::namespace_root_in(&tx, config, &binding.namespace, true)?;
    if fs::canonicalize(root)? != binding.path {
        bail!("storage-host-namespace-path-mismatch");
    }
    tx.commit()?;
    Ok(token)
}

struct BindingObservation<'a> {
    binding: &'a PolicyBinding,
    state: &'static str,
    reason: String,
    identity: String,
    version: Option<String>,
    observed: i64,
    root_token: Option<Vec<u8>>,
}

fn record_binding_observation(
    conn: &rusqlite::Connection,
    config: &Config,
    policy_sha256: &str,
    mut value: BindingObservation<'_>,
) -> Result<Value> {
    let binding = value.binding;
    if let Some(before) = value.root_token.as_ref() {
        let current =
            crate::namespace_move::root_observation_token(conn, config, &binding.namespace);
        if current.as_ref().ok() != Some(before) {
            value.state = "unavailable";
            value.reason = "namespace-location-changed".into();
            value.identity = "{}".into();
        }
    }
    conn.execute("INSERT INTO native_storage_bindings(namespace,backend,generation,policy_sha256,host_path,dataset,identity,backend_version,state,reason,observed,contract) VALUES(?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(namespace) DO UPDATE SET backend=excluded.backend,generation=excluded.generation,policy_sha256=excluded.policy_sha256,host_path=excluded.host_path,dataset=excluded.dataset,identity=excluded.identity,backend_version=excluded.backend_version,state=excluded.state,reason=excluded.reason,observed=excluded.observed,contract=excluded.contract",params![binding.namespace,serde_json::to_value(binding.backend)?.as_str(),binding.generation,policy_sha256,binding.path.to_str(),binding.dataset,value.identity,value.version,value.state,value.reason,value.observed,serde_json::to_string(binding)?])?;
    Ok(json!({"namespace":binding.namespace,"state":value.state,"reason":value.reason}))
}

pub fn observe_bindings(config: &Config) -> Result<Value> {
    if unsafe { libc::geteuid() } != 0 {
        bail!("storage-root-required");
    }
    let loaded = load_policy()?;
    let mut observations = Vec::new();
    let mut collected = Vec::new();
    for binding in &loaded.policy.bindings {
        let observation = (|| -> Result<(TargetIdentity, Vec<u8>)> {
            let token = observed_namespace_root(config, binding)?;
            Ok((revalidate(binding, None)?, token))
        })();
        let (state, reason, identity, root_token) = match observation {
            Ok((identity, token)) => (
                "configured",
                "host-identity-observed".to_owned(),
                serde_json::to_string(&identity)?,
                Some(token),
            ),
            Err(error) => (
                "unavailable",
                error
                    .to_string()
                    .split(':')
                    .next()
                    .unwrap_or("storage-unavailable")
                    .to_owned(),
                "{}".into(),
                None,
            ),
        };
        let version = backend_version(binding.backend);
        collected.push(BindingObservation {
            binding,
            state,
            reason,
            identity,
            version,
            observed: auth::now(),
            root_token,
        });
    }
    // Slow filesystem/tool probes must not hold SQLite's sole writer lock.
    // The policy is checked again before recording the observation batch.
    if load_policy()?.sha256 != loaded.sha256 {
        bail!("storage-policy-changed");
    }
    let mut connection = db::open(&config.db)?;
    let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    for value in collected {
        observations.push(record_binding_observation(
            &tx,
            config,
            &loaded.sha256,
            value,
        )?);
    }
    // Removed policy mappings lose eligibility immediately, independently of
    // whether an old successful operation observation remains in the DB.
    tx.execute("UPDATE native_storage_bindings SET state='disabled',reason='policy-binding-removed',observed=? WHERE policy_sha256<>?",params![auth::now(),loaded.sha256])?;
    tx.commit()?;
    Ok(json!({"v":1,"bindings":observations}))
}

/// Schema 77. Bindings are observations of a host policy, never authority for a
/// privileged command. The host policy is loaded independently by the worker.
pub fn migrate_native_storage(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    tx.execute_batch(r#"
        CREATE TABLE native_storage_bindings(
          namespace TEXT PRIMARY KEY,
          backend TEXT NOT NULL CHECK(backend IN ('zfs','btrfs')),
          generation INTEGER NOT NULL CHECK(generation>0),
          policy_sha256 TEXT NOT NULL,
          host_path TEXT NOT NULL,
          dataset TEXT,
          identity TEXT NOT NULL,
          backend_version TEXT,
          state TEXT NOT NULL CHECK(state IN ('configured','unavailable','disabled')),
          reason TEXT NOT NULL,
          observed INTEGER NOT NULL,
          contract TEXT NOT NULL
        );
        CREATE TABLE native_storage_observations(
          namespace TEXT NOT NULL,
          operation TEXT NOT NULL,
          generation INTEGER NOT NULL,
          policy_sha256 TEXT NOT NULL,
          identity TEXT NOT NULL,
          success INTEGER NOT NULL CHECK(success IN (0,1)),
          detail TEXT NOT NULL,
          checked_at INTEGER NOT NULL,
          PRIMARY KEY(namespace,operation)
        );
        CREATE TABLE native_snapshot_records(
          id TEXT PRIMARY KEY,
          namespace TEXT NOT NULL,
          owner_id TEXT NOT NULL,
          scope TEXT NOT NULL,
          label TEXT NOT NULL,
          backend TEXT NOT NULL CHECK(backend IN ('zfs','btrfs')),
          native_ref TEXT,
          source_identity TEXT NOT NULL,
          generation INTEGER NOT NULL CHECK(generation>0),
          policy_sha256 TEXT NOT NULL,
          state TEXT NOT NULL CHECK(state IN ('queued','creating','ready','failed','cancelled')),
          job_id TEXT NOT NULL,
          manifest TEXT,
          created INTEGER NOT NULL,
          updated INTEGER NOT NULL
        );
        CREATE INDEX native_snapshot_owner_idx ON native_snapshot_records(owner_id,scope,created,id);
        CREATE UNIQUE INDEX native_snapshot_job_idx ON native_snapshot_records(job_id);
        CREATE TABLE native_storage_streams(
          id TEXT PRIMARY KEY,
          namespace TEXT NOT NULL,
          snapshot_id TEXT NOT NULL,
          generation INTEGER NOT NULL,
          policy_sha256 TEXT NOT NULL,
          source_identity TEXT NOT NULL,
          bytes INTEGER NOT NULL DEFAULT 0,
          sha256 TEXT,
          state TEXT NOT NULL CHECK(state IN ('creating','ready','failed')),
          created INTEGER NOT NULL,
          updated INTEGER NOT NULL
        );
        CREATE TABLE native_storage_receives(
          id TEXT PRIMARY KEY,
          namespace TEXT NOT NULL,
          stream_id TEXT NOT NULL,
          generation INTEGER NOT NULL,
          policy_sha256 TEXT NOT NULL,
          source_identity TEXT NOT NULL,
          target TEXT NOT NULL,
          state TEXT NOT NULL CHECK(state IN ('receiving','ready','resumable','failed')),
          manifest TEXT,
          created INTEGER NOT NULL,
          updated INTEGER NOT NULL
        );
    "#)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn policy_binding() -> PolicyBinding {
        PolicyBinding {
            namespace: "shared".into(),
            backend: BackendKind::Zfs,
            path: "/srv/shnas/shared".into(),
            generation: 1,
            dataset: Some("tank/shared".into()),
            native_id: "42".into(),
            private_root: "/srv/shnas-private".into(),
            recovery_dataset: Some("tank/recovery".into()),
            recovery_native_id: Some("43".into()),
            operations: [
                "snapshot",
                "clone",
                "restore-clone",
                "scrub",
                "quota",
                "send",
                "receive",
                "resume",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            quota_ceiling_bytes: Some(1_000_000),
            timeout_seconds: 600,
            stream_max_bytes: 1024 * 1024,
        }
    }
    #[test]
    fn mount_discovery_uses_component_boundaries_and_the_topmost_exact_mount() {
        let mounts="10 1 8:1 / / rw - ext4 /dev/sda1 rw\n11 10 0:22 / /srv/shnas/shared-evil rw - zfs tank/other rw\n12 10 0:23 / /srv/shnas/shared rw - zfs tank/shared rw\n15 10 0:24 / /srv/shnas/shared rw - zfs tank/replaced rw\n16 10 0:25 /subvol /srv/space\\040name rw - btrfs /dev/loop1 rw\n";
        let identity = mount_for(Path::new("/srv/shnas/shared"), mounts).unwrap();
        assert_eq!(identity.mount_id, 15);
        assert_eq!(identity.source, "tank/replaced");
        assert_eq!(
            mount_for(Path::new("/srv/shnas/shared2"), mounts)
                .unwrap()
                .mount_id,
            10
        );
        assert_eq!(
            mount_for(Path::new("/srv/space name/file"), mounts)
                .unwrap()
                .root,
            "/subvol"
        );
        assert!(unescape_mount("bad\\000path").is_err());
        assert!(unescape_mount("bad\\777path").is_err());
        assert!(mount_for(Path::new("/srv"), "unstructured output").is_err());
    }
    #[test]
    fn btrfs_subvolume_and_private_directory_queries_use_the_observed_mountpoint() {
        let mounts = "10 1 8:1 / / rw - ext4 /dev/sda1 rw\n11 10 0:22 / /srv/pool rw,nosuid,nodev - btrfs /dev/loop0 rw\n";
        for path in ["/srv/pool/homes/alice", "/srv/pool/private/snapshots"] {
            let path = Path::new(path);
            let mount = mount_for(path, mounts).unwrap();
            let query = btrfs_filesystem_query(path, &mount, mounts).unwrap();
            assert_eq!(query[3], "/srv/pool");
            assert_ne!(Path::new(&query[3]), path);
        }
        let root_mount = "10 1 0:22 / / rw - btrfs /dev/sda1 rw\n";
        let path = Path::new("/srv/namespace");
        let mount = mount_for(path, root_mount).unwrap();
        assert_eq!(
            btrfs_filesystem_query(path, &mount, root_mount).unwrap()[3],
            "/"
        );
        assert!(
            safe_absolute(Path::new("/")).is_err(),
            "read-only discovery must not widen operation targets"
        );
    }
    #[test]
    fn btrfs_filesystem_query_rejects_replaced_overmounted_or_unrelated_paths() {
        let mounts = "10 1 8:1 / / rw - ext4 /dev/sda1 rw\n11 10 0:22 / /srv/pool rw,nosuid,nodev - btrfs /dev/loop0 rw\n";
        let path = Path::new("/srv/pool/private/snapshots");
        let original = mount_for(path, mounts).unwrap();
        assert!(
            btrfs_filesystem_query(Path::new("/srv/pool-other/private"), &original, mounts)
                .is_err()
        );
        for changed in [
            mounts.replace("11 10", "12 10"),
            mounts.replace("0:22", "0:23"),
            mounts.replace("/dev/loop0", "/dev/loop1"),
            mounts.replace("rw,nosuid,nodev", "rw"),
            format!("{mounts}12 11 0:23 /other /srv/pool/private rw - btrfs /dev/loop1 rw\n"),
        ] {
            assert!(btrfs_filesystem_query(path, &original, &changed).is_err());
        }
        let nested =
            format!("{mounts}12 11 0:23 /other /srv/pool/private rw - btrfs /dev/loop1 rw\n");
        let current = mount_for(path, &nested).unwrap();
        assert_eq!(
            btrfs_filesystem_query(path, &current, &nested).unwrap()[3],
            "/srv/pool/private"
        );
    }
    #[test]
    fn btrfs_filesystem_output_requires_exactly_one_valid_identity() {
        let id = "db882869-2580-45dc-a76f-39fc7b6e67a1";
        let output = format!("Label: none  uuid: {id}\n\tTotal devices 1 FS bytes used 147456\n\tdevid 1 size 1073741824 used 138412032 path /dev/loop0\n");
        assert_eq!(btrfs_filesystem_id(&output).unwrap(), id);
        assert!(btrfs_filesystem_id("").is_err());
        assert!(btrfs_filesystem_id("Label: none uuid: invalid\n").is_err());
        assert!(btrfs_filesystem_id(&format!("{output}{output}")).is_err());
    }
    // Captured from the private Oracle Btrfs 6.6.3 fixture. The two-word Max
    // headings and display-only Path must not shift a namespace's quota.
    const BTRFS_663_QGROUPS: &str = "Qgroupid    Referenced    Exclusive  Max referenced  Max exclusive Parent     Path \n--------    ----------    ---------  --------------  ------------- ------     ---- \n0/5            1859584      1859584            none           none -          <toplevel>\n0/256            20480        20480        67108864           none -          data/homes/move-admin\n0/257            16384        16384        67108864           none -          data/move-private/data\n";

    #[test]
    fn migration_quota_reads_the_actual_btrfs_663_table_and_space_containing_paths() {
        let expected = json!({"backend":"btrfs","referenced_limit":67_108_864u64,"exclusive_limit":null,"parent_qgroups":[],"accounting_consistent":true});
        assert_eq!(
            btrfs_migration_quota_contract(BTRFS_663_QGROUPS, "256").unwrap(),
            expected
        );
        assert_eq!(
            btrfs_migration_quota_contract(BTRFS_663_QGROUPS, "257").unwrap(),
            expected
        );
        let spaced = format!(
            "Syncing...\n{}",
            BTRFS_663_QGROUPS.replace("data/homes/move-admin", "data/homes/이동 대상 1/9 none")
        );
        assert_eq!(
            btrfs_migration_quota_contract(&spaced, "256").unwrap(),
            expected
        );
        let top = btrfs_migration_quota_contract(BTRFS_663_QGROUPS, "5").unwrap();
        assert!(top["referenced_limit"].is_null());
        assert!(top["exclusive_limit"].is_null());
    }

    #[test]
    fn migration_quota_retains_legacy_headings_and_both_raw_limits() {
        let legacy = "qgroupid rfer excl max_rfer max_excl parent\n-------- ---- ---- -------- -------- ------\n0/256 20480 20480 67108864 33554432 ---\n";
        let expected = json!({"backend":"btrfs","referenced_limit":67_108_864u64,"exclusive_limit":33_554_432u64,"parent_qgroups":[],"accounting_consistent":true});
        for empty in ["---", "none", "-"] {
            assert_eq!(
                btrfs_migration_quota_contract(
                    &legacy.replace("33554432 ---", &format!("33554432 {empty}")),
                    "256"
                )
                .unwrap(),
                expected
            );
        }
        let with_path = legacy
            .replace("max_excl parent", "max_excl parent path")
            .replace(
                "-------- -------- ------\n",
                "-------- -------- ------ ----\n",
            )
            .replace("33554432 ---\n", "33554432 --- data/공백 경로\n");
        assert_eq!(
            btrfs_migration_quota_contract(&with_path, "256").unwrap(),
            expected
        );
    }

    #[test]
    fn migration_quota_never_drops_a_parent_hierarchy_or_accepts_missing_parent_evidence() {
        for parent in ["1/100", "1/100,2/200", "unknown"] {
            let output = BTRFS_663_QGROUPS.replace(
                "none -          data/homes/move-admin",
                &format!("none {parent}          data/homes/move-admin"),
            );
            let error = btrfs_migration_quota_contract(&output, "256")
                .err()
                .unwrap();
            assert_eq!(
                error.to_string(),
                "storage-migration-parent-qgroup-unsupported"
            );
        }
        // A qgroup report requested without -p is not proof of no parents.
        let no_parent = BTRFS_663_QGROUPS
            .replace("Parent     ", "")
            .replace("------     ", "")
            .replace(" -          ", " ");
        assert!(btrfs_migration_quota_contract(&no_parent, "256").is_err());
    }

    #[test]
    fn migration_quota_rejects_ambiguous_truncated_or_non_raw_observations() {
        let source_row = BTRFS_663_QGROUPS
            .lines()
            .find(|line| line.starts_with("0/256 "))
            .unwrap();
        for output in [
            format!("{BTRFS_663_QGROUPS}{source_row}\n"),
            format!("{source_row}\n{BTRFS_663_QGROUPS}"),
            format!("{BTRFS_663_QGROUPS}{BTRFS_663_QGROUPS}"),
            BTRFS_663_QGROUPS.replace(source_row, "0/256 20480 20480 67108864 none"),
            BTRFS_663_QGROUPS.replace(source_row, ""),
            BTRFS_663_QGROUPS.replace(
                "Max referenced  Max exclusive",
                "Max exclusive  Max referenced",
            ),
            BTRFS_663_QGROUPS.replace("Parent     Path", "Parent     Parent"),
            BTRFS_663_QGROUPS.replace("67108864", "64MiB"),
            BTRFS_663_QGROUPS.replace("67108864", "18446744073709551616"),
            BTRFS_663_QGROUPS.replace("67108864", "-1"),
            BTRFS_663_QGROUPS.replace("67108864", "+67108864"),
            BTRFS_663_QGROUPS.replace("0/256 ", "0/0256 "),
        ] {
            assert!(
                btrfs_migration_quota_contract(&output, "256").is_err(),
                "accepted invalid quota observation: {output}"
            );
        }
    }
    #[test]
    fn mount_identity_preserves_security_restrictions_without_confusing_native_readonly_transition()
    {
        let base="12 1 0:23 / /srv/data rw,nosuid,nodev,noexec,nosymfollow,relatime - btrfs /dev/loop0 rw,context=system_u:object_r:fixture_t:s0\n";
        let original = mount_for(Path::new("/srv/data/folder"), base).unwrap();
        assert_eq!(
            original.security_options,
            vec![
                "context=system_u:object_r:fixture_t:s0",
                "nodev",
                "noexec",
                "nosuid",
                "nosymfollow"
            ]
        );
        assert_eq!(
            original,
            mount_for(Path::new("/srv/data/folder"), &base.replace(" rw", " ro")).unwrap()
        );
        assert_ne!(
            original,
            mount_for(Path::new("/srv/data/folder"), &base.replace(",nosuid", "")).unwrap()
        );
        assert_ne!(
            original,
            mount_for(
                Path::new("/srv/data/folder"),
                &base.replace("fixture_t", "unconfined_t")
            )
            .unwrap()
        );
    }
    #[test]
    fn root_policy_rejects_scope_escape_recovery_overlap_and_ambiguous_bindings() {
        let good = policy_binding();
        assert!(validate_policy(&Policy {
            version: 1,
            bindings: vec![good.clone()]
        })
        .is_ok());
        for dataset in ["-F", "tank/a/../b", "tank/a@snap", "tank/a\nother"] {
            let mut bad = good.clone();
            bad.dataset = Some(dataset.into());
            assert!(validate_policy(&Policy {
                version: 1,
                bindings: vec![bad]
            })
            .is_err());
        }
        let mut bad = good.clone();
        bad.recovery_dataset = Some("tank/shared/recovery".into());
        assert!(validate_policy(&Policy {
            version: 1,
            bindings: vec![bad]
        })
        .is_err());
        let mut bad = good.clone();
        bad.private_root = "/srv/shnas/shared/private".into();
        assert!(validate_policy(&Policy {
            version: 1,
            bindings: vec![bad]
        })
        .is_err());
        let mut other = good.clone();
        other.namespace = "home:u2".into();
        other.path = "/srv/shnas/home-u2".into();
        other.private_root = "/srv/shnas-private/child".into();
        assert!(validate_policy(&Policy {
            version: 1,
            bindings: vec![good.clone(), other]
        })
        .is_err());
        let mut bad = good.clone();
        bad.operations.insert("destroy".into());
        assert!(validate_policy(&Policy {
            version: 1,
            bindings: vec![bad]
        })
        .is_err());
        let mut bad = good;
        bad.recovery_native_id = None;
        assert!(validate_policy(&Policy {
            version: 1,
            bindings: vec![bad]
        })
        .is_err());
    }
    #[test]
    fn root_policy_load_refuses_world_readable_hardlinked_or_symlinked_authority() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("policy.json");
        fs::write(
            &path,
            serde_json::to_vec(&json!({"version":1,"bindings":[policy_binding()]})).unwrap(),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        if unsafe { libc::geteuid() } != 0 {
            assert!(load_policy_from(&path).is_err());
            return;
        }
        assert!(load_policy_from(&path).is_ok());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_policy_from(&path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::hard_link(&path, tmp.path().join("hardlink")).unwrap();
        assert!(load_policy_from(&path).is_err());
        fs::remove_file(tmp.path().join("hardlink")).unwrap();
        std::os::unix::fs::symlink(&path, tmp.path().join("link")).unwrap();
        assert!(load_policy_from(&tmp.path().join("link")).is_err());
        fs::create_dir(tmp.path().join("unsafe-parent")).unwrap();
        fs::set_permissions(
            tmp.path().join("unsafe-parent"),
            fs::Permissions::from_mode(0o777),
        )
        .unwrap();
        fs::rename(&path, tmp.path().join("unsafe-parent/policy.json")).unwrap();
        assert!(load_policy_from(&tmp.path().join("unsafe-parent/policy.json")).is_err());
    }
    #[test]
    fn nofollow_directory_resolution_refuses_intermediate_links_and_pseudo_filesystems() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("real")).unwrap();
        fs::create_dir(tmp.path().join("real/sub")).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("real"), tmp.path().join("link")).unwrap();
        assert!(canonical_directory(&tmp.path().join("real/sub")).is_ok());
        assert!(canonical_directory(&tmp.path().join("link/sub")).is_err());
        assert!(safe_absolute(Path::new("/proc/self/root/etc")).is_err());
        assert!(safe_absolute(Path::new("/dev/zfs")).is_err());
        assert!(safe_absolute(Path::new("/srv/x/../data")).is_err());
        assert!(private_id("ABCDEF00-0000-0000-0000-000000000000").is_err());
        assert!(private_id("../../outside").is_err());
    }
    #[test]
    fn native_requests_have_closed_operation_specific_parameters() {
        let base = json!({"v":1,"scope":"shared","operation":"snapshot","label":"검증"});
        assert!(serde_json::from_value::<NativeRequest>(base.clone())
            .unwrap()
            .validate()
            .is_ok());
        let mut bad = base.clone();
        bad["program"] = json!("sh");
        assert!(serde_json::from_value::<NativeRequest>(bad).is_err());
        let mut bad = base.clone();
        bad["snapshot_id"] = json!(uuid::Uuid::new_v4().to_string());
        assert!(serde_json::from_value::<NativeRequest>(bad)
            .unwrap()
            .validate()
            .is_err());
        let mut bad = base;
        bad["operation"] = json!("destroy");
        assert!(serde_json::from_value::<NativeRequest>(bad).is_err());
        assert!(serde_json::from_value::<NativeRequest>(
            json!({"v":1,"scope":"shared","operation":"quota","quota_bytes":0})
        )
        .unwrap()
        .validate()
        .is_err());
        assert!(serde_json::from_value::<NativeRequest>(json!({"v":1,"scope":"shared","operation":"resume","receive_id":uuid::Uuid::new_v4().to_string(),"resume_token":"attacker-input"})).is_err());
    }
}
