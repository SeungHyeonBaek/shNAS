//! Retained local inodes are deliberately mutable: an application can still
//! hold an open descriptor after sync replaces or removes its original name.
//! Never prune these links automatically or advertise them as frozen snapshots.
use super::*;

const DIRECTORY: &str = "retained-local";
const MAX_ENTRIES: usize = 4096;
const MAX_RECORD_BYTES: u64 = 16 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Identity {
    device: u64,
    inode: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    id: String,
    original_path: String,
    retained_file: String,
    created: i64,
    observed_size: u64,
    observed_mtime_ns: i64,
    observed_ctime_ns: Option<i64>,
    source: Identity,
    mutable: bool,
    state: String,
}

#[cfg(unix)]
fn file_identity(_file: &File, metadata: &fs::Metadata) -> Result<Identity> {
    Ok(Identity { device: metadata.dev(), inode: metadata.ino() })
}

#[cfg(windows)]
fn file_identity(file: &File, _metadata: &fs::Metadata) -> Result<Identity> {
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct ByHandleFileInformation {
        attributes: u32,
        creation_time: FileTime,
        last_access_time: FileTime,
        last_write_time: FileTime,
        volume_serial_number: u32,
        file_size_high: u32,
        file_size_low: u32,
        number_of_links: u32,
        file_index_high: u32,
        file_index_low: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(handle: *mut std::ffi::c_void, information: *mut ByHandleFileInformation) -> i32;
    }
    let mut information = ByHandleFileInformation::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
        return Err(io::Error::last_os_error()).context("could not identify retained local file");
    }
    Ok(Identity {
        device: u64::from(information.volume_serial_number),
        inode: (u64::from(information.file_index_high) << 32) | u64::from(information.file_index_low),
    })
}

#[cfg(not(any(unix, windows)))]
fn file_identity(_file: &File, _metadata: &fs::Metadata) -> Result<Identity> {
    bail!("local inode retention is unsupported on this platform")
}

fn regular_file(metadata: &fs::Metadata) -> Result<()> {
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        bail!("invalid retained local file");
    }
    Ok(())
}

fn open_regular(path: &Path) -> Result<(File, fs::Metadata, Identity)> {
    let before = fs::symlink_metadata(path).context("retained local file is unavailable")?;
    regular_file(&before)?;
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Open reparse points themselves, then reject them as non-regular files.
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(path).context("could not open retained local file")?;
    let metadata = file.metadata()?;
    regular_file(&metadata)?;
    let identity = file_identity(&file, &metadata)?;
    #[cfg(unix)]
    if before.dev() != identity.device || before.ino() != identity.inode {
        bail!("retained local file identity changed");
    }
    Ok((file, metadata, identity))
}

fn same_path_identity(path: &Path, expected: &Identity) -> Result<()> {
    let (_, _, actual) = open_regular(path)?;
    if &actual != expected {
        bail!("retained local file identity changed");
    }
    Ok(())
}

fn original_path(relative: &str) -> Result<()> {
    if relative.is_empty()
        || relative.len() > 4096
        || relative.chars().any(char::is_control)
        || normalize_remote_path(relative)? != relative
        || client_state_path_collision(relative)
    {
        bail!("invalid retained local original path");
    }
    Ok(())
}

