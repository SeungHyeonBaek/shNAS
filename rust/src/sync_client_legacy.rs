//! Retain precisely identified v1 download partials before the v2 local scan.
//! A legacy manifest identifies a name, never trusted content or a sync baseline.
use super::scoped_v2::{LocalFingerprint, fingerprint, local_target, strict_path};
use super::*;

const MAX_SCAN_ENTRIES: usize = 1_000_000;
const MAX_MANIFEST_ENTRIES: usize = 200_000;
const MAX_PARTIALS: usize = 4096;
const MARKER_NAME: &str = "legacy-migration-v2.json";
const MAX_MARKER_BYTES: u64 = 16 * 1024;

#[derive(Debug)]
struct Candidate {
    relative: String,
    current: LocalFingerprint,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MigrationMarker {
    version: u8,
    generation: String,
    server: String,
    scope: String,
    remote_root: String,
    pair_id: Option<String>,
    retained_count: usize,
}

fn valid_generation(generation: &str) -> bool {
    generation.len() == 32
        && generation.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        && Uuid::parse_str(generation).is_ok_and(|generation| generation.get_version_num() == 4)
}

fn partial_name(name: &str) -> Option<(&str, &str, i64)> {
    let name = name.strip_prefix('.')?.strip_suffix(".part")?;
    let (original, suffix) = name.rsplit_once(".shnas-download-")?;
    let (file_id, revision) = suffix.rsplit_once('-')?;
    if original.is_empty()
        || original == "."
        || original == ".."
        || file_id.is_empty()
        || file_id.len() > 64
        || !file_id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        || revision.is_empty()
        || revision.len() > 19
        || revision.starts_with('0')
        || !revision.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let revision = revision.parse::<i64>().ok().filter(|revision| *revision > 0)?;
    Some((original, file_id, revision))
}

fn relative_path(root: &Path, path: &Path) -> Result<String> {
    let relative = path.strip_prefix(root).context("legacy partial escaped the sync folder")?;
    let mut parts = Vec::new();
    for part in relative.components() {
        let std::path::Component::Normal(part) = part else {
            bail!("invalid legacy partial path");
        };
        parts.push(part.to_str().context("legacy partial path is not valid UTF-8")?);
    }
    strict_path(&parts.join("/"))
}

fn validate_context(
    root: &Path,
    state_dir: &Path,
    server: &str,
    scope: &str,
    remote_root: &str,
) -> Result<(PathBuf, PathBuf, Option<String>)> {
    let root = root.canonicalize().context("local sync folder is unavailable")?;
    if !root.is_dir() {
        bail!("local sync folder is not a directory");
    }
    validate_state_dir(state_dir)?;
    let state_dir = state_dir.canonicalize()?;
    if state_dir != root.join(STATE_DIR_NAME)
        || pair_server(server)? != server
        || normalize_remote_path(remote_root)? != remote_root
    {
        bail!("legacy migration folder identity mismatch");
    }
    if !remote_root.is_empty() {
        strict_path(remote_root)?;
    }
    let pair_id = if let Some(bytes) = read_state(&state_dir.join(IDENTITY_NAME), MAX_IDENTITY_BYTES)? {
        let identity: PairIdentity =
            serde_json::from_slice(&bytes).context("invalid legacy migration folder identity")?;
        if identity.kind != IDENTITY_KIND
            || !matches!(identity.version, 1 | 2)
            || identity.server != server
            || identity.scope != scope
            || identity.remote_root != remote_root
            || Uuid::parse_str(&identity.pair_id).is_err()
        {
            bail!("legacy migration folder identity mismatch");
        }
        Some(identity.pair_id)
    } else {
        None
    };
    Ok((root, state_dir, pair_id))
}

fn validate_legacy_cursor(state_dir: &Path, server: &str, scope: &str, remote_root: &str) -> Result<()> {
    if let Some(bytes) = read_state(&state_dir.join(CURSOR_NAME), MAX_CURSOR_BYTES)? {
        let cursor: Value = serde_json::from_slice(&bytes).context("invalid legacy migration cursor")?;
        if cursor["version"].as_i64() != Some(CURSOR_VERSION)
            || cursor["server"].as_str() != Some(server)
            || cursor["scope"].as_str() != Some(scope)
            || cursor["remote_root"].as_str() != Some(remote_root)
            || cursor["cursor"].as_i64().is_none_or(|cursor| cursor < 0)
        {
            bail!("legacy migration cursor identity mismatch");
        }
    }
    Ok(())
}

fn completed(state_dir: &Path, server: &str, scope: &str, remote_root: &str, pair_id: Option<&str>) -> Result<bool> {
    let Some(bytes) = read_state(&state_dir.join(MARKER_NAME), MAX_MARKER_BYTES)? else {
        return Ok(false);
    };
    let marker: MigrationMarker =
        serde_json::from_slice(&bytes).context("invalid legacy migration completion marker")?;
    if marker.version != 2
        || !valid_generation(&marker.generation)
        || marker.server != server
        || marker.scope != scope
        || marker.remote_root != remote_root
        || marker.pair_id.as_deref() != pair_id
        || marker.retained_count > MAX_PARTIALS
    {
        bail!("legacy migration completion marker identity or generation mismatch");
    }
    Ok(true)
}

fn plan(root: &Path, state_dir: &Path, scan_limit: usize, partial_limit: usize) -> Result<Vec<Candidate>> {
    let manifest = load_manifest(&state_dir.join(MANIFEST_NAME))?;
    if manifest.len() > MAX_MANIFEST_ENTRIES {
        bail!("legacy migration manifest capacity exceeded");
    }
    // Reject malformed paths throughout the manifest before acting on any name.
    for (path, record) in &manifest {
        strict_path(path).context("invalid path in the legacy migration manifest")?;
        if record.remote_file_id.as_deref().is_some_and(|id| {
            id.is_empty()
                || id.len() > 64
                || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        }) || record.remote_revision.is_some_and(|revision| revision < 1)
        {
            bail!("invalid file identity in the legacy migration manifest");
        }
    }
    let mut candidates = Vec::new();
    let mut inspected = 0usize;
    for entry in WalkDir::new(root)
        .follow_links(false)
        .max_open(16)
        .into_iter()
        .filter_entry(|entry| !(entry.depth() == 1 && entry.file_name() == STATE_DIR_NAME))
    {
        let entry = entry.context("could not inspect legacy download partials")?;
        if entry.depth() == 0 {
            continue;
        }
        inspected = inspected.checked_add(1).context("legacy migration scan overflow")?;
        if inspected > scan_limit {
            bail!("legacy migration scan capacity exceeded; files were retained");
        }
        let name = entry.file_name().to_str().context("legacy migration filename is not valid UTF-8")?;
        let Some((original, file_id, _revision)) = partial_name(name) else {
            continue;
        };
        let relative = relative_path(root, entry.path())?;
        let original = entry.path().with_file_name(original);
        let original = relative_path(root, &original)?;
        // A download may have reached R2 while the last v1 baseline still names
        // R1. Only the original parent/basename and raw ID identify this partial;
        // its canonical positive revision never establishes trusted contents.
        let matched = manifest.get(&original).is_some_and(|record| record.remote_file_id.as_deref() == Some(file_id));
        if !matched {
            bail!(
                "unrecognized legacy shNAS download partial: {relative}; retain this file and move it outside the sync folder or restore its matching v1 manifest before retrying"
            );
        }
        if !entry.file_type().is_file() || entry.file_type().is_symlink() {
            bail!("legacy download partial is not a regular file: {relative}");
        }
        if candidates.len() >= partial_limit {
            bail!("legacy download partial capacity exceeded; files were retained");
        }
        // Inspect the current inode, without following a leaf or ancestor symlink.
        // Never compare the bytes/length/mtime to the legacy manifest's values.
        let source = local_target(root, &relative)?;
        let current = fingerprint(&source, None)?;
        candidates.push(Candidate { relative, current });
    }
    candidates.sort_by(|left, right| left.relative.cmp(&right.relative));
    if !candidates.is_empty() {
        let history = retained_history::status(state_dir)?;
        let used = history["count"]
            .as_u64()
            .context("invalid retained local history count")?
            .checked_add(history["temporary_records"].as_u64().context("invalid retained local temporary count")?)
            .context("retained local capacity overflow")?;
        let maximum = history["maximum"].as_u64().context("invalid retained local history maximum")?;
        if used.checked_add(candidates.len() as u64).is_none_or(|needed| needed > maximum) {
            bail!("legacy partial retention capacity exceeded; existing history and partials require review");
        }
    }
    Ok(candidates)
}

/// The caller holds the folder lock, validates the authenticated account binding,
/// and recovers local deletion intents before this call. Run before scanning user
/// files or deriving absence-based deletes. Existing v1 metadata remains intact.
pub(super) fn migrate(root: &Path, state_dir: &Path, server: &str, scope: &str, remote_root: &str) -> Result<()> {
    if scope != "home" {
        return Ok(());
    }
    let (root, state_dir, pair_id) = validate_context(root, state_dir, server, scope, remote_root)?;
    if completed(&state_dir, server, scope, remote_root, pair_id.as_deref())? {
        return Ok(());
    }
    validate_legacy_cursor(&state_dir, server, scope, remote_root)?;
    let candidates = plan(&root, &state_dir, MAX_SCAN_ENTRIES, MAX_PARTIALS)?;
    let retained_count = candidates.len();
    // The complete batch has been checked. Deletion's durable staging/retention
    // protocol rechecks the actual moved inode and restores any replacement.
    for candidate in candidates {
        local_deletion::delete(&root, &state_dir, server, scope, &candidate.relative, &candidate.current)?;
        println!("{:>8} {} (legacy download partial)", "RETAIN", candidate.relative);
    }
    // Commit only after every candidate's own durable retention has completed.
    // If interrupted earlier, recovery finishes intents and a new scan handles
    // the remaining names. The marker avoids another whole-tree walk per pass.
    let marker = MigrationMarker {
        version: 2,
        generation: Uuid::new_v4().simple().to_string(),
        server: server.into(),
        scope: scope.into(),
        remote_root: remote_root.into(),
        pair_id,
        retained_count,
    };
    let mut bytes = serde_json::to_vec(&marker)?;
    bytes.push(b'\n');
    write_state(&state_dir.join(MARKER_NAME), &bytes, MAX_MARKER_BYTES, ".legacy-migration.")?;
    Ok(())
}

/// Inspect the same bounded migration plan for --dry-run, without moving files
/// or writing the completion marker. The caller excludes these temporary paths
/// from ordinary upload previews and reports their planned retention instead.
pub(super) fn preflight(
    root: &Path,
    state_dir: &Path,
    server: &str,
    scope: &str,
    remote_root: &str,
) -> Result<Vec<String>> {
    if scope != "home" {
        return Ok(Vec::new());
    }
    let (root, state_dir, pair_id) = validate_context(root, state_dir, server, scope, remote_root)?;
    if completed(&state_dir, server, scope, remote_root, pair_id.as_deref())? {
        return Ok(Vec::new());
    }
    validate_legacy_cursor(&state_dir, server, scope, remote_root)?;
    Ok(plan(&root, &state_dir, MAX_SCAN_ENTRIES, MAX_PARTIALS)?
        .into_iter()
        .map(|candidate| candidate.relative)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Seek;
    const SERVER: &str = "https://nas.example";

    struct Fixture {
        directory: tempfile::TempDir,
        state: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let state = ensure_state_dir(directory.path()).unwrap();
            Self { directory, state }
        }
        fn manifest(&self, entries: &[(&str, &str, i64)]) {
            let files = entries
                .iter()
                .map(|(path, id, revision)| {
                    (
                        (*path).to_owned(),
                        FileRecord {
                            remote_file_id: Some((*id).to_owned()),
                            remote_revision: Some(*revision),
                            remote_size: Some(999),
                            ..Default::default()
                        },
                    )
                })
                .collect::<BTreeMap<_, _>>();
            save_manifest(&self.state.join(MANIFEST_NAME), &files).unwrap();
        }
        fn write(&self, relative: &str, body: &[u8]) -> PathBuf {
            let path = self.directory.path().join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, body).unwrap();
            path
        }
        fn migrate(&self) -> Result<()> {
            migrate(self.directory.path(), &self.state, SERVER, "home", "")
        }
        fn retained(&self) -> Value {
            retained_history::status(&self.state).unwrap()
        }
    }

