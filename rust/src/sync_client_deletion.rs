//! Recoverable local deletion. The caller holds the sync folder's pass lock.
//! User paths are never unlinked directly: first move the actual directory entry
//! into private staging, retain its inode, and only then remove the staged name.
use super::scoped_v2::{
    LocalFingerprint, changed_local, fingerprint, local_target, preserve_local, same_content, strict_path,
};
use super::*;

const MAX_INTENTS: usize = 4096;
const MAX_INTENT_BYTES: u64 = 32 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Identity {
    device: u64,
    inode: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    version: u8,
    id: String,
    server: String,
    scope: String,
    relative: String,
    created: i64,
    expected: LocalFingerprint,
    source: Identity,
    restore_required: bool,
    retained_file: Option<String>,
    retained_identity: Option<Identity>,
    restored_file: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Prepared,
    Staged,
    Retained,
    StagedRemoved,
}

#[cfg(unix)]
fn identity(_file: &File, metadata: &fs::Metadata) -> Result<Identity> {
    Ok(Identity { device: metadata.dev(), inode: metadata.ino() })
}

#[cfg(windows)]
fn identity(file: &File, _metadata: &fs::Metadata) -> Result<Identity> {
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct Information {
        attributes: u32,
        creation: FileTime,
        accessed: FileTime,
        written: FileTime,
        volume: u32,
        size_high: u32,
        size_low: u32,
        links: u32,
        index_high: u32,
        index_low: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(handle: *mut std::ffi::c_void, information: *mut Information) -> i32;
    }
    let mut information = Information::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
        return Err(io::Error::last_os_error()).context("could not identify staged local deletion");
    }
    Ok(Identity {
        device: u64::from(information.volume),
        inode: (u64::from(information.index_high) << 32) | u64::from(information.index_low),
    })
}

#[cfg(not(any(unix, windows)))]
fn identity(_file: &File, _metadata: &fs::Metadata) -> Result<Identity> {
    bail!("local deletion recovery is unsupported on this platform")
}

fn open_regular(path: &Path) -> Result<(File, Identity)> {
    let before = fs::symlink_metadata(path)?;
    if !before.is_file() || before.file_type().is_symlink() {
        bail!("invalid staged local deletion file");
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        bail!("invalid staged local deletion file");
    }
    let observed = identity(&file, &metadata)?;
    #[cfg(unix)]
    if before.dev() != observed.device || before.ino() != observed.inode {
        return Err(changed_local());
    }
    Ok((file, observed))
}

fn path_identity(path: &Path) -> Result<Identity> {
    Ok(open_regular(path)?.1)
}

