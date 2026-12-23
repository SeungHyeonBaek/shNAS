use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Component, Path, PathBuf},
};

#[path = "storage_native.rs"]
pub mod native;
pub use native::migrate_native_storage;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CloneMethod {
    Reflink,
    Copy,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendKind {
    Ext4,
    Btrfs,
    Zfs,
    Xfs,
    Bcachefs,
    Other,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub native_snapshot: bool,
    pub reflink: bool,
    pub native_checksum: bool,
    pub native_scrub: bool,
    pub send_receive: bool,
    pub native_quota: bool,
    pub self_healing: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureState {
    pub potential: bool,
    pub supported: bool,
    pub implemented: bool,
    pub configured: bool,
    pub active: bool,
    pub verified: bool,
    pub available: bool,
    pub reason: String,
    pub checked_at: Option<i64>,
    pub backend_version: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendInfo {
    pub kind: BackendKind,
    pub filesystem: String,
    pub capabilities: Capabilities,
    pub potential: Capabilities,
    pub implemented: Capabilities,
    pub features: std::collections::BTreeMap<String, FeatureState>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivilegedPlan {
    pub backend: BackendKind,
    pub operation: String,
    pub program: String,
    pub args: Vec<String>,
}

pub trait StorageBackend {
    fn kind(&self) -> BackendKind;
    fn capabilities(&self) -> Capabilities;
    fn snapshot_plan(&self, source: &Path, name: &str) -> Result<PrivilegedPlan>;
    fn scrub_plan(&self, target: &Path) -> Result<PrivilegedPlan>;
    fn quota_plan(&self, target: &Path, bytes: u64) -> Result<PrivilegedPlan>;
}
#[derive(Clone, Copy, Debug)]
pub struct Ext4Backend;
#[derive(Clone, Copy, Debug)]
pub struct BtrfsBackend;
#[derive(Clone, Copy, Debug)]
pub struct ZfsBackend;
#[derive(Clone, Copy, Debug)]
pub struct XfsBackend;
#[derive(Clone, Copy, Debug)]
pub struct OtherBackend(pub BackendKind);

fn empty_caps() -> Capabilities {
    Capabilities {
        native_snapshot: false,
        reflink: false,
        native_checksum: false,
        native_scrub: false,
        send_receive: false,
        native_quota: false,
        self_healing: false,
    }
}
fn potential_caps(kind: BackendKind) -> Capabilities {
    match kind {
        BackendKind::Btrfs => Capabilities {
            native_snapshot: true,
            reflink: true,
            native_checksum: true,
            native_scrub: true,
            send_receive: true,
            native_quota: true,
            self_healing: true,
        },
        BackendKind::Zfs => Capabilities {
            native_snapshot: true,
            reflink: false,
            native_checksum: true,
            native_scrub: true,
            send_receive: true,
            native_quota: true,
            self_healing: true,
        },
        BackendKind::Xfs => Capabilities { reflink: true, native_quota: true, ..empty_caps() },
        BackendKind::Bcachefs => Capabilities {
            native_snapshot: true,
            reflink: true,
            native_checksum: true,
            native_scrub: true,
            native_quota: true,
            self_healing: true,
            ..empty_caps()
        },
        BackendKind::Ext4 => Capabilities { native_quota: true, ..empty_caps() },
        BackendKind::Other => empty_caps(),
    }
}
fn implemented_caps(kind: BackendKind) -> Capabilities {
    match kind {
        BackendKind::Btrfs | BackendKind::Zfs => Capabilities {
            native_snapshot: true,
            reflink: kind == BackendKind::Btrfs,
            native_checksum: false,
            native_scrub: true,
            send_receive: true,
            native_quota: true,
            self_healing: false,
        },
        BackendKind::Xfs => Capabilities { reflink: true, ..empty_caps() },
        _ => empty_caps(),
    }
}
// Legacy booleans mean observed availability. A filesystem name alone supplies
// no evidence of namespace binding, tools, privilege or successful execution.
fn caps(_kind: BackendKind) -> Capabilities {
    empty_caps()
}
fn unconfigured_features(kind: BackendKind) -> std::collections::BTreeMap<String, FeatureState> {
    let potential = serde_json::to_value(potential_caps(kind)).expect("capability serialization");
    let implemented = serde_json::to_value(implemented_caps(kind)).expect("capability serialization");
    potential
        .as_object()
        .expect("capability object")
        .iter()
        .map(|(name, value)| {
            let possible = value.as_bool().unwrap_or(false);
            let implemented = implemented[name].as_bool().unwrap_or(false);
            let reason = if !possible {
                "filesystem-unsupported"
            } else if !implemented {
                "adapter-not-implemented"
            } else {
                "namespace-not-configured"
            };
            (
                name.clone(),
                FeatureState {
                    potential: possible,
                    supported: possible && implemented,
                    implemented,
                    configured: false,
                    active: false,
                    verified: false,
                    available: false,
                    reason: reason.into(),
                    checked_at: None,
                    backend_version: None,
                },
            )
        })
        .collect()
}
fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value != "."
        && value != ".."
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
fn path_string(path: &Path) -> Result<String> {
    if !path.is_absolute()
        || path.components().any(|part| matches!(part, Component::ParentDir | Component::CurDir))
        || path.to_str().is_none_or(|value| value.chars().any(char::is_control))
    {
        bail!("storage-path-not-absolute")
    }
    Ok(path.to_str().context("storage-path-not-utf8")?.to_owned())
}
fn btrfs_snapshot_destination(source: &Path, name: &str) -> Result<PathBuf> {
    if !valid_name(name) {
        bail!("storage-snapshot-name-invalid")
    }
    let parent = source.parent().context("storage-snapshot-parent")?;
    Ok(parent.join(".shnas-native-snapshots").join(name))
}
fn zfs_dataset(path: &Path) -> Result<String> {
    let target = native::inspect_target(path)?;
    if target.backend != BackendKind::Zfs {
        bail!("storage-zfs-dataset-required")
    }
    target.dataset.context("storage-zfs-dataset-required")
}

impl StorageBackend for Ext4Backend {
    fn kind(&self) -> BackendKind {
        BackendKind::Ext4
    }
    fn capabilities(&self) -> Capabilities {
        caps(self.kind())
    }
    fn snapshot_plan(&self, _: &Path, _: &str) -> Result<PrivilegedPlan> {
        bail!("storage-native-snapshot-unsupported")
    }
    fn scrub_plan(&self, _: &Path) -> Result<PrivilegedPlan> {
        bail!("storage-native-scrub-unsupported")
    }
    fn quota_plan(&self, target: &Path, bytes: u64) -> Result<PrivilegedPlan> {
        Ok(PrivilegedPlan {
            backend: self.kind(),
            operation: "quota-advisory".into(),
            program: "internal".into(),
            args: vec![path_string(target)?, bytes.to_string()],
        })
    }
}
impl StorageBackend for BtrfsBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Btrfs
    }
    fn capabilities(&self) -> Capabilities {
        caps(self.kind())
    }
    fn snapshot_plan(&self, source: &Path, name: &str) -> Result<PrivilegedPlan> {
        let dest = btrfs_snapshot_destination(source, name)?;
        Ok(PrivilegedPlan {
            backend: self.kind(),
            operation: "snapshot".into(),
            program: "btrfs".into(),
            args: vec!["subvolume".into(), "snapshot".into(), "-r".into(), path_string(source)?, path_string(&dest)?],
        })
    }
    fn scrub_plan(&self, target: &Path) -> Result<PrivilegedPlan> {
        Ok(PrivilegedPlan {
            backend: self.kind(),
            operation: "scrub".into(),
            program: "btrfs".into(),
            args: vec!["scrub".into(), "start".into(), "-B".into(), "-R".into(), path_string(target)?],
        })
    }
    fn quota_plan(&self, target: &Path, bytes: u64) -> Result<PrivilegedPlan> {
        Ok(PrivilegedPlan {
            backend: self.kind(),
            operation: "quota".into(),
            program: "btrfs".into(),
            args: vec!["qgroup".into(), "limit".into(), bytes.to_string(), path_string(target)?],
        })
    }
}
impl StorageBackend for ZfsBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Zfs
    }
    fn capabilities(&self) -> Capabilities {
        caps(self.kind())
    }
    fn snapshot_plan(&self, source: &Path, name: &str) -> Result<PrivilegedPlan> {
        if !valid_name(name) {
            bail!("storage-snapshot-name-invalid")
        }
        Ok(PrivilegedPlan {
            backend: self.kind(),
            operation: "snapshot".into(),
            program: "zfs".into(),
            args: vec!["snapshot".into(), format!("{}@{}", zfs_dataset(source)?, name)],
        })
    }
    fn scrub_plan(&self, target: &Path) -> Result<PrivilegedPlan> {
        let dataset = zfs_dataset(target)?;
        let pool = dataset.split('/').next().unwrap_or("").to_owned();
        Ok(PrivilegedPlan {
            backend: self.kind(),
            operation: "scrub".into(),
            program: "zpool".into(),
            args: vec!["scrub".into(), pool],
        })
    }
    fn quota_plan(&self, target: &Path, bytes: u64) -> Result<PrivilegedPlan> {
        Ok(PrivilegedPlan {
            backend: self.kind(),
            operation: "quota".into(),
            program: "zfs".into(),
            args: vec!["set".into(), format!("quota={bytes}"), zfs_dataset(target)?],
        })
    }
}
impl StorageBackend for XfsBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Xfs
    }
    fn capabilities(&self) -> Capabilities {
        caps(self.kind())
    }
    fn snapshot_plan(&self, _: &Path, _: &str) -> Result<PrivilegedPlan> {
        bail!("storage-native-snapshot-unsupported")
    }
    fn scrub_plan(&self, _: &Path) -> Result<PrivilegedPlan> {
        bail!("storage-native-scrub-unsupported")
    }
    fn quota_plan(&self, target: &Path, bytes: u64) -> Result<PrivilegedPlan> {
        Ok(PrivilegedPlan {
            backend: self.kind(),
            operation: "quota-advisory".into(),
            program: "internal".into(),
            args: vec![path_string(target)?, bytes.to_string()],
        })
    }
}
impl StorageBackend for OtherBackend {
    fn kind(&self) -> BackendKind {
        self.0
    }
    fn capabilities(&self) -> Capabilities {
        caps(self.kind())
    }
    fn snapshot_plan(&self, _: &Path, _: &str) -> Result<PrivilegedPlan> {
        bail!("storage-native-snapshot-unsupported")
    }
    fn scrub_plan(&self, _: &Path) -> Result<PrivilegedPlan> {
        bail!("storage-native-scrub-unsupported")
    }
    fn quota_plan(&self, target: &Path, bytes: u64) -> Result<PrivilegedPlan> {
        Ok(PrivilegedPlan {
            backend: self.kind(),
            operation: "quota-advisory".into(),
            program: "internal".into(),
            args: vec![path_string(target)?, bytes.to_string()],
        })
    }
}