    #[test]
    fn exact_legacy_partial_retains_late_writes_and_leaves_ordinary_parts() {
        let fixture = Fixture::new();
        fixture.manifest(&[("folder/report.txt", "raw-id_with-dash", 7)]);
        let relative = "folder/.report.txt.shnas-download-raw-id_with-dash-7.part";
        let partial = fixture.write(relative, b"PART");
        let mut writer = File::options().write(true).open(&partial).unwrap();
        let ordinary = fixture.write("folder/user.part", b"USER");
        let destination = fixture.write("folder/report.txt", b"ORIGINAL");
        let old_manifest = fs::read(fixture.state.join(MANIFEST_NAME)).unwrap();
        fixture.migrate().unwrap();
        assert!(!partial.exists());
        writer.seek(io::SeekFrom::Start(0)).unwrap();
        writer.write_all(b"LATE").unwrap();
        writer.sync_all().unwrap();
        let history = fixture.retained();
        assert_eq!(history["count"], 1);
        assert_eq!(history["entries"][0]["original_path"], relative);
        assert_eq!(history["entries"][0]["mutable"], true);
        let retained = history["entries"][0]["retained_file"].as_str().unwrap();
        assert_eq!(fs::read(fixture.state.join(retained)).unwrap(), b"LATE");
        assert_eq!(fs::read(ordinary).unwrap(), b"USER");
        assert_eq!(fs::read(destination).unwrap(), b"ORIGINAL");
        assert_eq!(fs::read(fixture.state.join(MANIFEST_NAME)).unwrap(), old_manifest);
        fixture.migrate().unwrap();
        assert_eq!(fixture.retained()["count"], 1);
    }