fn snapshot(path: &Path) -> Result<(LocalFingerprint, Identity)> {
    let (file, observed) = open_regular(path)?;
    let current = fingerprint(path, None)?;
    if path_identity(path)? != observed || identity(&file, &file.metadata()?)? != observed {
        return Err(changed_local());
    }
    #[cfg(unix)]
    if current.device != Some(observed.device) || current.inode != Some(observed.inode) {
        return Err(changed_local());
    }
    Ok((current, observed))
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_scope(scope: &str) -> bool {
    matches!(scope, "home" | "shared")
        || scope.strip_prefix("team:").is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 64
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
}

fn retained_name(name: &str) -> bool {
    name.strip_prefix("retained-local/").and_then(|name| name.strip_suffix(".data")).is_some_and(valid_id)
}

fn bound_paths(root: &Path, state_dir: &Path) -> Result<(PathBuf, PathBuf)> {
    let root = root.canonicalize().context("local sync folder is unavailable")?;
    if !root.is_dir() {
        bail!("local sync folder is not a directory");
    }
    validate_state_dir(state_dir)?;
    let state_dir = state_dir.canonicalize()?;
    if state_dir != root.join(STATE_DIR_NAME) {
        bail!("local deletion state directory identity mismatch");
    }
    Ok((root, state_dir))
}

fn journal_path(state_dir: &Path, id: &str) -> PathBuf {
    state_dir.join(format!("deleting-{id}.json"))
}
fn staged_path(state_dir: &Path, id: &str) -> PathBuf {
    state_dir.join(format!("deleting-{id}.data"))
}

fn validate_intent(intent: &Intent, id: &str, server: &str, scope: &str) -> Result<()> {
    if intent.version != 1
        || !valid_id(id)
        || intent.id != id
        || intent.server != server
        || intent.scope != scope
        || !valid_scope(scope)
        || server.is_empty()
        || server.len() > 4096
        || server.chars().any(char::is_control)
        || intent.created < 0
        || intent.expected.size < 0
        || intent.expected.sha256.len() != 64
        || !intent.expected.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || intent.expected.device.is_some() != intent.expected.inode.is_some()
        || intent.retained_file.is_some() != intent.retained_identity.is_some()
        || intent.retained_file.as_deref().is_some_and(|name| !retained_name(name))
    {
        bail!("invalid local deletion journal identity");
    }
    strict_path(&intent.relative)?;
    if let Some(restored) = intent.restored_file.as_deref() {
        strict_path(restored)?;
        if !intent.restore_required
            || intent.retained_file.is_none()
            || Path::new(restored).parent() != Path::new(&intent.relative).parent()
        {
            bail!("invalid local deletion recovery path");
        }
    }
    Ok(())
}

fn save_intent(state_dir: &Path, intent: &Intent) -> Result<()> {
    let mut bytes = serde_json::to_vec(intent)?;
    bytes.push(b'\n');
    write_state(&journal_path(state_dir, &intent.id), &bytes, MAX_INTENT_BYTES, ".delete-intent.")
}

fn clear_intent(state_dir: &Path, id: &str) -> Result<()> {
    let path = journal_path(state_dir, id);
    if state_path_meta(&path, MAX_INTENT_BYTES)?.is_some() {
        fs::remove_file(&path)?;
        fsync_state_dir(state_dir)?;
    }
    Ok(())
}

struct Intents {
    entries: Vec<Intent>,
    temporary: usize,
}

fn load_intents(state_dir: &Path, server: &str, scope: &str) -> Result<Intents> {
    validate_state_dir(state_dir)?;
    let mut journals = BTreeSet::new();
    let mut data = BTreeSet::new();
    let mut temporary = 0usize;
    for entry in fs::read_dir(state_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name
            .strip_prefix(".delete-intent.")
            .is_some_and(|suffix| suffix.len() == 6 && suffix.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            state_path_meta(&entry.path(), MAX_INTENT_BYTES)?
                .context("local deletion temporary journal disappeared")?;
            temporary += 1;
        } else if let Some(suffix) = name.strip_prefix("deleting-") {
            if let Some(id) = suffix.strip_suffix(".json").filter(|id| valid_id(id)) {
                journals.insert(id.to_owned());
            } else if let Some(id) = suffix.strip_suffix(".data").filter(|id| valid_id(id)) {
                data.insert(id.to_owned());
            } else {
                bail!("invalid local deletion entry name");
            }
        }
        if journals.len().saturating_add(temporary) > MAX_INTENTS || data.len() > MAX_INTENTS {
            bail!("local deletion intent capacity exceeded");
        }
    }
    if data.iter().any(|id| !journals.contains(id)) {
        bail!("staged local deletion has no journal");
    }
    let mut entries = Vec::with_capacity(journals.len());
    for id in journals {
        let bytes = read_state(&journal_path(state_dir, &id), MAX_INTENT_BYTES)?
            .context("local deletion journal disappeared")?;
        let intent: Intent = serde_json::from_slice(&bytes).context("invalid local deletion journal")?;
        // Validate the entire batch before recover mutates any path.
        validate_intent(&intent, &id, server, scope)?;
        entries.push(intent);
    }
    Ok(Intents { entries, temporary })
}

/// Never fall back to an overwrite-capable rename or link-then-unlink of the
/// live source pathname. Unsupported filesystems fail while retaining intent.
fn rename_noreplace(source: &Path, destination: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        let source = std::ffi::CString::new(source.as_os_str().as_bytes())?;
        let destination = std::ffi::CString::new(destination.as_os_str().as_bytes())?;
        let result = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                source.as_ptr(),
                libc::AT_FDCWD,
                destination.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result == 0 {
            return Ok(());
        }
        return Err(io::Error::last_os_error().into());
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let source = std::ffi::CString::new(source.as_os_str().as_bytes())?;
        let destination = std::ffi::CString::new(destination.as_os_str().as_bytes())?;
        if unsafe { libc::renamex_np(source.as_ptr(), destination.as_ptr(), libc::RENAME_EXCL) } == 0 {
            return Ok(());
        }
        return Err(io::Error::last_os_error().into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn MoveFileExW(source: *const u16, destination: *const u16, flags: u32) -> i32;
        }
        let wide = |path: &Path| -> Result<Vec<u16>> {
            let mut path = path.as_os_str().encode_wide().collect::<Vec<_>>();
            if path.contains(&0) {
                bail!("invalid local deletion path");
            }
            path.push(0);
            Ok(path)
        };
        let source = wide(source)?;
        let destination = wide(destination)?;
        // WRITE_THROUGH only: no REPLACE_EXISTING and no COPY_ALLOWED.
        if unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), 0x8) } != 0 {
            return Ok(());
        }
        return Err(io::Error::last_os_error().into());
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    bail!("atomic no-replace local deletion is unsupported on this platform")
}

