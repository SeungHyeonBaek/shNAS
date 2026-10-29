//! Closed native operations. Only `api` calls this after checking the current
//! authorization receipt, root policy, mapping generation and mount identity.
use super::*;
use std::time::Instant;

pub(super) struct Deadline<'a> {
    end: Instant,
    authorize: &'a dyn Fn() -> Result<()>,
}
impl<'a> Deadline<'a> {
    pub(super) fn new(seconds: u64, authorize: &'a dyn Fn() -> Result<()>) -> Self {
        Self {
            end: Instant::now() + Duration::from_secs(seconds),
            authorize,
        }
    }
    fn remaining(&self) -> Result<Duration> {
        let duration = self.end.saturating_duration_since(Instant::now());
        if duration.is_zero() {
            bail!("storage-deadline-exceeded");
        }
        Ok(duration)
    }
    fn before_launch(&self) -> Result<Duration> {
        (self.authorize)()?;
        self.remaining()
    }
}
fn checked_text(
    binding: &PolicyBinding,
    identity: &TargetIdentity,
    deadline: &Deadline,
    program: &str,
    args: Vec<String>,
) -> Result<String> {
    revalidate(binding, Some(identity))?;
    run_text(program, &args, deadline.before_launch()?)
}
fn path_text(path: &Path) -> Result<String> {
    Ok(path.to_str().context("storage-path-invalid")?.to_owned())
}
fn filesystem_uuid(path: &Path) -> Result<String> {
    let mount = mount_for(
        path,
        &bounded_text(Path::new("/proc/self/mountinfo"), PROBE_MAX)?,
    )?;
    btrfs_filesystem_uuid(path, &mount)
}
fn btrfs_private_target(
    binding: &PolicyBinding,
    identity: &TargetIdentity,
    kind: &str,
    id: &str,
) -> Result<PathBuf> {
    private_id(id)?;
    let parent = storage_directory(binding, kind)?;
    if super::super::filesystem_type(&parent)? != "btrfs"
        || filesystem_uuid(&parent)? != identity.filesystem_id
    {
        bail!("storage-private-filesystem-mismatch");
    }
    let target = parent.join(snapshot_name(id)?);
    if fs::symlink_metadata(&target).is_ok() {
        bail!("storage-new-target-exists");
    }
    Ok(target)
}
fn recovery_parent(binding: &PolicyBinding) -> Result<String> {
    let dataset = binding
        .recovery_dataset
        .as_ref()
        .context("storage-recovery-not-configured")?;
    let properties = zfs_properties(dataset, "guid,type")?;
    if properties["type"] != "filesystem"
        || binding.recovery_native_id.as_deref() != Some(properties["guid"].as_str())
    {
        bail!("storage-recovery-identity-changed");
    }
    Ok(dataset.clone())
}
fn zfs_new_target(binding: &PolicyBinding, id: &str) -> Result<(String, PathBuf)> {
    let parent = recovery_parent(binding)?;
    let name = snapshot_name(id)?;
    let listing = probe("zfs", &["list", "-H", "-o", "name", "-r", &parent])?;
    let target = format!("{parent}/{name}");
    if listing.lines().any(|line| line == target) {
        bail!("storage-new-target-exists");
    }
    let directory = storage_directory(binding, "clones")?.join(&name);
    if fs::symlink_metadata(&directory).is_ok() {
        bail!("storage-new-target-exists");
    }
    Ok((target, directory))
}
fn ensure_scope_is_single_filesystem(binding: &PolicyBinding) -> Result<()> {
    let mounts = bounded_text(Path::new("/proc/self/mountinfo"), PROBE_MAX)?;
    for line in mounts.lines() {
        let Some((fields, _)) = line.split_once(" - ") else {
            bail!("storage-mountinfo-invalid");
        };
        let fields = fields.split_whitespace().collect::<Vec<_>>();
        if fields.len() < 5 {
            bail!("storage-mountinfo-invalid");
        }
        let path = PathBuf::from(unescape_mount(fields[4])?);
        if path != binding.path && path.starts_with(&binding.path) {
            bail!("storage-nested-mount-not-covered");
        }
    }
    match binding.backend {
        BackendKind::Zfs => {
            let dataset = binding
                .dataset
                .as_deref()
                .context("storage-dataset-missing")?;
            let listing = probe("zfs", &["list", "-H", "-o", "name", "-r", dataset])?;
            if listing.lines().collect::<Vec<_>>() != [dataset] {
                bail!("storage-child-dataset-not-covered");
            }
        }
        BackendKind::Btrfs => {
            let nested = probe(
                "btrfs",
                &[
                    "subvolume",
                    "list",
                    "-o",
                    binding.path.to_str().context("storage-path-invalid")?,
                ],
            )?;
            if !nested.trim().is_empty() {
                bail!("storage-nested-subvolume-not-covered");
            }
        }
        _ => bail!("storage-native-backend-unsupported"),
    }
    Ok(())
}
fn snapshot(
    config: &Config,
    prepared: &Prepared,
    binding: &PolicyBinding,
    deadline: &Deadline,
) -> Result<Value> {
    ensure_scope_is_single_filesystem(binding)?;
    let reference = match binding.backend {
        BackendKind::Zfs => snapshot_ref(binding, &prepared.resource_id)?,
        BackendKind::Btrfs => path_text(&btrfs_private_target(
            binding,
            &prepared.identity,
            "snapshots",
            &prepared.resource_id,
        )?)?,
        _ => bail!("storage-native-backend-unsupported"),
    };
    let connection = db::open(&config.db)?;
    connection.execute("UPDATE native_snapshot_records SET state='creating',updated=? WHERE id=? AND state='queued'",params![auth::now(),prepared.resource_id])?;
    drop(connection);
    let args = match binding.backend {
        BackendKind::Zfs => vec!["snapshot".into(), reference.clone()],
        BackendKind::Btrfs => vec![
            "subvolume".into(),
            "snapshot".into(),
            "-r".into(),
            path_text(&binding.path)?,
            reference,
        ],
        _ => unreachable!(),
    };
    checked_text(
        binding,
        &prepared.identity,
        deadline,
        if binding.backend == BackendKind::Zfs {
            "zfs"
        } else {
            "btrfs"
        },
        args,
    )?;
    ensure_scope_is_single_filesystem(binding)?;
    let mut properties = native_snapshot_properties(binding, &prepared.resource_id)?;
    properties["snapshot_id"] = json!(prepared.resource_id);
    properties["db_barrier"] = json!("not-captured");
    properties["nested_filesystems"] = json!("rejected-at-pre-and-post-check");
    properties["independent_backup"] = json!(false);
    Ok(properties)
}
fn owned_snapshot(
    config: &Config,
    prepared: &Prepared,
    binding: &PolicyBinding,
    id: &str,
) -> Result<Value> {
    private_id(id)?;
    let connection = db::open_readonly(&config.db)?;
    let valid:bool=connection.query_row("SELECT EXISTS(SELECT 1 FROM native_snapshot_records WHERE id=? AND namespace=? AND owner_id=? AND generation=? AND policy_sha256=? AND source_identity=? AND state='ready')",params![id,prepared.namespace,prepared.user_id,binding.generation,prepared.policy_sha256,serde_json::to_string(&prepared.identity)?],|row|row.get(0))?;
    if !valid {
        bail!("storage-snapshot-not-found");
    }
    drop(connection);
    native_snapshot_properties(binding, id)
}
fn clone_snapshot(
    config: &Config,
    prepared: &Prepared,
    binding: &PolicyBinding,
    deadline: &Deadline,
) -> Result<Value> {
    let source_id = prepared
        .request
        .snapshot_id
        .as_deref()
        .context("storage-snapshot-required")?;
    let source = owned_snapshot(config, prepared, binding, source_id)?;
    let reference = source["native_ref"]
        .as_str()
        .context("storage-snapshot-observation-invalid")?;
    match binding.backend {
        BackendKind::Zfs => {
            let (target, directory) = zfs_new_target(binding, &prepared.resource_id)?;
            let args = vec![
                "clone".into(),
                "-o".into(),
                "canmount=noauto".into(),
                "-o".into(),
                format!("mountpoint={}", path_text(&directory)?),
                "-o".into(),
                "readonly=on".into(),
                "-o".into(),
                "sharenfs=off".into(),
                "-o".into(),
                "sharesmb=off".into(),
                "-o".into(),
                "devices=off".into(),
                "-o".into(),
                "setuid=off".into(),
                "-o".into(),
                "exec=off".into(),
                reference.into(),
                target.clone(),
            ];
            checked_text(binding, &prepared.identity, deadline, "zfs", args)?;
            let properties =
                zfs_properties(&target, "guid,type,origin,mountpoint,readonly,mounted")?;
            if properties["type"] != "filesystem"
                || properties["origin"] != reference
                || properties["readonly"] != "on"
                || properties["mounted"] != "no"
                || Path::new(&properties["mountpoint"]) != directory
            {
                bail!("storage-clone-postcondition-failed");
            }
            Ok(
                json!({"resource_id":prepared.resource_id,"target":target,"native_id":properties["guid"],"mountpoint":directory,"mounted":false,"readonly":true,"restore_mode":"new-private-clone","live_replaced":false,"application_recovery_point":false}),
            )
        }
        BackendKind::Btrfs => {
            let target =
                btrfs_private_target(binding, &prepared.identity, "clones", &prepared.resource_id)?;
            checked_text(
                binding,
                &prepared.identity,
                deadline,
                "btrfs",
                vec![
                    "subvolume".into(),
                    "snapshot".into(),
                    "-r".into(),
                    reference.into(),
                    path_text(&target)?,
                ],
            )?;
            let properties = btrfs_show(&target)?;
            if properties.get("Parent UUID").map(String::as_str) != source["native_id"].as_str()
                || properties
                    .get("Flags")
                    .is_none_or(|flags| !flags.split_whitespace().any(|flag| flag == "readonly"))
            {
                bail!("storage-clone-postcondition-failed");
            }
            Ok(
                json!({"resource_id":prepared.resource_id,"target":target,"native_id":properties["UUID"],"readonly":true,"restore_mode":"new-private-clone","live_replaced":false,"application_recovery_point":false}),
            )
        }
        _ => bail!("storage-native-backend-unsupported"),
    }
}
fn qgroup_limit(binding: &PolicyBinding) -> Result<Option<u64>> {
    let output = render_process::run_blocking(
        command(
            "btrfs",
            &[
                "qgroup".into(),
                "show".into(),
                "--raw".into(),
                "-r".into(),
                "-e".into(),
                "--sync".into(),
                path_text(&binding.path)?,
            ],
        )?,
        Duration::from_secs(10),
        PROBE_MAX,
    )?;
    // Inconsistent qgroup accounting is reported on stderr and cannot enforce
    // the limit. Do not equate a listed numeric property with active quota.
    if !output.status.success() || !output.stderr.is_empty() {
        bail!("storage-quota-accounting-unverified");
    }
    let output = String::from_utf8(output.stdout).context("storage-quota-output-invalid")?;
    parse_qgroup_limit(
        &output,
        binding
            .native_id
            .split_once(':')
            .context("storage-subvolume-id-invalid")?
            .0,
    )
}
fn parse_qgroup_limit(output: &str, id: &str) -> Result<Option<u64>> {
    Ok(parse_btrfs_qgroup_limits(output, id, false)?.referenced)
}
fn quota(prepared: &Prepared, binding: &PolicyBinding, deadline: &Deadline) -> Result<Value> {
    let bytes = prepared
        .request
        .quota_bytes
        .context("storage-quota-required")?;
    if bytes == 0
        || binding
            .quota_ceiling_bytes
            .is_none_or(|maximum| bytes > maximum)
    {
        bail!("storage-quota-exceeds-policy");
    }
    match binding.backend {
        BackendKind::Zfs => {
            let dataset = binding
                .dataset
                .as_deref()
                .context("storage-dataset-missing")?;
            checked_text(
                binding,
                &prepared.identity,
                deadline,
                "zfs",
                vec!["set".into(), format!("quota={bytes}"), dataset.into()],
            )?;
            let observed = zfs_properties(dataset, "quota")?;
            if observed["quota"].parse::<u64>().ok() != Some(bytes) {
                bail!("storage-quota-postcondition-failed");
            }
        }
        BackendKind::Btrfs => {
            qgroup_limit(binding)?;
            checked_text(
                binding,
                &prepared.identity,
                deadline,
                "btrfs",
                vec![
                    "qgroup".into(),
                    "limit".into(),
                    bytes.to_string(),
                    format!(
                        "0/{}",
                        binding
                            .native_id
                            .split_once(':')
                            .context("storage-subvolume-id-invalid")?
                            .0
                    ),
                    path_text(&binding.path)?,
                ],
            )?;
            if qgroup_limit(binding)? != Some(bytes) {
                bail!("storage-quota-postcondition-failed");
            }
        }
        _ => bail!("storage-native-quota-unsupported"),
    }
    Ok(
        json!({"quota_bytes":bytes,"native_property_applied":true,"enforcement":"kernel-native","write_limit_tested":false}),
    )
}
fn scrub(prepared: &Prepared, binding: &PolicyBinding, deadline: &Deadline) -> Result<Value> {
    match binding.backend {
        BackendKind::Zfs => {
            let pool = binding
                .dataset
                .as_deref()
                .and_then(|dataset| dataset.split('/').next())
                .context("storage-pool-missing")?;
            checked_text(
                binding,
                &prepared.identity,
                deadline,
                "zpool",
                vec!["scrub".into(), "-w".into(), pool.into()],
            )?;
            let status = probe("zpool", &["status", "-p", pool])?;
            let completed = status.lines().any(|line| {
                line.trim_start().starts_with("scan: scrub repaired ")
                    && line.contains(" with 0 errors ")
            });
            let clean = status
                .lines()
                .any(|line| line.trim() == "errors: No known data errors");
            if !completed || !clean {
                bail!("storage-scrub-postcondition-failed");
            }
            Ok(
                json!({"scope":"pool","pool":pool,"completed":true,"reported_errors":0,"self_healing_verified":false}),
            )
        }
        BackendKind::Btrfs => {
            let output = checked_text(
                binding,
                &prepared.identity,
                deadline,
                "btrfs",
                vec![
                    "scrub".into(),
                    "start".into(),
                    "-B".into(),
                    "-R".into(),
                    path_text(&binding.path)?,
                ],
            )?;
            let clean = output.lines().any(|line| {
                line.trim() == "Error summary:    no errors found"
                    || line.trim() == "Error summary: no errors found"
                    || line.split_whitespace().collect::<Vec<_>>() == ["uncorrectable_errors:", "0"]
            });
            if !clean {
                bail!("storage-scrub-postcondition-failed");
            }
            Ok(
                json!({"scope":"filesystem","completed":true,"reported_uncorrectable_errors":0,"self_healing_verified":false}),
            )
        }
        _ => bail!("storage-native-scrub-unsupported"),
    }
}
fn stream_path(binding: &PolicyBinding, id: &str) -> Result<PathBuf> {
    private_id(id)?;
    Ok(storage_directory(binding, "streams")?.join(format!("{id}.stream")))
}
fn create_stream(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?)
}
fn stream_digest(file: &mut File, maximum: u64, deadline: &Deadline) -> Result<(u64, String)> {
    let before = file.metadata()?;
    if !before.is_file()
        || before.nlink() != 1
        || before.uid() != 0
        || before.mode() & 0o077 != 0
        || before.len() == 0
        || before.len() > maximum
    {
        bail!("storage-stream-invalid");
    }
    file.seek(SeekFrom::Start(0))?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 128 * 1024];
    let mut total = 0u64;
    loop {
        deadline.remaining()?;
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        total = total
            .checked_add(count as u64)
            .context("storage-stream-too-large")?;
        if total > maximum {
            bail!("storage-stream-too-large");
        }
        digest.update(&buffer[..count]);
    }
    let after = file.metadata()?;
    if total != before.len()
        || before.len() != after.len()
        || before.mtime() != after.mtime()
        || before.mtime_nsec() != after.mtime_nsec()
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
    {
        bail!("storage-stream-changed");
    }
    file.seek(SeekFrom::Start(0))?;
    Ok((total, hex::encode(digest.finalize())))
}
fn send(
    config: &Config,
    prepared: &Prepared,
    binding: &PolicyBinding,
    deadline: &Deadline,
) -> Result<Value> {
    let source_id = prepared
        .request
        .snapshot_id
        .as_deref()
        .context("storage-snapshot-required")?;
    let source = owned_snapshot(config, prepared, binding, source_id)?;
    let reference = source["native_ref"]
        .as_str()
        .context("storage-snapshot-observation-invalid")?;
    let path = stream_path(binding, &prepared.resource_id)?;
    let mut file = create_stream(&path)?;
    let now = auth::now();
    let connection = db::open(&config.db)?;
    connection.execute("INSERT INTO native_storage_streams(id,namespace,snapshot_id,generation,policy_sha256,source_identity,state,created,updated) VALUES(?,?,?,?,?,?,'creating',?,?)",params![prepared.resource_id,prepared.namespace,source_id,binding.generation,prepared.policy_sha256,serde_json::to_string(&prepared.identity)?,now,now])?;
    drop(connection);
    revalidate(binding, Some(&prepared.identity))?;
    let (program, args) = if binding.backend == BackendKind::Zfs {
        ("zfs", vec!["send".into(), "-w".into(), reference.into()])
    } else {
        ("btrfs", vec!["send".into(), reference.into()])
    };
    let output = render_process::run_streaming_blocking(
        command(program, &args)?,
        None,
        Some(file.try_clone()?),
        deadline.before_launch()?,
        binding.stream_max_bytes,
    )?;
    if !output.status.success() {
        bail!("storage-send-failed");
    }
    file.sync_all()?;
    file.set_permissions(fs::Permissions::from_mode(0o400))?;
    let (bytes, sha256) = stream_digest(&mut file, binding.stream_max_bytes, deadline)?;
    File::open(path.parent().context("storage-private-path-invalid")?)?.sync_all()?;
    // The worker publishes this metadata with its job-fence completion CAS.
    Ok(
        json!({"stream_id":prepared.resource_id,"snapshot_id":source_id,"bytes":bytes,"sha256":sha256,"encoding":if binding.backend==BackendKind::Zfs{"zfs-raw"}else{"btrfs-full"},"independent_backup":false,"location":"root-private-local-stream"}),
    )
}
fn owned_stream(
    config: &Config,
    prepared: &Prepared,
    binding: &PolicyBinding,
    id: &str,
    deadline: &Deadline,
) -> Result<(File, String, Value)> {
    private_id(id)?;
    let connection = db::open_readonly(&config.db)?;
    let (snapshot,bytes,digest)=connection.query_row("SELECT s.snapshot_id,s.bytes,s.sha256 FROM native_storage_streams s JOIN native_snapshot_records n ON n.id=s.snapshot_id WHERE s.id=? AND s.namespace=? AND s.generation=? AND s.policy_sha256=? AND s.source_identity=? AND s.state='ready' AND n.owner_id=?",params![id,prepared.namespace,binding.generation,prepared.policy_sha256,serde_json::to_string(&prepared.identity)?,prepared.user_id],|row|Ok((row.get::<_,String>(0)?,row.get::<_,i64>(1)?,row.get::<_,String>(2)?))).optional()?.context("storage-stream-not-found")?;
    drop(connection);
    let bytes = u64::try_from(bytes).context("storage-stream-invalid")?;
    let source = owned_snapshot(config, prepared, binding, &snapshot)?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(stream_path(binding, id)?)?;
    let (actual_bytes, actual_digest) =
        stream_digest(&mut file, binding.stream_max_bytes, deadline)?;
    if actual_bytes != bytes || actual_digest != digest {
        bail!("storage-stream-integrity-mismatch");
    }
    Ok((file, snapshot, source))
}
fn receive_args(target: &str, directory: &Path) -> Result<Vec<String>> {
    if !valid_dataset(target) {
        bail!("storage-receive-target-invalid");
    }
    Ok(vec![
        "receive".into(),
        "-s".into(),
        "-u".into(),
        "-o".into(),
        "canmount=noauto".into(),
        "-o".into(),
        format!("mountpoint={}", path_text(directory)?),
        "-o".into(),
        "readonly=on".into(),
        "-o".into(),
        "sharenfs=off".into(),
        "-o".into(),
        "sharesmb=off".into(),
        "-o".into(),
        "devices=off".into(),
        "-o".into(),
        "setuid=off".into(),
        "-o".into(),
        "exec=off".into(),
        target.into(),
    ])
}
fn received_zfs_properties(
    target: &str,
    directory: &Path,
    snapshot_id: &str,
    source: &Value,
) -> Result<Value> {
    let properties = zfs_properties(
        target,
        "type,mounted,mountpoint,readonly,receive_resume_token",
    )?;
    if properties["type"] != "filesystem"
        || properties["mounted"] != "no"
        || properties["readonly"] != "on"
        || properties["receive_resume_token"] != "-"
        || Path::new(&properties["mountpoint"]) != directory
    {
        bail!("storage-receive-postcondition-failed");
    }
    let reference = format!("{target}@{}", snapshot_name(snapshot_id)?);
    let snapshot = probe(
        "zfs",
        &[
            "list",
            "-H",
            "-p",
            "-o",
            "name,guid",
            "-t",
            "snapshot",
            &reference,
        ],
    )?;
    let expected = format!(
        "{reference}\t{}",
        source["native_id"]
            .as_str()
            .context("storage-snapshot-observation-invalid")?
    );
    if snapshot.trim_end() != expected {
        bail!("storage-receive-source-mismatch");
    }
    Ok(
        json!({"target":target,"snapshot":reference,"native_id":source["native_id"],"mounted":false,"readonly":true,"application_recovery_point":false,"independent_backup":false}),
    )
}
fn receive(
    config: &Config,
    prepared: &Prepared,
    binding: &PolicyBinding,
    deadline: &Deadline,
) -> Result<Value> {
    let stream_id = prepared
        .request
        .stream_id
        .as_deref()
        .context("storage-stream-required")?;
    let (file, snapshot, source) = owned_stream(config, prepared, binding, stream_id, deadline)?;
    match binding.backend {
        BackendKind::Zfs => {
            let (target, directory) = zfs_new_target(binding, &prepared.resource_id)?;
            let now = auth::now();
            let connection = db::open(&config.db)?;
            connection.execute("INSERT INTO native_storage_receives(id,namespace,stream_id,generation,policy_sha256,source_identity,target,state,created,updated) VALUES(?,?,?,?,?,?,?,'receiving',?,?)",params![prepared.resource_id,prepared.namespace,stream_id,binding.generation,prepared.policy_sha256,serde_json::to_string(&prepared.identity)?,target,now,now])?;
            drop(connection);
            revalidate(binding, Some(&prepared.identity))?;
            let output = render_process::run_streaming_blocking(
                command("zfs", &receive_args(&target, &directory)?)?,
                Some(file),
                None,
                deadline.before_launch()?,
                binding.stream_max_bytes,
            );
            if !matches!(&output,Ok(output)if output.status.success()) {
                let resumable = zfs_properties(&target, "receive_resume_token")
                    .ok()
                    .is_some_and(|values| values["receive_resume_token"] != "-");
                let connection = db::open(&config.db)?;
                connection.execute(
                    "UPDATE native_storage_receives SET state=?,updated=? WHERE id=?",
                    params![
                        if resumable { "resumable" } else { "failed" },
                        auth::now(),
                        prepared.resource_id
                    ],
                )?;
                bail!(if resumable {
                    "storage-receive-interrupted-resumable"
                } else {
                    "storage-receive-failed"
                });
            }
            let mut value = received_zfs_properties(&target, &directory, &snapshot, &source)?;
            value["receive_id"] = json!(prepared.resource_id);
            Ok(value)
        }
        BackendKind::Btrfs => {
            let parent = storage_directory(binding, "receives")?;
            if filesystem_uuid(&parent)? != prepared.identity.filesystem_id {
                bail!("storage-private-filesystem-mismatch");
            }
            let directory = parent.join(snapshot_name(&prepared.resource_id)?);
            private_directory(&directory)?;
            if fs::read_dir(&directory)?.next().is_some() {
                bail!("storage-new-target-exists");
            }
            let target = directory.join(snapshot_name(&snapshot)?);
            let now = auth::now();
            let connection = db::open(&config.db)?;
            connection.execute("INSERT INTO native_storage_receives(id,namespace,stream_id,generation,policy_sha256,source_identity,target,state,created,updated) VALUES(?,?,?,?,?,?,?,'receiving',?,?)",params![prepared.resource_id,prepared.namespace,stream_id,binding.generation,prepared.policy_sha256,serde_json::to_string(&prepared.identity)?,path_text(&target)?,now,now])?;
            drop(connection);
            revalidate(binding, Some(&prepared.identity))?;
            // Input is only a verified stream created by this root agent. No
            // arbitrary uploaded streams, incremental clone references or -C.
            let output = render_process::run_streaming_blocking(
                command(
                    "btrfs",
                    &["receive".into(), "--chroot".into(), path_text(&directory)?],
                )?,
                Some(file),
                None,
                deadline.before_launch()?,
                binding.stream_max_bytes,
            )?;
            if !output.status.success() {
                bail!("storage-receive-failed");
            }
            let properties = btrfs_show(&target)?;
            if fs::read_dir(&directory)?.count() != 1
                || properties.get("Received UUID").map(String::as_str)
                    != source["native_id"].as_str()
                || properties
                    .get("Flags")
                    .is_none_or(|flags| !flags.split_whitespace().any(|flag| flag == "readonly"))
            {
                bail!("storage-receive-source-mismatch");
            }
            Ok(
                json!({"receive_id":prepared.resource_id,"target":target,"readonly":true,"received_uuid":properties["Received UUID"],"application_recovery_point":false,"independent_backup":false,"resume_supported":false}),
            )
        }
        _ => bail!("storage-native-backend-unsupported"),
    }
}
fn validate_resume_dry_run(
    output: &str,
    expected_snapshot: &str,
    expected_guid: &str,
) -> Result<()> {
    // OpenZFS's token dry-run supplies both toname and toguid. Reject output
    // variants that cannot prove both instead of trusting an opaque token.
    let mut values = BTreeMap::new();
    for line in output.lines() {
        if let Some((key, value)) = line.trim().split_once(" = ") {
            if matches!(key, "toname" | "toguid") {
                if values.insert(key, value.trim()).is_some() {
                    bail!("storage-resume-token-unverifiable");
                }
            }
        }
    }
    let guid = values.get("toguid").and_then(|value| {
        value
            .strip_prefix("0x")
            .map(|hex| u64::from_str_radix(hex, 16))
            .unwrap_or_else(|| value.parse::<u64>())
            .ok()
    });
    if values.get("toname").copied() != Some(expected_snapshot)
        || guid != expected_guid.parse::<u64>().ok()
    {
        bail!("storage-resume-token-source-mismatch");
    }
    Ok(())
}
fn resume(
    config: &Config,
    prepared: &Prepared,
    binding: &PolicyBinding,
    deadline: &Deadline,
) -> Result<Value> {
    if binding.backend != BackendKind::Zfs {
        bail!("storage-resume-not-supported");
    }
    let receive_id = prepared
        .request
        .receive_id
        .as_deref()
        .context("storage-receive-required")?;
    private_id(receive_id)?;
    let parent = recovery_parent(binding)?;
    let expected_target = format!("{parent}/{}", snapshot_name(receive_id)?);
    let connection = db::open_readonly(&config.db)?;
    let (stream_id,target)=connection.query_row("SELECT stream_id,target FROM native_storage_receives WHERE id=? AND namespace=? AND generation=? AND policy_sha256=? AND source_identity=? AND state='resumable'",params![receive_id,prepared.namespace,binding.generation,prepared.policy_sha256,serde_json::to_string(&prepared.identity)?],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?))).optional()?.context("storage-receive-not-resumable")?;
    drop(connection);
    if target != expected_target {
        bail!("storage-receive-target-mismatch");
    }
    let (_, snapshot, source) = owned_stream(config, prepared, binding, &stream_id, deadline)?;
    let token = zfs_properties(&target, "receive_resume_token")?["receive_resume_token"].clone();
    if token == "-"
        || token.len() > 4096
        || !token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        bail!("storage-resume-token-invalid");
    }
    // The token comes from the exact recorded target, never from an API field.
    let command_args = vec![
        "send".into(),
        "-n".into(),
        "-v".into(),
        "-t".into(),
        token.clone(),
    ];
    let check = render_process::run_blocking(
        command("zfs", &command_args)?,
        Duration::from_secs(10),
        PROBE_MAX,
    )?;
    if !check.status.success() {
        bail!("storage-resume-token-unverifiable");
    }
    let mut text = String::from_utf8(check.stdout).context("storage-resume-token-unverifiable")?;
    text.push_str(&String::from_utf8(check.stderr).context("storage-resume-token-unverifiable")?);
    validate_resume_dry_run(
        &text,
        source["native_ref"]
            .as_str()
            .context("storage-snapshot-observation-invalid")?,
        source["native_id"]
            .as_str()
            .context("storage-snapshot-observation-invalid")?,
    )?;
    let path = stream_path(binding, &prepared.resource_id)?;
    let mut file = create_stream(&path)?;
    revalidate(binding, Some(&prepared.identity))?;
    let sent = render_process::run_streaming_blocking(
        command("zfs", &["send".into(), "-t".into(), token])?,
        None,
        Some(file.try_clone()?),
        deadline.before_launch()?,
        binding.stream_max_bytes,
    )?;
    if !sent.status.success() {
        bail!("storage-resume-send-failed");
    }
    file.sync_all()?;
    file.set_permissions(fs::Permissions::from_mode(0o400))?;
    stream_digest(&mut file, binding.stream_max_bytes, deadline)?;
    let directory = storage_directory(binding, "clones")?.join(snapshot_name(receive_id)?);
    revalidate(binding, Some(&prepared.identity))?;
    recovery_parent(binding)?;
    let received = render_process::run_streaming_blocking(
        command("zfs", &receive_args(&target, &directory)?)?,
        Some(file),
        None,
        deadline.before_launch()?,
        binding.stream_max_bytes,
    )?;
    if !received.status.success() {
        bail!("storage-resume-receive-interrupted");
    }
    let mut value = received_zfs_properties(&target, &directory, &snapshot, &source)?;
    value["receive_id"] = json!(receive_id);
    value["resumed"] = json!(true);
    Ok(value)
}