    #[test]
    fn orphan_partial_without_manifest_is_preserved() {
        let fixture = Fixture::new();
        let path = fixture.write(".a.shnas-download-file_id-1.part", b"ONLY COPY");
        assert!(fixture.migrate().unwrap_err().to_string().contains("unrecognized legacy"));
        assert_eq!(fs::read(path).unwrap(), b"ONLY COPY");
        assert_eq!(fixture.retained()["count"], 0);
        assert!(!fixture.state.join(MARKER_NAME).exists());
    }
    #[test]
    fn dry_run_preflight_returns_only_known_partials_without_moving_or_completing_them() {
        let fixture = Fixture::new();
        fixture.manifest(&[("a", "id", 1)]);
        let known = fixture.write(".a.shnas-download-id-2.part", b"PART");
        let ordinary = fixture.write("user.part", b"USER");
        let planned = preflight(fixture.directory.path(), &fixture.state, SERVER, "home", "").unwrap();
        assert_eq!(planned, vec![".a.shnas-download-id-2.part"]);
        assert_eq!(fs::read(known).unwrap(), b"PART");
        assert_eq!(fs::read(ordinary).unwrap(), b"USER");
        assert!(!fixture.state.join(MARKER_NAME).exists());
        assert_eq!(fixture.retained()["count"], 0);
    }