fn destination(root: &Path, relative: &str) -> Result<PathBuf> {
    strict_path(relative)?;
    let (parent, name) = relative.rsplit_once('/').unwrap_or(("", relative));
    let directory = if parent.is_empty() { root.to_path_buf() } else { local_target(root, parent)? };
    fs::create_dir_all(&directory)?;
    if !parent.is_empty() {
        local_target(root, parent)?;
    }
    // The leaf may now be an unrelated file or symlink. A create-only link or
    // no-replace rename below leaves that new object untouched.
    Ok(directory.join(name))
}

fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn matches_expected(intent: &Intent, current: &LocalFingerprint, current_id: &Identity) -> bool {
    same_content(&intent.expected, current)
        && &intent.source == current_id
        && intent.expected.device.is_none_or(|device| current.device == Some(device))
        && intent.expected.inode.is_none_or(|inode| current.inode == Some(inode))
}

fn retained_source(state_dir: &Path, intent: &Intent) -> Result<(PathBuf, Identity)> {
    let name = intent.retained_file.as_deref().context("local deletion retention is missing")?;
    if !retained_name(name) {
        bail!("invalid local deletion retained path");
    }
    let expected = intent.retained_identity.as_ref().context("local deletion retained identity missing")?;
    let report = retained_history::status(state_dir)?;
    let found = report["entries"]
        .as_array()
        .context("invalid retained local status")?
        .iter()
        .find(|entry| entry["retained_file"].as_str() == Some(name))
        .context("local deletion retained entry is missing")?;
    if found["original_path"].as_str() != Some(intent.relative.as_str())
        || found["available"] != true
        || found["state"] != "retained"
        || found["mutable"] != true
    {
        bail!("local deletion retained entry is not committed");
    }
    let path = state_dir.join(name);
    let actual = path_identity(&path)?;
    if &actual != expected {
        bail!("local deletion retained identity changed");
    }
    Ok((path, actual))
}