pub fn kind_from_filesystem(filesystem: &str) -> BackendKind {
    match filesystem.trim().to_ascii_lowercase().as_str() {
        "ext4" | "ext3" | "ext2" => BackendKind::Ext4,
        "btrfs" => BackendKind::Btrfs,
        "zfs" => BackendKind::Zfs,
        "xfs" => BackendKind::Xfs,
        "bcachefs" => BackendKind::Bcachefs,
        _ => BackendKind::Other,
    }
}
pub fn filesystem_type(path: &Path) -> Result<String> {
    let c = CString::new(path.as_os_str().as_bytes())?;
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    if unsafe { libc::statfs(c.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    let magic = unsafe { stat.assume_init() }.f_type as u64;
    Ok(match magic {
        0xEF53 => "ext4",
        0x9123683E => "btrfs",
        0x2FC12FC1 => "zfs",
        0x58465342 => "xfs",
        0xCA451A4E => "bcachefs",
        _ => "other",
    }
    .into())
}
pub fn info(path: &Path) -> Result<BackendInfo> {
    let filesystem = filesystem_type(path)?;
    let kind = kind_from_filesystem(&filesystem);
    Ok(BackendInfo {
        kind,
        filesystem,
        capabilities: caps(kind),
        potential: potential_caps(kind),
        implemented: implemented_caps(kind),
        features: unconfigured_features(kind),
    })
}
pub fn backend(kind: BackendKind) -> Box<dyn StorageBackend + Send + Sync> {
    match kind {
        BackendKind::Ext4 => Box::new(Ext4Backend),
        BackendKind::Btrfs => Box::new(BtrfsBackend),
        BackendKind::Zfs => Box::new(ZfsBackend),
        BackendKind::Xfs => Box::new(XfsBackend),
        other => Box::new(OtherBackend(other)),
    }
}
pub fn profile_for_filesystem(filesystem: &str) -> Value {
    let kind = kind_from_filesystem(filesystem);
    json!({"filesystem":filesystem.to_ascii_lowercase(),"backend":kind,"capabilities":caps(kind),"potential":potential_caps(kind),"implemented":implemented_caps(kind),"features":unconfigured_features(kind)})
}

pub fn clone_file(source: &Path, target: &Path) -> Result<CloneMethod> {
    let mut src = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(source)?;
    let before = src.metadata()?;
    if !before.is_file() {
        bail!("storage-source-invalid")
    }
    let visible = fs::symlink_metadata(source)?;
    if visible.dev() != before.dev() || visible.ino() != before.ino() {
        bail!("storage-source-changed")
    }
    let mut dst = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(target)?;
    let target_identity = dst.metadata()?;
    let result = (|| -> Result<CloneMethod> {
        let rc = unsafe { libc::ioctl(dst.as_raw_fd(), 0x4004_9409u32 as _, src.as_raw_fd()) };
        let method = if rc == 0 {
            CloneMethod::Reflink
        } else {
            let error = io::Error::last_os_error();
            if !matches!(
                error.raw_os_error(),
                Some(libc::EOPNOTSUPP) | Some(libc::ENOTTY) | Some(libc::EXDEV) | Some(libc::EINVAL)
            ) {
                return Err(error.into());
            }
            // Retain both descriptors. Reopening the source or unlinking and
            // recreating the destination would reintroduce a pathname race.
            dst.set_len(0)?;
            dst.seek(SeekFrom::Start(0))?;
            src.seek(SeekFrom::Start(0))?;
            let copied = io::copy(&mut (&mut src).take(before.len().saturating_add(1)), &mut dst)?;
            if copied != before.len() {
                bail!("storage-source-changed")
            }
            CloneMethod::Copy
        };
        let after = src.metadata()?;
        let visible = fs::symlink_metadata(target)?;
        if before.len() != after.len()
            || before.mtime() != after.mtime()
            || before.mtime_nsec() != after.mtime_nsec()
            || before.ctime() != after.ctime()
            || before.ctime_nsec() != after.ctime_nsec()
            || visible.dev() != target_identity.dev()
            || visible.ino() != target_identity.ino()
        {
            bail!("storage-source-changed")
        }
        dst.sync_all()?;
        Ok(method)
    })();
    if result.is_err()
        && fs::symlink_metadata(target)
            .is_ok_and(|meta| meta.dev() == target_identity.dev() && meta.ino() == target_identity.ino())
    {
        let _ = fs::remove_file(target);
    }
    result
}

fn validate_plan(plan: &PrivilegedPlan) -> Result<()> {
    if plan.args.iter().any(|v| v.contains('\0') || v.contains('\n') || v.len() > 4096) {
        bail!("storage-command-invalid")
    };
    match (plan.program.as_str(), plan.operation.as_str(), plan.args.as_slice()) {
        ("btrfs", "snapshot", [a, b, c, source, dest])
            if a == "subvolume"
                && b == "snapshot"
                && c == "-r"
                && Path::new(source).is_absolute()
                && Path::new(dest).is_absolute() =>
        {
            Ok(())
        }
        ("btrfs", "scrub", [a, b, c, target]) if a == "scrub" && b == "start" && c == "-B" && target == "-R" => {
            bail!("storage-command-invalid")
        }
        ("btrfs", "scrub", [a, b, c, d, target])
            if a == "scrub" && b == "start" && c == "-B" && d == "-R" && Path::new(target).is_absolute() =>
        {
            Ok(())
        }
        ("btrfs", "quota", [a, b, bytes, target])
            if a == "qgroup" && b == "limit" && bytes.parse::<u64>().is_ok() && Path::new(target).is_absolute() =>
        {
            Ok(())
        }
        ("zfs", "snapshot", [a, target]) if a == "snapshot" && target.contains('@') => Ok(()),
        ("zfs", "quota", [a, quota, _dataset])
            if a == "set" && quota.strip_prefix("quota=").and_then(|v| v.parse::<u64>().ok()).is_some() =>
        {
            Ok(())
        }
        ("zpool", "scrub", [a, pool]) if a == "scrub" && valid_name(pool) => Ok(()),
        _ => bail!("storage-command-invalid"),
    }
}
/// Legacy argv plans are read-only previews. Execution must use the native
/// namespace request queue, whose root policy and identity are checked at use.
pub fn execute_privileged(plan: &PrivilegedPlan) -> Result<Value> {
    validate_plan(plan)?;
    bail!("storage-structured-native-request-required")
}

pub fn plan(path: &Path, operation: &str, name: Option<&str>, bytes: Option<u64>) -> Result<PrivilegedPlan> {
    let info = info(path)?;
    let backend = backend(info.kind);
    match operation {
        "snapshot" => backend.snapshot_plan(path, name.context("storage-snapshot-name-required")?),
        "scrub" => backend.scrub_plan(path),
        "quota" => backend.quota_plan(path, bytes.context("storage-quota-required")?),
        _ => bail!("storage-operation-invalid"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capability_profiles_are_explicit() {
        assert_eq!(profile_for_filesystem("btrfs")["potential"]["native_snapshot"], true);
        assert_eq!(profile_for_filesystem("btrfs")["capabilities"]["native_snapshot"], false);
        assert_eq!(profile_for_filesystem("ext4")["capabilities"]["native_snapshot"], false);
        assert_eq!(profile_for_filesystem("xfs")["potential"]["reflink"], true);
        assert_eq!(profile_for_filesystem("xfs")["capabilities"]["reflink"], false);
        assert_eq!(profile_for_filesystem("btrfs")["capabilities"]["native_checksum"], false);
        assert_eq!(profile_for_filesystem("btrfs")["capabilities"]["self_healing"], false);
        assert_eq!(profile_for_filesystem("zfs")["capabilities"]["self_healing"], false);
        assert_eq!(profile_for_filesystem("bcachefs")["capabilities"]["self_healing"], false)
    }
    #[test]
    fn clone_file_preserves_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let target = dir.path().join("target");
        fs::write(&source, b"shnas-storage-backend").unwrap();
        let _ = clone_file(&source, &target).unwrap();
        assert_eq!(fs::read(target).unwrap(), b"shnas-storage-backend")
    }
    #[test]
    fn btrfs_plan_is_strict_and_read_only() {
        let source = Path::new("/srv/shnas-data/shared");
        let plan = BtrfsBackend.snapshot_plan(source, "snap-1").unwrap();
        assert_eq!(plan.args[0..3], ["subvolume", "snapshot", "-r"]);
        assert!(validate_plan(&plan).is_ok());
        assert!(execute_privileged(&plan).is_err())
    }
    #[test]
    fn unsafe_snapshot_name_rejected() {
        assert!(BtrfsBackend.snapshot_plan(Path::new("/srv/data"), "../bad").is_err())
    }
}