    #[test]
    fn unknown_parent_id_or_name_blocks_the_entire_candidate_batch() {
        for unknown in
            ["other/.a.shnas-download-id-1.part", ".a.shnas-download-other-1.part", ".other.shnas-download-id-1.part"]
        {
            let fixture = Fixture::new();
            fixture.manifest(&[("a", "id", 1)]);
            let known = fixture.write(".a.shnas-download-id-1.part", b"KNOWN");
            let unknown = fixture.write(unknown, b"UNKNOWN");
            assert!(fixture.migrate().unwrap_err().to_string().contains("unrecognized legacy"));
            assert_eq!(fs::read(known).unwrap(), b"KNOWN");
            assert_eq!(fs::read(unknown).unwrap(), b"UNKNOWN");
            assert_eq!(fixture.retained()["count"], 0);
            assert!(!fixture.state.join(MARKER_NAME).exists());
        }
    }

    #[test]
    fn newer_partial_revision_is_retained_without_trusting_legacy_contents() {
        let fixture = Fixture::new();
        fixture.manifest(&[("a", "id", 1)]);
        let partial = fixture.write(".a.shnas-download-id-2.part", b"UNKNOWN PREFIX");
        fixture.migrate().unwrap();
        assert!(!partial.exists());
        let history = fixture.retained();
        assert_eq!(history["count"], 1);
        let retained = history["entries"][0]["retained_file"].as_str().unwrap();
        assert_eq!(fs::read(fixture.state.join(retained)).unwrap(), b"UNKNOWN PREFIX");
        assert!(!fixture.directory.path().join("a").exists());
        for name in [
            ".a.shnas-download-id-0.part",
            ".a.shnas-download-id-01.part",
            ".a.shnas-download-id-9223372036854775808.part",
            "ordinary.part",
        ] {
            assert!(partial_name(name).is_none());
        }
    }

    #[test]
    fn completed_migration_uses_a_durable_bound_marker_without_another_scan() {
        let fixture = Fixture::new();
        fixture.manifest(&[("a", "id", 1)]);
        fixture.write(".a.shnas-download-id-2.part", b"PREFIX");
        fixture.migrate().unwrap();
        let marker_path = fixture.state.join(MARKER_NAME);
        let original = fs::read(&marker_path).unwrap();
        let marker: MigrationMarker = serde_json::from_slice(&original).unwrap();
        assert!(valid_generation(&marker.generation));
        assert_eq!(marker.retained_count, 1);
        #[cfg(unix)]
        assert_eq!(fs::metadata(&marker_path).unwrap().mode() & 0o777, 0o600);
        // A valid committed marker does not re-read the legacy manifest or walk
        // its paths. Legacy bytes are retained independently of the v2 state.
        fixture.manifest(&[("../would-fail-a-new-scan", "id", 1)]);
        fixture.migrate().unwrap();
        assert_eq!(fs::read(marker_path).unwrap(), original);
        assert_eq!(fixture.retained()["count"], 1);
    }