fn restore_regular(
    root: &Path,
    state_dir: &Path,
    intent: &mut Intent,
    source: &Path,
    expected: &Identity,
) -> Result<()> {
    if let Some(previous) = intent.restored_file.as_deref() {
        let path = destination(root, previous)?;
        if path_identity(&path).ok().as_ref() == Some(expected) {
            fsync_state_dir(path.parent().context("invalid restored local parent")?)?;
            return Ok(());
        }
    }
    let target = destination(root, &intent.relative)?;
    let restored = if path_identity(&target).ok().as_ref() == Some(expected) {
        target.clone()
    } else {
        match fs::hard_link(source, &target) {
            Ok(()) => target.clone(),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists || exists(&target)? => {
                let conflict = preserve_local(source, &target)?;
                println!("{:>8} {}", "CONFLICT", local_relative(root, &conflict)?);
                conflict
            }
            Err(error) => return Err(error).context("could not restore staged local deletion"),
        }
    };
    if path_identity(source)? != *expected || path_identity(&restored)? != *expected {
        return Err(changed_local());
    }
    let (file, _) = open_regular(&restored)?;
    file.sync_all()?;
    fsync_state_dir(restored.parent().context("invalid restored local parent")?)?;
    intent.restored_file = Some(local_relative(root, &restored)?);
    save_intent(state_dir, intent)
}

fn restore_unexpected_type(root: &Path, state_dir: &Path, intent: &Intent, staged: &Path) -> Result<()> {
    let target = destination(root, &intent.relative)?;
    // A concurrently substituted directory or symlink is moved back as an
    // object. Never follow it, read its contents, or try to unlink it as a file.
    let restored = match rename_noreplace(staged, &target) {
        Ok(()) => target,
        Err(error)
            if error.downcast_ref::<io::Error>().is_some_and(|error| error.kind() == io::ErrorKind::AlreadyExists)
                || exists(&target)? =>
        {
            let mut completed = None;
            for _ in 0..16 {
                let conflict = conflict_path(&target, Some(&format!("delete-{}", Uuid::new_v4().simple())));
                match rename_noreplace(staged, &conflict) {
                    Ok(()) => {
                        completed = Some(conflict);
                        break;
                    }
                    Err(error)
                        if error
                            .downcast_ref::<io::Error>()
                            .is_some_and(|error| error.kind() == io::ErrorKind::AlreadyExists)
                            || exists(&conflict)? => {}
                    Err(error) => return Err(error),
                }
            }
            let restored = completed.context("could not restore substituted local object")?;
            println!("{:>8} {}", "CONFLICT", local_relative(root, &restored)?);
            restored
        }
        Err(error) => return Err(error),
    };
    fsync_state_dir(restored.parent().context("invalid restored local parent")?)?;
    fsync_state_dir(state_dir)?;
    clear_intent(state_dir, &intent.id)
}

fn finish_intent(
    root: &Path,
    state_dir: &Path,
    intent: &mut Intent,
    hook: &mut impl FnMut(Phase, &Intent, &Path) -> Result<()>,
) -> Result<bool> {
    let staged = staged_path(state_dir, &intent.id);
    let metadata = match fs::symlink_metadata(&staged) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let Some(metadata) = metadata else {
        if intent.retained_file.is_some() {
            let (retained, identity) = retained_source(state_dir, intent)?;
            if intent.restore_required {
                restore_regular(root, state_dir, intent, &retained, &identity)?;
            }
            clear_intent(state_dir, &intent.id)?;
            return Ok(intent.restore_required);
        }
        if exists(&destination(root, &intent.relative)?)? {
            // The process stopped before its atomic staging rename.
            clear_intent(state_dir, &intent.id)?;
            return Ok(false);
        }
        bail!("local deletion lost both original and staged paths without retained proof");
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        intent.restore_required = true;
        save_intent(state_dir, intent)?;
        restore_unexpected_type(root, state_dir, intent, &staged)?;
        return Ok(true);
    }
    let (current, current_id) = snapshot(&staged)?;
    let differs_from_expected = !matches_expected(intent, &current, &current_id);
    intent.restore_required |= differs_from_expected;
    if intent.retained_file.is_some() {
        // Do not silently replace an invalid saved retention claim.
        retained_source(state_dir, intent)?;
    }
    if intent.retained_identity.as_ref() != Some(&current_id) {
        let retained = retained_history::retain(state_dir, &intent.relative, &staged)?;
        intent.retained_file = Some(retained);
        intent.retained_identity = Some(current_id.clone());
    }
    save_intent(state_dir, intent)?;
    hook(Phase::Retained, intent, &staged)?;
    let (_, retained_id) = retained_source(state_dir, intent)?;
    let (latest, latest_id) = snapshot(&staged)?;
    if latest_id != current_id || latest_id != retained_id {
        // The new staged inode is still named, and the prior inode is retained.
        return Err(changed_local());
    }
    if !matches_expected(intent, &latest, &latest_id) && !intent.restore_required {
        intent.restore_required = true;
        save_intent(state_dir, intent)?;
    }
    if intent.restore_required {
        restore_regular(root, state_dir, intent, &staged, &latest_id)?;
    }
    // This path is private and UUID-derived. Verify the preserved inode once
    // more; applications holding the old descriptor can keep writing to its
    // retained link after this staged name has been removed.
    if path_identity(&staged)? != retained_id {
        return Err(changed_local());
    }
    fs::remove_file(&staged)?;
    fsync_state_dir(state_dir)?;
    hook(Phase::StagedRemoved, intent, &staged)?;
    clear_intent(state_dir, &intent.id)?;
    Ok(intent.restore_required)
}

