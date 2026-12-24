use anyhow::{Context, Result, anyhow, bail};
use auto_launch::{AutoLaunchBuilder, MacOSLaunchMode, WindowsEnableMode};
use chrono::{DateTime, Utc};
use directories::ProjectDirs;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};
use url::Url;
use uuid::Uuid;

pub const APP_ID: &str = "io.shnas.sync";
pub const APP_NAME: &str = "shNAS Sync";
const CONFIG_VERSION: u32 = 1;
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncProfile {
    pub id: Uuid,
    pub name: String,
    pub server: String,
    pub local: PathBuf,
    #[serde(default)]
    pub remote_path: String,
    pub direction: String,
    #[serde(default)]
    pub delete: bool,
    pub interval_seconds: u64,
    #[serde(default)]
    pub bandwidth_kbps: u64,
    #[serde(default)]
    pub paused: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DesktopConfig {
    pub version: u32,
    #[serde(default)]
    pub start_on_login: bool,
    #[serde(default)]
    pub profiles: Vec<SyncProfile>,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            start_on_login: false,
            profiles: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub lock_file: PathBuf,
    pub log_file: PathBuf,
}

pub struct InstanceLock {
    file: File,
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

fn clean_text(value: &str, max_chars: usize) -> String {
    value
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect()
}

pub fn normalize_server(raw: &str) -> Result<String> {
    let raw = raw.trim().trim_end_matches('/');
    let url = Url::parse(raw).context("서버 URL이 올바르지 않습니다")?;
    if url.scheme() != "https"
        || url.username() != ""
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none()
        || !url.path().is_empty() && url.path() != "/"
    {
        bail!("데스크톱 앱 페어링은 경로 없는 HTTPS 서버 URL만 허용합니다")
    }
    let mut normalized = url;
    normalized.set_path("");
    Ok(normalized.as_str().trim_end_matches('/').to_owned())
}

pub fn normalize_remote_path(raw: &str) -> Result<String> {
    let replaced = raw.replace('\\', "/");
    let mut parts = Vec::new();
    for part in replaced.trim_matches('/').split('/') {
        if part.is_empty() {
            continue;
        }
        if part == "." || part == ".." || part.contains('\0') || part.chars().any(char::is_control)
        {
            bail!("원격 경로가 올바르지 않습니다")
        }
        parts.push(part);
    }
    let joined = parts.join("/");
    if joined.len() > 1024 {
        bail!("원격 경로가 너무 깁니다")
    }
    Ok(joined)
}

impl SyncProfile {
    fn validate_persisted(&self) -> Result<()> {
        if clean_text(&self.name, 64) != self.name || self.name.is_empty() {
            bail!("동기화 이름이 올바르지 않습니다")
        }
        if normalize_server(&self.server)? != self.server {
            bail!("정규화되지 않은 서버 URL입니다")
        }
        if !self.local.is_absolute()
            || self.local.components().any(|component| {
                matches!(
                    component,
                    std::path::Component::CurDir | std::path::Component::ParentDir
                )
            })
        {
            bail!("로컬 폴더는 정규화된 절대 경로여야 합니다")
        }
        if normalize_remote_path(&self.remote_path)? != self.remote_path {
            bail!("정규화되지 않은 원격 경로입니다")
        }
        if !matches!(self.direction.as_str(), "two-way" | "pull" | "push") {
            bail!("동기화 방향이 올바르지 않습니다")
        }
        if !(10..=86_400).contains(&self.interval_seconds) {
            bail!("동기화 간격은 10초에서 24시간 사이여야 합니다")
        }
        if self.bandwidth_kbps > 10_000_000 {
            bail!("대역폭 제한이 너무 큽니다")
        }
        Ok(())
    }

    pub fn new(
        name: &str,
        server: &str,
        local: &Path,
        remote_path: &str,
        direction: &str,
        delete: bool,
        interval_seconds: u64,
        bandwidth_kbps: u64,
    ) -> Result<Self> {
        let name = clean_text(name, 64);
        if name.is_empty() {
            bail!("동기화 이름을 입력하세요")
        }
        let server = normalize_server(server)?;
        let local = local
            .canonicalize()
            .with_context(|| format!("로컬 폴더를 열 수 없습니다: {}", local.display()))?;
        if !local.is_dir() {
            bail!("로컬 경로는 폴더여야 합니다")
        }
        if !matches!(direction, "two-way" | "pull" | "push") {
            bail!("동기화 방향이 올바르지 않습니다")
        }
        if !(10..=86_400).contains(&interval_seconds) {
            bail!("동기화 간격은 10초에서 24시간 사이여야 합니다")
        }
        if bandwidth_kbps > 10_000_000 {
            bail!("대역폭 제한이 너무 큽니다")
        }
        Ok(Self {
            id: Uuid::new_v4(),
            name,
            server,
            local,
            remote_path: normalize_remote_path(remote_path)?,
            direction: direction.to_owned(),
            delete,
            interval_seconds,
            bandwidth_kbps,
            paused: false,
            created_at: Utc::now(),
        })
    }

    /// `any_deletion`: also when most of the folder would go. Only for the one run that was asked for.
    pub fn sync_args(&self, any_deletion: bool) -> Vec<String> {
        let mut args = vec![
            "--server".into(),
            self.server.clone(),
            "--local".into(),
            self.local.display().to_string(),
            "--scope".into(),
            "home".into(),
            "--direction".into(),
            self.direction.clone(),
            "--once".into(),
        ];
        if !self.remote_path.is_empty() {
            args.extend(["--remote-path".into(), self.remote_path.clone()]);
        }
        if self.delete {
            args.push(
                if any_deletion {
                    "--allow-mass-delete"
                } else {
                    "--delete"
                }
                .into(),
            );
        }
        if self.bandwidth_kbps > 0 {
            args.extend(["--bandwidth-kbps".into(), self.bandwidth_kbps.to_string()]);
        }
        args
    }

    pub fn pair_args(&self) -> Vec<String> {
        let mut args = vec![
            "pair".into(),
            "--server".into(),
            self.server.clone(),
            "--local".into(),
            self.local.display().to_string(),
            "--name".into(),
            self.name.clone(),
        ];
        if !self.remote_path.is_empty() {
            args.extend(["--remote-path".into(), self.remote_path.clone()]);
        }
        args
    }

    pub fn unpair_args(&self) -> Vec<String> {
        let mut args = vec![
            "unpair".into(),
            "--server".into(),
            self.server.clone(),
            "--local".into(),
            self.local.display().to_string(),
        ];
        if !self.remote_path.is_empty() {
            args.extend(["--remote-path".into(), self.remote_path.clone()]);
        }
        args
    }
}

impl DesktopConfig {
    pub fn validate(&self) -> Result<()> {
        if self.version != CONFIG_VERSION {
            bail!("지원하지 않는 데스크톱 설정 버전입니다")
        }
        if self.profiles.len() > 64 {
            bail!("동기화 폴더는 최대 64개까지 지원합니다")
        }
        let mut ids = BTreeSet::new();
        let mut locals = BTreeSet::new();
        for profile in &self.profiles {
            if !ids.insert(profile.id) {
                bail!("중복된 동기화 ID가 있습니다")
            }
            profile.validate_persisted()?;
            let local_key = if cfg!(windows) {
                profile.local.display().to_string().to_lowercase()
            } else {
                profile.local.display().to_string()
            };
            if !locals.insert(local_key) {
                bail!("같은 로컬 폴더를 두 번 등록할 수 없습니다")
            }
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let metadata = fs::symlink_metadata(path)?;
        if metadata.file_type().is_symlink()
            || !metadata.is_file()
            || metadata.len() > MAX_CONFIG_BYTES
        {
            bail!("안전하지 않은 데스크톱 설정 파일입니다")
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        File::open(path)?
            .take(MAX_CONFIG_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_CONFIG_BYTES {
            bail!("데스크톱 설정 파일이 너무 큽니다")
        }
        let config: Self =
            serde_json::from_slice(&bytes).context("데스크톱 설정 파일이 손상되었습니다")?;
        config.validate()?;
        Ok(config)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let parent = path.parent().context("설정 디렉터리가 없습니다")?;
        fs::create_dir_all(parent)?;
        set_private_dir(parent)?;
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        if bytes.len() as u64 > MAX_CONFIG_BYTES {
            bail!("데스크톱 설정이 너무 큽니다")
        }
        let temporary = parent.join(format!(".config.{}.tmp", Uuid::new_v4().simple()));
        let result = (|| -> Result<()> {
            let mut options = OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temporary)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            replace_file(&temporary, path)?;
            set_private_file(path)?;
            sync_parent(parent)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    pub fn profile_map(&self) -> HashMap<Uuid, SyncProfile> {
        self.profiles.iter().cloned().map(|p| (p.id, p)).collect()
    }
}

pub fn app_paths() -> Result<AppPaths> {
    let dirs = ProjectDirs::from("io", "shnas", "sync")
        .ok_or_else(|| anyhow!("운영체제 설정 디렉터리를 찾을 수 없습니다"))?;
    let config_dir = dirs.config_dir().to_path_buf();
    Ok(AppPaths {
        config_file: config_dir.join("desktop.json"),
        lock_file: config_dir.join("desktop.lock"),
        log_file: config_dir.join("sync.log"),
        config_dir,
    })
}

pub fn acquire_instance_lock(path: &Path) -> Result<InstanceLock> {
    let parent = path.parent().context("잠금 디렉터리가 없습니다")?;
    fs::create_dir_all(parent)?;
    set_private_dir(parent)?;
    let mut options = OpenOptions::new();
    options.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    file.try_lock_exclusive()
        .map_err(|_| anyhow!("shNAS Sync가 이미 실행 중입니다"))?;
    Ok(InstanceLock { file })
}

pub fn find_sync_cli() -> Result<PathBuf> {
    if let Ok(value) = std::env::var("SHNAS_SYNC_CLI") {
        let path = PathBuf::from(value);
        if path.is_absolute() && path.is_file() {
            return Ok(path);
        }
        bail!("SHNAS_SYNC_CLI는 존재하는 절대 파일 경로여야 합니다")
    }
    let current = std::env::current_exe()?.canonicalize()?;
    let sibling_name = if cfg!(windows) {
        "shnas-sync.exe"
    } else {
        "shnas-sync"
    };
    if let Some(parent) = current.parent() {
        let sibling = parent.join(sibling_name);
        if sibling.is_file() {
            return Ok(sibling);
        }
    }
    if let Some(path) = find_in_path(sibling_name) {
        return Ok(path);
    }
    bail!("shnas-sync 실행 파일을 찾을 수 없습니다")
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|folder| folder.join(name))
        .find(|candidate| candidate.is_file())
}

pub fn command_for(cli: &Path, args: &[String]) -> Command {
    let mut command = Command::new(cli);
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
}

pub fn configure_auto_start(enabled: bool) -> Result<bool> {
    let executable = std::env::current_exe()?.canonicalize()?;
    let executable = executable
        .to_str()
        .context("실행 파일 경로가 Unicode가 아닙니다")?;
    let auto = AutoLaunchBuilder::new()
        .set_app_name(APP_ID)
        .set_app_path(executable)
        .set_args(&["--background"])
        .set_macos_launch_mode(MacOSLaunchMode::LaunchAgent)
        .set_windows_enable_mode(WindowsEnableMode::CurrentUser)
        .build()?;
    if enabled {
        auto.enable()?;
    } else {
        auto.disable()?;
    }
    auto.is_enabled().map_err(Into::into)
}

pub fn auto_start_enabled() -> Result<bool> {
    let executable = std::env::current_exe()?.canonicalize()?;
    let executable = executable
        .to_str()
        .context("실행 파일 경로가 Unicode가 아닙니다")?;
    AutoLaunchBuilder::new()
        .set_app_name(APP_ID)
        .set_app_path(executable)
        .set_args(&["--background"])
        .set_macos_launch_mode(MacOSLaunchMode::LaunchAgent)
        .set_windows_enable_mode(WindowsEnableMode::CurrentUser)
        .build()?
        .is_enabled()
        .map_err(Into::into)
}

pub fn rotate_log(path: &Path) -> Result<File> {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            bail!("안전하지 않은 로그 파일입니다")
        }
    }
    if fs::symlink_metadata(path).is_ok_and(|m| m.len() > 4 * 1024 * 1024) {
        let previous = path.with_extension("log.previous");
        let _ = fs::remove_file(&previous);
        fs::rename(path, previous)?;
    }
    let parent = path.parent().context("로그 디렉터리가 없습니다")?;
    fs::create_dir_all(parent)?;
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    set_private_file(path)?;
    Ok(file)
}

#[cfg(unix)]
fn set_private_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!("안전하지 않은 설정 디렉터리입니다")
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

#[cfg(not(unix))]
fn set_private_dir(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!("안전하지 않은 설정 디렉터리입니다")
    }
    Ok(())
}

#[cfg(unix)]
fn set_private_file(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!("안전하지 않은 설정 파일입니다")
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(not(windows))]
fn replace_file(source: &Path, destination: &Path) -> Result<()> {
    fs::rename(source, destination)?;
    Ok(())
}

#[cfg(windows)]
fn replace_file(source: &Path, destination: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let result = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(unix)]
fn sync_parent(parent: &Path) -> Result<()> {
    File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(not(unix))]
fn sync_parent(_parent: &Path) -> Result<()> {
    Ok(())
}

#[cfg(not(unix))]
fn set_private_file(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!("안전하지 않은 설정 파일입니다")
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn profile(root: &Path) -> SyncProfile {
        SyncProfile::new(
            "Laptop Documents",
            "https://nas.example/",
            root,
            "Projects/2026",
            "two-way",
            false,
            60,
            0,
        )
        .unwrap()
    }

    #[test]
    fn profile_is_normalized_and_never_contains_credentials() {
        let temp = tempdir().unwrap();
        let profile = profile(temp.path());
        assert_eq!(profile.server, "https://nas.example");
        assert_eq!(profile.remote_path, "Projects/2026");
        let encoded = serde_json::to_string(&profile).unwrap();
        assert!(!encoded.contains("token"));
        assert!(!encoded.contains("password"));
        assert!(profile.sync_args(false).contains(&"--once".to_owned()));
        let once = SyncProfile {
            delete: true,
            ..profile.clone()
        };
        assert!(once.sync_args(false).contains(&"--delete".to_owned()));
        assert!(
            once.sync_args(true)
                .contains(&"--allow-mass-delete".to_owned())
        );
        assert!(
            !profile
                .sync_args(true)
                .iter()
                .any(|arg| arg.contains("delete"))
        );
        assert!(profile.pair_args().contains(&"pair".to_owned()));
    }

    #[test]
    fn server_and_remote_path_fail_closed() {
        for invalid in [
            "http://nas.example",
            "https://user@nas.example",
            "https://nas.example/path",
            "https://nas.example?token=x",
        ] {
            assert!(normalize_server(invalid).is_err(), "{invalid}");
        }
        assert!(normalize_remote_path("../escape").is_err());
        assert!(normalize_remote_path("safe/./bad").is_err());
    }

    #[test]
    fn config_round_trip_is_atomic_private_and_rejects_duplicates() {
        let temp = tempdir().unwrap();
        let data = temp.path().join("data");
        fs::create_dir(&data).unwrap();
        let profile = profile(&data);
        let config = DesktopConfig {
            profiles: vec![profile.clone()],
            ..DesktopConfig::default()
        };
        let path = temp.path().join("config/desktop.json");
        config.save(&path).unwrap();
        assert_eq!(DesktopConfig::load(&path).unwrap(), config);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let duplicate = DesktopConfig {
            profiles: vec![
                profile.clone(),
                SyncProfile {
                    id: Uuid::new_v4(),
                    ..profile
                },
            ],
            ..DesktopConfig::default()
        };
        assert!(duplicate.validate().is_err());
    }

    #[test]
    fn saved_config_remains_loadable_when_a_sync_folder_is_temporarily_offline() {
        let temp = tempdir().unwrap();
        let data = temp.path().join("removable");
        fs::create_dir(&data).unwrap();
        let config = DesktopConfig {
            profiles: vec![profile(&data)],
            ..DesktopConfig::default()
        };
        let path = temp.path().join("config/desktop.json");
        config.save(&path).unwrap();
        fs::remove_dir(&data).unwrap();
        assert_eq!(DesktopConfig::load(&path).unwrap(), config);
    }

    #[test]
    fn exclusive_instance_lock_rejects_second_process_handle() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("desktop.lock");
        let first = acquire_instance_lock(&path).unwrap();
        assert!(acquire_instance_lock(&path).is_err());
        drop(first);
        assert!(acquire_instance_lock(&path).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn local_control_files_reject_symlink_substitution() {
        use std::os::unix::fs::symlink;

        let temp = tempdir().unwrap();
        let victim = temp.path().join("victim");
        fs::write(&victim, b"do-not-touch").unwrap();
        let lock = temp.path().join("desktop.lock");
        symlink(&victim, &lock).unwrap();
        assert!(acquire_instance_lock(&lock).is_err());
        let log = temp.path().join("sync.log");
        symlink(&victim, &log).unwrap();
        assert!(rotate_log(&log).is_err());
        assert_eq!(fs::read(&victim).unwrap(), b"do-not-touch");
    }
}