    #[test]
    fn wrong_marker_scope_generation_or_format_fails_without_touching_files() {
        let fixture = Fixture::new();
        fixture.manifest(&[("a", "id", 1)]);
        fixture.migrate().unwrap();
        let path = fixture.state.join(MARKER_NAME);
        let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let partial = fixture.write(".a.shnas-download-id-2.part", b"KEEP");
        for (key, value) in [
            ("version", json!(1)),
            ("generation", json!("")),
            ("generation", json!("0".repeat(32))),
            ("server", json!("https://other.example")),
            ("scope", json!("shared")),
            ("remote_root", json!("another-prefix")),
            ("pair_id", json!(Uuid::new_v4().to_string())),
            ("retained_count", json!(4097)),
            ("unexpected", json!(true)),
        ] {
            let mut invalid = original.clone();
            invalid[key] = value;
            write_state(&path, &serde_json::to_vec(&invalid).unwrap(), MAX_MARKER_BYTES, ".test-marker.").unwrap();
            assert!(fixture.migrate().unwrap_err().to_string().contains("legacy migration"));
            assert_eq!(fs::read(&partial).unwrap(), b"KEEP");
            assert_eq!(fixture.retained()["count"], 0);
        }
        write_state(&path, b"not JSON", MAX_MARKER_BYTES, ".test-marker.").unwrap();
        assert!(fixture.migrate().unwrap_err().to_string().contains("completion marker"));
        assert_eq!(fs::read(partial).unwrap(), b"KEEP");
    }

    #[test]
    fn malformed_manifest_and_wrong_pair_context_never_move_a_partial() {
        let fixture = Fixture::new();
        fixture.manifest(&[("../escape", "id", 1)]);
        let partial = fixture.write(".a.shnas-download-id-1.part", b"KEEP");
        assert!(fixture.migrate().unwrap_err().to_string().contains("invalid path"));
        fixture.manifest(&[("a", "id", 1)]);
        save_cursor(&fixture.state.join(CURSOR_NAME), "https://other.example", "home", "", 3).unwrap();
        assert!(fixture.migrate().unwrap_err().to_string().contains("identity mismatch"));
        assert_eq!(fs::read(&partial).unwrap(), b"KEEP");
        save_cursor(&fixture.state.join(CURSOR_NAME), SERVER, "home", "another-prefix", 3).unwrap();
        assert!(fixture.migrate().unwrap_err().to_string().contains("identity mismatch"));
        assert_eq!(fs::read(partial).unwrap(), b"KEEP");
        assert_eq!(fixture.retained()["count"], 0);
    }

    #[test]
    fn scan_and_candidate_limits_are_checked_before_migration() {
        let fixture = Fixture::new();
        fixture.manifest(&[("a", "id", 1), ("b", "id_b", 1)]);
        let a = fixture.write(".a.shnas-download-id-1.part", b"A");
        let b = fixture.write(".b.shnas-download-id_b-1.part", b"B");
        assert!(
            plan(fixture.directory.path(), &fixture.state, 1, 2).unwrap_err().to_string().contains("scan capacity")
        );
        assert!(
            plan(fixture.directory.path(), &fixture.state, 10, 1).unwrap_err().to_string().contains("partial capacity")
        );
        assert_eq!(fs::read(a).unwrap(), b"A");
        assert_eq!(fs::read(b).unwrap(), b"B");
        assert_eq!(fixture.retained()["count"], 0);
    }

    #[cfg(unix)]
    #[test]
    fn substituted_symlink_is_rejected_without_following_its_target() {
        let fixture = Fixture::new();
        fixture.manifest(&[("a", "id", 1)]);
        let target = fixture.write("target", b"KEEP");
        let link = fixture.directory.path().join(".a.shnas-download-id-1.part");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(fixture.migrate().unwrap_err().to_string().contains("not a regular file"));
        assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(target).unwrap(), b"KEEP");
        assert_eq!(fixture.retained()["count"], 0);
    }
}