pub(super) fn execute(
    config: &Config,
    prepared: &Prepared,
    binding: &PolicyBinding,
    authorize: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    prepared.request.validate()?;
    if !binding
        .operations
        .contains(prepared.request.operation.name())
    {
        bail!("storage-operation-not-allowed");
    }
    let deadline = Deadline::new(binding.timeout_seconds, authorize);
    let result = match prepared.request.operation {
        Operation::Snapshot => snapshot(config, prepared, binding, &deadline),
        Operation::Clone | Operation::RestoreClone => {
            clone_snapshot(config, prepared, binding, &deadline)
        }
        Operation::Scrub => scrub(prepared, binding, &deadline),
        Operation::Quota => quota(prepared, binding, &deadline),
        Operation::Send => send(config, prepared, binding, &deadline),
        Operation::Receive => receive(config, prepared, binding, &deadline),
        Operation::Resume => resume(config, prepared, binding, &deadline),
    }?;
    revalidate(binding, Some(&prepared.identity))?;
    deadline.remaining()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quota_observation_requires_the_exact_subvolume_and_raw_limit() {
        let output="qgroupid rfer excl max_rfer max_excl\n-------- ---- ---- -------- --------\n0/5 1 1 none none\n0/256 128 128 1048576 none\n0/257 12 12 999 none\n";
        assert_eq!(parse_qgroup_limit(output, "256").unwrap(), Some(1_048_576));
        assert_eq!(parse_qgroup_limit(output, "5").unwrap(), None);
        assert!(parse_qgroup_limit(output, "258").is_err());
        assert!(parse_qgroup_limit(&output.replace("1048576", "1MiB"), "256").is_err());
        assert!(parse_qgroup_limit(&format!("{output}0/256 1 1 8 none\n"), "256").is_err());
        let actual = "Qgroupid Referenced Exclusive Max referenced Max exclusive Path\n-------- ---------- --------- -------------- ------------- ----\n0/5 1 1 none none <toplevel>\n0/256 128 128 1048576 none data/shared\n0/257 12 12 999 none data/다른 경로\n";
        assert_eq!(parse_qgroup_limit(actual, "256").unwrap(), Some(1_048_576));
        assert_eq!(parse_qgroup_limit(actual, "5").unwrap(), None);
        assert!(parse_qgroup_limit(
            &actual.replace(
                "Max referenced Max exclusive",
                "Max exclusive Max referenced"
            ),
            "256"
        )
        .is_err());
    }
    #[test]
    fn opaque_resume_tokens_need_source_name_and_guid_proof() {
        let output="resume token contents:\n nvlist version: 0\n toname = tank/data@shnas-123\n toguid = 0x1234\n";
        assert!(validate_resume_dry_run(output, "tank/data@shnas-123", "4660").is_ok());
        assert!(validate_resume_dry_run(output, "tank/other@shnas-123", "4660").is_err());
        assert!(validate_resume_dry_run(output, "tank/data@shnas-123", "4661").is_err());
        assert!(validate_resume_dry_run("size 42", "tank/data@shnas-123", "4660").is_err());
        assert!(validate_resume_dry_run(
            &(output.to_owned() + "toname = tank/other@x\n"),
            "tank/data@shnas-123",
            "4660"
        )
        .is_err());
    }
    #[test]
    fn receive_never_requests_rollback_mount_or_recursive_replication() {
        let args = receive_args(
            "tank/recovery/shnas-123",
            Path::new("/srv/private/clones/shnas-123"),
        )
        .unwrap();
        assert!(args.iter().any(|value| value == "-u"));
        assert!(args.iter().any(|value| value == "-s"));
        assert!(!args
            .iter()
            .any(|value| matches!(value.as_str(), "-F" | "-R" | "-d" | "-e")));
        assert!(args.iter().any(|value| value == "canmount=noauto"));
        assert!(args.iter().any(|value| value == "readonly=on"));
        assert!(receive_args("-F", Path::new("/srv/private")).is_err());
    }
}