fn timestamp_ns(time: SystemTime) -> Result<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => Ok(i64::try_from(duration.as_nanos())?),
        Err(error) => {
            i64::try_from(error.duration().as_nanos())?.checked_neg().context("invalid retained local timestamp")
        }
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn history_directory(state_dir: &Path, create: bool) -> Result<Option<PathBuf>> {
    validate_state_dir(state_dir)?;
    let directory = state_dir.join(DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Ok(_) => validate_state_dir(&directory)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound && !create => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&directory) {
                Ok(()) => fsync_state_dir(state_dir)?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
            validate_state_dir(&directory)?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(Some(directory))
}

fn validate_record(record: &Record, id: &str) -> Result<()> {
    if record.version != 1
        || !valid_id(id)
        || record.id != id
        || record.retained_file != format!("{DIRECTORY}/{id}.data")
        || record.created < 0
        || !record.mutable
        || !matches!(record.state.as_str(), "prepared" | "retained")
    {
        bail!("invalid retained local journal");
    }
    original_path(&record.original_path)
}

struct Entry {
    record: Record,
    available: bool,
}

struct Inventory {
    entries: Vec<Entry>,
    temporary_records: usize,
}

fn inventory(directory: &Path) -> Result<Inventory> {
    validate_state_dir(directory)?;
    let mut journals = BTreeSet::new();
    let mut data = BTreeSet::new();
    let mut temporary_records = 0usize;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().context("invalid retained local entry name")?;
        if name == "run.lock" {
            state_path_meta(&entry.path(), 0)?.context("retained local lock disappeared")?;
            continue;
        }
        // Atomic journal replacement can leave an unpublished tempfile if the
        // process dies. It consumes capacity and is never deleted automatically.
        if name
            .strip_prefix(".retain.")
            .is_some_and(|suffix| suffix.len() == 6 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        {
            state_path_meta(&entry.path(), MAX_RECORD_BYTES)?
                .context("retained local temporary journal disappeared")?;
            temporary_records += 1;
        } else if let Some(id) = name.strip_suffix(".json").filter(|id| valid_id(id)) {
            journals.insert(id.to_owned());
        } else if let Some(id) = name.strip_suffix(".data").filter(|id| valid_id(id)) {
            data.insert(id.to_owned());
        } else {
            bail!("invalid retained local entry");
        }
        if journals.len().saturating_add(temporary_records) > MAX_ENTRIES || data.len() > MAX_ENTRIES {
            bail!("retained local history capacity exceeded");
        }
    }
    if data.iter().any(|id| !journals.contains(id)) {
        bail!("retained local file has no journal");
    }
    let mut entries = Vec::with_capacity(journals.len());
    for id in journals {
        let bytes = read_state(&directory.join(format!("{id}.json")), MAX_RECORD_BYTES)?
            .context("retained local journal disappeared")?;
        let record: Record = serde_json::from_slice(&bytes).context("invalid retained local journal")?;
        validate_record(&record, &id)?;
        let available = data.contains(&id);
        if available {
            // Data links intentionally share an inode with a still-open original;
            // do not impose the single-link rule used for JSON state files.
            same_path_identity(&directory.join(format!("{id}.data")), &record.source)?;
        } else if record.state == "retained" {
            bail!("retained local file is missing");
        }
        entries.push(Entry { record, available });
    }
    Ok(Inventory { entries, temporary_records })
}

fn save_record(directory: &Path, record: &Record) -> Result<()> {
    let mut bytes = serde_json::to_vec(record)?;
    bytes.push(b'\n');
    write_state(&directory.join(format!("{}.json", record.id)), &bytes, MAX_RECORD_BYTES, ".retain.")
}

/// Retain the actual source inode before its old name can be removed. The
/// returned path is relative to state_dir. No retention entry is auto-pruned.
pub(super) fn retain(state_dir: &Path, relative: &str, source: &Path) -> Result<String> {
    retain_with_hooks(state_dir, relative, source, || Ok(()), || Ok(()))
}

fn retain_with_hooks(
    state_dir: &Path,
    relative: &str,
    source: &Path,
    after_prepared: impl FnOnce() -> Result<()>,
    after_link: impl FnOnce() -> Result<()>,
) -> Result<String> {
    original_path(relative)?;
    let directory = history_directory(state_dir, true)?.context("retained local directory missing")?;
    let _lock = lock_sync_folder(&directory)?;
    let existing = inventory(&directory)?;
    if existing.entries.len().saturating_add(existing.temporary_records) >= MAX_ENTRIES {
        bail!("retained local history capacity exceeded; existing entries require explicit review");
    }
    let (file, metadata, identity) = open_regular(source)?;
    let id = Uuid::new_v4().simple().to_string();
    let mut record = Record {
        version: 1,
        id: id.clone(),
        original_path: relative.to_owned(),
        retained_file: format!("{DIRECTORY}/{id}.data"),
        created: now_epoch(),
        observed_size: metadata.len(),
        observed_mtime_ns: timestamp_ns(metadata.modified()?)?,
        observed_ctime_ns: None,
        source: identity,
        mutable: true,
        state: "prepared".into(),
    };
    #[cfg(unix)]
    {
        record.observed_ctime_ns = Some(
            metadata
                .ctime()
                .checked_mul(1_000_000_000)
                .and_then(|value| value.checked_add(metadata.ctime_nsec()))
                .context("invalid retained local ctime")?,
        );
    }
    let retained = directory.join(format!("{id}.data"));
    if fs::symlink_metadata(&retained).is_ok() || fs::symlink_metadata(directory.join(format!("{id}.json"))).is_ok() {
        bail!("retained local identifier collision");
    }
    // A valid prepared journal always reaches disk before its data link. A
    // crash before linking leaves an explicit unavailable entry, never a claim
    // that the original inode was retained successfully.
    save_record(&directory, &record)?;
    after_prepared()?;
    same_path_identity(source, &record.source)?;
    fs::hard_link(source, &retained).context("could not retain the local inode")?;
    after_link()?;
    same_path_identity(&retained, &record.source)?;
    same_path_identity(source, &record.source)?;
    if file_identity(&file, &file.metadata()?)? != record.source {
        bail!("retained local descriptor identity changed");
    }
    // Neither verification nor errors unlink, rename or change permissions on
    // the source. The caller owns replacement and content-consistency checks.
    file.sync_all()?;
    fsync_state_dir(&directory)?;
    record.state = "retained".into();
    save_record(&directory, &record)?;
    Ok(record.retained_file)
}

/// Inspect only journals and filesystem identity metadata, never file contents.
pub(super) fn status(state_dir: &Path) -> Result<Value> {
    let Some(directory) = history_directory(state_dir, false)? else {
        return Ok(json!({"v":1,"count":0,"maximum":MAX_ENTRIES,
            "temporary_records":0,"entries":[]}));
    };
    let Inventory { entries, temporary_records } = inventory(&directory)?;
    let count = entries.len();
    let entries = entries
        .into_iter()
        .map(|entry| {
            json!({
                "original_path":entry.record.original_path,
                "retained_file":entry.record.retained_file,
                "created":entry.record.created,
                "observed_size":entry.record.observed_size,
                "observed_mtime_ns":entry.record.observed_mtime_ns,
                "observed_ctime_ns":entry.record.observed_ctime_ns,
                "mutable":true,
                "state":entry.record.state,
                "available":entry.available,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({"v":1,"count":count,"maximum":MAX_ENTRIES,
        "temporary_records":temporary_records,"entries":entries}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Seek;

    #[test]
    fn retained_inode_keeps_writes_from_an_already_open_descriptor() {
        let root = tempfile::tempdir().unwrap();
        let state_dir = ensure_state_dir(root.path()).unwrap();
        let source = root.path().join("note.txt");
        fs::write(&source, b"OLD!").unwrap();
        // Existing hard links are legitimate inputs; their inode must survive.
        let alias = root.path().join("alias.txt");
        fs::hard_link(&source, &alias).unwrap();
        let mut writer = File::options().write(true).open(&source).unwrap();
        let retained = retain(&state_dir, "note.txt", &source).unwrap();
        fs::remove_file(&source).unwrap();
        fs::remove_file(&alias).unwrap();
        writer.seek(io::SeekFrom::Start(0)).unwrap();
        writer.write_all(b"LATE").unwrap();
        writer.sync_all().unwrap();
        assert_eq!(fs::read(state_dir.join(&retained)).unwrap(), b"LATE");
        let report = status(&state_dir).unwrap();
        assert_eq!(report["count"], 1);
        assert_eq!(report["entries"][0]["retained_file"], retained);
        assert_eq!(report["entries"][0]["original_path"], "note.txt");
        assert_eq!(report["entries"][0]["observed_size"], 4);
        assert_eq!(report["entries"][0]["mutable"], true);
        assert_eq!(report["entries"][0]["available"], true);
        assert_eq!(report["entries"][0]["state"], "retained");
        #[cfg(unix)]
        assert_eq!(fs::metadata(state_dir.join(DIRECTORY)).unwrap().mode() & 0o777, 0o700);
    }

    #[test]
    fn source_replacement_after_prepared_journal_never_claims_retention() {
        let root = tempfile::tempdir().unwrap();
        let state_dir = ensure_state_dir(root.path()).unwrap();
        let source = root.path().join("note.txt");
        let displaced = root.path().join("original.txt");
        fs::write(&source, b"ORIGINAL").unwrap();
        let error = retain_with_hooks(
            &state_dir,
            "note.txt",
            &source,
            || {
                fs::rename(&source, &displaced)?;
                fs::write(&source, b"REPLACEMENT")?;
                Ok(())
            },
            || Ok(()),
        )
        .unwrap_err();
        assert!(error.to_string().contains("identity changed"));
        assert_eq!(fs::read(&displaced).unwrap(), b"ORIGINAL");
        assert_eq!(fs::read(&source).unwrap(), b"REPLACEMENT");
        let report = status(&state_dir).unwrap();
        assert_eq!(report["count"], 1);
        assert_eq!(report["entries"][0]["available"], false);
        assert_eq!(report["entries"][0]["state"], "prepared");
    }

    #[test]
    fn retained_link_substitution_is_rejected_without_touching_source() {
        let root = tempfile::tempdir().unwrap();
        let state_dir = ensure_state_dir(root.path()).unwrap();
        let source = root.path().join("note.txt");
        fs::write(&source, b"ORIGINAL").unwrap();
        let error = retain_with_hooks(
            &state_dir,
            "note.txt",
            &source,
            || Ok(()),
            || {
                let directory = state_dir.join(DIRECTORY);
                let retained = fs::read_dir(&directory)?
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.path())
                    .find(|path| path.extension().and_then(|value| value.to_str()) == Some("data"))
                    .context("test retained path missing")?;
                fs::remove_file(&retained)?;
                fs::write(&retained, b"SUBSTITUTED")?;
                Ok(())
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("identity changed"));
        assert_eq!(fs::read(&source).unwrap(), b"ORIGINAL");
        assert!(status(&state_dir).is_err());
    }

    #[test]
    fn prepared_entries_consume_the_global_limit_without_pruning() {
        let root = tempfile::tempdir().unwrap();
        let state_dir = ensure_state_dir(root.path()).unwrap();
        let directory = history_directory(&state_dir, true).unwrap().unwrap();
        let source = root.path().join("note.txt");
        fs::write(&source, b"KEEP").unwrap();
        let (_, metadata, identity) = open_regular(&source).unwrap();
        for _ in 0..MAX_ENTRIES {
            let id = Uuid::new_v4().simple().to_string();
            let record = Record {
                version: 1,
                id: id.clone(),
                original_path: "note.txt".into(),
                retained_file: format!("{DIRECTORY}/{id}.data"),
                created: now_epoch(),
                observed_size: metadata.len(),
                observed_mtime_ns: timestamp_ns(metadata.modified().unwrap()).unwrap(),
                observed_ctime_ns: None,
                source: identity.clone(),
                mutable: true,
                state: "prepared".into(),
            };
            let path = directory.join(format!("{id}.json"));
            fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
            #[cfg(unix)]
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let error = retain(&state_dir, "note.txt", &source).unwrap_err();
        assert!(error.to_string().contains("capacity exceeded"));
        assert_eq!(fs::read(&source).unwrap(), b"KEEP");
        let report = status(&state_dir).unwrap();
        assert_eq!(report["count"], MAX_ENTRIES);
        assert!(report["entries"].as_array().unwrap().iter().all(|entry| entry["available"] == false));
    }

    #[cfg(unix)]
    #[test]
    fn history_rejects_symlinks_and_malformed_journals() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let state_dir = ensure_state_dir(root.path()).unwrap();
        let source = root.path().join("note.txt");
        let link = root.path().join("link.txt");
        fs::write(&source, b"KEEP").unwrap();
        symlink(&source, &link).unwrap();
        assert!(retain(&state_dir, "link.txt", &link).is_err());
        let directory = state_dir.join(DIRECTORY);
        let bad_record = directory.join(format!("{}.json", Uuid::new_v4().simple()));
        fs::write(&bad_record, b"{").unwrap();
        fs::set_permissions(&bad_record, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(status(&state_dir).is_err());
        assert!(retain(&state_dir, "note.txt", &source).is_err());
        assert_eq!(fs::read(&source).unwrap(), b"KEEP");
    }
}