pub(super) fn delete(
    root: &Path,
    state_dir: &Path,
    server: &str,
    scope: &str,
    relative: &str,
    expected: &LocalFingerprint,
) -> Result<()> {
    delete_with_hook(root, state_dir, server, scope, relative, expected, |_, _, _| Ok(()))
}

fn delete_with_hook(
    root: &Path,
    state_dir: &Path,
    server: &str,
    scope: &str,
    relative: &str,
    expected: &LocalFingerprint,
    mut hook: impl FnMut(Phase, &Intent, &Path) -> Result<()>,
) -> Result<()> {
    let (root, state_dir) = bound_paths(root, state_dir)?;
    strict_path(relative)?;
    let pending = load_intents(&state_dir, server, scope)?;
    if pending.entries.len().saturating_add(pending.temporary) >= MAX_INTENTS {
        bail!("local deletion intent capacity exceeded; pending intents require recovery");
    }
    if pending.entries.iter().any(|intent| intent.relative == relative) {
        bail!("local deletion for this path already requires recovery");
    }
    let source = local_target(&root, relative)?;
    let (current, source_id) = snapshot(&source)?;
    if !same_content(expected, &current)
        || expected.device.is_some_and(|value| current.device != Some(value))
        || expected.inode.is_some_and(|value| current.inode != Some(value))
    {
        return Err(changed_local());
    }
    let mut intent = Intent {
        version: 1,
        id: Uuid::new_v4().simple().to_string(),
        server: server.into(),
        scope: scope.into(),
        relative: relative.into(),
        created: now_epoch(),
        expected: expected.clone(),
        source: source_id,
        restore_required: false,
        retained_file: None,
        retained_identity: None,
        restored_file: None,
    };
    validate_intent(&intent, &intent.id, server, scope)?;
    let staged = staged_path(&state_dir, &intent.id);
    if exists(&staged)? || exists(&journal_path(&state_dir, &intent.id))? {
        bail!("local deletion intent identifier collision");
    }
    save_intent(&state_dir, &intent)?;
    hook(Phase::Prepared, &intent, &staged)?;
    // The entry moved here may differ from the one observed before journaling.
    // Recovery inspects that actual entry before any deletion is completed.
    rename_noreplace(&source, &staged)?;
    fsync_state_dir(source.parent().context("invalid local deletion parent")?)?;
    fsync_state_dir(&state_dir)?;
    hook(Phase::Staged, &intent, &staged)?;
    if finish_intent(&root, &state_dir, &mut intent, &mut hook)? {
        return Err(changed_local());
    }
    Ok(())
}

pub(super) fn recover(root: &Path, state_dir: &Path, server: &str, scope: &str) -> Result<()> {
    let (root, state_dir) = bound_paths(root, state_dir)?;
    let pending = load_intents(&state_dir, server, scope)?;
    let mut restored = false;
    for mut intent in pending.entries {
        restored |= finish_intent(&root, &state_dir, &mut intent, &mut |_, _, _| Ok(()))?;
    }
    if restored {
        return Err(changed_local());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Seek;
    const SERVER: &str = "https://nas.example";
    const SCOPE: &str = "shared";

    struct Fixture {
        directory: tempfile::TempDir,
        state: PathBuf,
        source: PathBuf,
        expected: LocalFingerprint,
    }
    impl Fixture {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let state = ensure_state_dir(directory.path()).unwrap();
            let source = directory.path().join("a.txt");
            fs::write(&source, b"OLD!").unwrap();
            let expected = fingerprint(&source, None).unwrap();
            Self { directory, state, source, expected }
        }
        fn interrupt(&self, phase: Phase) {
            let error = delete_with_hook(
                self.directory.path(),
                &self.state,
                SERVER,
                SCOPE,
                "a.txt",
                &self.expected,
                |at, _, _| {
                    if at == phase {
                        bail!("simulated interruption");
                    }
                    Ok(())
                },
            )
            .unwrap_err();
            assert!(error.to_string().contains("simulated interruption"));
        }
        fn recover(&self) -> Result<()> {
            recover(self.directory.path(), &self.state, SERVER, SCOPE)
        }
        fn pending(&self) -> Vec<Intent> {
            load_intents(&self.state, SERVER, SCOPE).unwrap().entries
        }
        fn history(&self) -> Value {
            retained_history::status(&self.state).unwrap()
        }
    }

    #[test]
    fn deletion_keeps_writes_from_the_previous_open_descriptor() {
        let fixture = Fixture::new();
        let mut writer = File::options().write(true).open(&fixture.source).unwrap();
        delete(fixture.directory.path(), &fixture.state, SERVER, SCOPE, "a.txt", &fixture.expected).unwrap();
        assert!(!fixture.source.exists());
        writer.seek(io::SeekFrom::Start(0)).unwrap();
        writer.write_all(b"LATE").unwrap();
        writer.sync_all().unwrap();
        let history = fixture.history();
        assert_eq!(history["count"], 1);
        let path = history["entries"][0]["retained_file"].as_str().unwrap();
        assert_eq!(fs::read(fixture.state.join(path)).unwrap(), b"LATE");
        assert!(fixture.pending().is_empty());
    }

    #[test]
    fn every_durable_interruption_boundary_recovers_without_losing_the_inode() {
        for phase in [Phase::Prepared, Phase::Staged, Phase::Retained, Phase::StagedRemoved] {
            let fixture = Fixture::new();
            fixture.interrupt(phase);
            assert_eq!(fixture.pending().len(), 1);
            fixture.recover().unwrap();
            assert!(fixture.pending().is_empty());
            if phase == Phase::Prepared {
                assert_eq!(fs::read(&fixture.source).unwrap(), b"OLD!");
                assert_eq!(fixture.history()["count"], 0);
            } else {
                assert!(!fixture.source.exists());
                let history = fixture.history();
                assert_eq!(history["count"], 1);
                let path = history["entries"][0]["retained_file"].as_str().unwrap();
                assert_eq!(fs::read(fixture.state.join(path)).unwrap(), b"OLD!");
            }
        }
    }

    #[test]
    fn replacement_between_intent_and_rename_is_retained_and_restored() {
        let fixture = Fixture::new();
        let original = fixture.directory.path().join("original.txt");
        let error = delete_with_hook(
            fixture.directory.path(),
            &fixture.state,
            SERVER,
            SCOPE,
            "a.txt",
            &fixture.expected,
            |phase, _, _| {
                if phase == Phase::Prepared {
                    fs::rename(&fixture.source, &original)?;
                    fs::write(&fixture.source, b"EDIT")?;
                }
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(api_code(&error), Some("sync-local-file-changed"));
        assert_eq!(fs::read(&fixture.source).unwrap(), b"EDIT");
        assert_eq!(fs::read(&original).unwrap(), b"OLD!");
        assert_eq!(fixture.history()["count"], 1);
        assert!(fixture.pending().is_empty());
    }

    #[test]
    fn recovery_preserves_an_edit_as_conflict_when_a_new_destination_exists() {
        let fixture = Fixture::new();
        fixture.interrupt(Phase::Staged);
        let pending = fixture.pending();
        let staged = staged_path(&fixture.state, &pending[0].id);
        fs::write(&staged, b"EDIT").unwrap();
        fs::write(&fixture.source, b"NEW!").unwrap();
        let error = fixture.recover().unwrap_err();
        assert_eq!(api_code(&error), Some("sync-local-file-changed"));
        assert_eq!(fs::read(&fixture.source).unwrap(), b"NEW!");
        let conflicts = local_files(fixture.directory.path())
            .unwrap()
            .into_iter()
            .filter(|(name, _)| name.contains(".conflict-"))
            .collect::<Vec<_>>();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(fs::read(&conflicts[0].1).unwrap(), b"EDIT");
        assert!(!staged.exists());
        assert!(fixture.pending().is_empty());
    }

    #[test]
    fn wrong_scope_server_or_malformed_journal_cannot_move_staged_bytes() {
        let fixture = Fixture::new();
        fixture.interrupt(Phase::Staged);
        let pending = fixture.pending();
        let staged = staged_path(&fixture.state, &pending[0].id);
        assert!(recover(fixture.directory.path(), &fixture.state, SERVER, "team:other").is_err());
        assert!(recover(fixture.directory.path(), &fixture.state, "https://other.example", SCOPE).is_err());
        assert_eq!(fs::read(&staged).unwrap(), b"OLD!");
        let path = journal_path(&fixture.state, &pending[0].id);
        write_state(&path, b"{", MAX_INTENT_BYTES, ".delete-intent.").unwrap();
        assert!(fixture.recover().is_err());
        assert_eq!(fs::read(&staged).unwrap(), b"OLD!");
        assert!(!fixture.source.exists());
    }

    #[test]
    fn missing_staging_requires_valid_retained_proof_before_intent_cleanup() {
        let fixture = Fixture::new();
        fixture.interrupt(Phase::Prepared);
        fs::remove_file(&fixture.source).unwrap();
        assert!(fixture.recover().is_err());
        assert_eq!(fixture.pending().len(), 1);
        let fixture = Fixture::new();
        fixture.interrupt(Phase::StagedRemoved);
        let pending = fixture.pending();
        fs::remove_file(fixture.state.join(pending[0].retained_file.as_ref().unwrap())).unwrap();
        assert!(fixture.recover().is_err());
        assert_eq!(fixture.pending().len(), 1);
    }

    #[test]
    fn staging_rename_never_replaces_an_existing_destination() {
        let fixture = Fixture::new();
        let target = fixture.state.join("occupied");
        fs::write(&target, b"KEEP").unwrap();
        assert!(rename_noreplace(&fixture.source, &target).is_err());
        assert_eq!(fs::read(&fixture.source).unwrap(), b"OLD!");
        assert_eq!(fs::read(&target).unwrap(), b"KEEP");
    }

    #[cfg(unix)]
    #[test]
    fn a_substituted_symlink_is_restored_without_following_or_deleting_its_target() {
        use std::os::unix::fs::symlink;
        let fixture = Fixture::new();
        let target = fixture.directory.path().join("target.txt");
        let original = fixture.directory.path().join("original.txt");
        fs::write(&target, b"KEEP").unwrap();
        let error = delete_with_hook(
            fixture.directory.path(),
            &fixture.state,
            SERVER,
            SCOPE,
            "a.txt",
            &fixture.expected,
            |phase, _, _| {
                if phase == Phase::Prepared {
                    fs::rename(&fixture.source, &original)?;
                    symlink(&target, &fixture.source)?;
                }
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(api_code(&error), Some("sync-local-file-changed"));
        assert!(fs::symlink_metadata(&fixture.source).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(&target).unwrap(), b"KEEP");
        assert_eq!(fs::read(&original).unwrap(), b"OLD!");
        assert!(fixture.pending().is_empty());
    }
}
