//! Sync publication uses one cross-process path lock through the fixed ACK.
//! The displaced inode remains mutable when a previously opened SMB descriptor
//! writes to it. No compare-and-swap guarantee is made for uncooperative writers.
use super::*;
use crate::{sync_feed, sync_replace};

struct Source {
    file: File,
    before: fs::Metadata,
    digest: String,
}

fn same_version(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    left.is_file()
        && right.is_file()
        && !left.file_type().is_symlink()
        && !right.file_type().is_symlink()
        && (left.dev(), left.ino(), left.len(), left.mtime(), left.mtime_nsec(), left.ctime(), left.ctime_nsec())
            == (
                right.dev(),
                right.ino(),
                right.len(),
                right.mtime(),
                right.mtime_nsec(),
                right.ctime(),
                right.ctime_nsec(),
            )
}

fn source(path: &Path) -> Result<Source> {
    let file = open_nofollow(path, true, false, false, false, 0)?;
    flock(&file, libc::LOCK_EX | libc::LOCK_NB).map_err(|_| anyhow::anyhow!("upload-lease-conflict"))?;
    let initial = file.metadata()?;
    if !initial.is_file() {
        bail!("invalid-upload-part")
    }
    // chmod changes ctime, so apply cooperative permissions before taking the
    // version that is hashed and passed into the durable replacement intent.
    let wanted = initial.permissions().mode() | 0o060;
    if wanted != initial.permissions().mode() {
        file.set_permissions(fs::Permissions::from_mode(wanted))?;
    }
    let before = file.metadata()?;
    let (_, digest, _, _) = descriptor_identity(&file)?;
    if !same_version(&before, &file.metadata()?) || !same_version(&before, &fs::symlink_metadata(path)?) {
        bail!("sync-replacement-incoming-changed")
    }
    file.sync_all()?;
    Ok(Source { file, before, digest })
}

fn require_current(source: &File, published: &fs::Metadata, path: &Path) -> Result<()> {
    if !same_version(published, &source.metadata()?)
        || !same_version(published, &fs::symlink_metadata(path).map_err(|_| anyhow::anyhow!("sync-revision-conflict"))?)
    {
        bail!("sync-revision-conflict")
    }
    Ok(())
}

struct FirstPublication {
    source_parent: File,
    target_parent: File,
    source_name: CString,
    target_name: CString,
}
impl FirstPublication {
    fn prepare(source: &Source, part: &Path, target: &Path) -> Result<Self> {
        let source_parent = open_directory_chain(part.parent().context("invalid-upload")?)?;
        let target_parent = open_directory_chain(target.parent().context("invalid-upload")?)?;
        let source_name = CString::new(part.file_name().context("invalid-upload")?.as_bytes())?;
        let target_name = CString::new(target.file_name().context("invalid-upload")?.as_bytes())?;
        let fd = unsafe {
            libc::openat(
                source_parent.as_raw_fd(),
                source_name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let entry = unsafe { File::from_raw_fd(fd) };
        if !same_version(&source.before, &entry.metadata()?) || !same_version(&source.before, &source.file.metadata()?)
        {
            bail!("sync-replacement-incoming-changed")
        }
        Ok(Self { source_parent, target_parent, source_name, target_name })
    }
    fn publish(&self, published: &mut bool) -> Result<()> {
        // Both parents are held through fsync; a renamed directory or a new
        // symlink at its old path cannot redirect the publication elsewhere.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                self.source_parent.as_raw_fd(),
                self.source_name.as_ptr(),
                self.target_parent.as_raw_fd(),
                self.target_name.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if rc != 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::AlreadyExists {
                bail!("sync-revision-conflict")
            }
            return Err(error.into());
        }
        *published = true;
        self.source_parent.sync_all()?;
        self.target_parent.sync_all()?;
        Ok(())
    }
}

fn receipt_body_in(
    conn: &Connection,
    namespace: &str,
    id: &str,
    path: &str,
    published: &fs::Metadata,
) -> Result<Value> {
    let object = sync_feed::object_by_path_in(conn, namespace, path)?.context("sync-catalog-building")?;
    if object.deleted
        || object.size != published.len() as i64
        || object.device != published.dev() as i64
        || object.inode != published.ino() as i64
        || object.mtime_ns != metadata_ns(published.mtime(), published.mtime_nsec())
        || object.ctime_ns != metadata_ns(published.ctime(), published.ctime_nsec())
    {
        bail!("sync-revision-conflict")
    }
    Ok(json!({"v":1,"id":id,"state":"complete","object":sync_feed::object_json(&object)}))
}

fn notify_publication(config: &Config, user: &SessionUser, namespace: &str, id: &str, path: &str) -> Result<()> {
    // Invalidate before the exact observation publishes the ACK's version.
    // Invalidating after the ACK would invent a second revision for the same
    // inode/bytes when the queued worker runs. A stable upload operation ID
    // also prevents crash recovery from repeating the AV/FTS invalidation.
    catalog::mark_dirty_operation(
        config,
        namespace,
        path,
        "file.sync-uploaded",
        None,
        None,
        &format!("sync-upload:{id}"),
        &user.id,
        user.session_epoch,
    )?;
    Ok(())
}

fn recover_receipt(
    config: &Config,
    user: &SessionUser,
    row: &UploadSession,
    namespace: &str,
    root: &Path,
) -> Result<Value> {
    let relative = row.final_path.as_deref().context("sync-revision-conflict")?;
    let target = paths::user_path(root, relative)?;
    let file =
        open_nofollow(&target, true, false, false, false, 0).map_err(|_| anyhow::anyhow!("sync-revision-conflict"))?;
    let published = file.metadata()?;
    let (size, digest, device, inode) =
        descriptor_identity(&file).map_err(|_| anyhow::anyhow!("sync-revision-conflict"))?;
    require_current(&file, &published, &target)?;
    {
        let conn = db::open_readonly(&config.db)?;
        let bound:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM upload_publications WHERE upload_id=? AND owner_id=? AND scope=? AND target_path=? AND state='committed' AND source_device=? AND source_inode=? AND artifact_bytes=? AND artifact_sha256=?)",params![row.id,user.id,row.scope,relative,device as i64,inode as i64,size as i64,digest],|r|r.get(0))?;
        if !bound {
            bail!("sync-revision-conflict")
        }
        sync_replace::validate_publication_in(&conn, &row.id, &published, &digest)?;
    }
    // Recovery may fill a missing projection only after proving the original
    // publication still owns this exact path. It never adopts a newer object.
    notify_publication(config, user, namespace, &row.id, relative)?;
    sync_catalog::observe_paths(config, user, &row.scope, &[relative])?;
    require_current(&file, &published, &target)?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if auth::scope_root_checked(&tx, config, user, &row.scope, true)? != root {
        bail!("sync-revision-conflict")
    }
    let body = receipt_body_in(&tx, namespace, &row.id, relative, &published)?;
    require_current(&file, &published, &target)?;
    sync_replace::store_upload_receipt_in(&tx, &user.id, namespace, &row.id, &published, &digest, &body)?;
    sync_replace::commit_in(&tx, &row.id, Some(&body))?;
    tx.commit()?;
    Ok(body)
}

#[cfg(test)]
pub fn complete_sync(
    config: &Config,
    user: &SessionUser,
    id: &str,
    expected_file_id: Option<&str>,
    expected_revision: i64,
) -> Result<(Value, bool)> {
    complete_sync_scoped(config, user, id, "home", expected_file_id, expected_revision)
}

pub fn complete_sync_scoped(
    config: &Config,
    user: &SessionUser,
    id: &str,
    scope: &str,
    expected_file_id: Option<&str>,
    expected_revision: i64,
) -> Result<(Value, bool)> {
    complete_with_hook(config, user, id, scope, expected_file_id, expected_revision, |_| Ok(()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CompleteStage {
    Published,
    Observed,
    Committed,
}

fn complete_with_hook(
    config: &Config,
    user: &SessionUser,
    id: &str,
    scope: &str,
    expected_file_id: Option<&str>,
    expected_revision: i64,
    mut hook: impl FnMut(CompleteStage) -> Result<()>,
) -> Result<(Value, bool)> {
    require_resumable(config)?;
    let (namespace, root) = sync_catalog::require_scope(config, user, scope, true)?;
    let conn = db::open_readonly(&config.db)?;
    let mut row = query_session(config, &conn, user, id)?.context("upload-session-not-found")?;
    if row.scope != scope {
        bail!("sync-token-scope-forbidden")
    }
    drop(conn);
    if row.state == "complete" {
        if let Some(receipt) = sync_replace::upload_receipt(config, &user.id, id)? {
            return Ok((receipt, false));
        }
    }
    let relative = if row.state == "complete" {
        row.final_path.clone().context("sync-revision-conflict")?
    } else {
        files::rel(&upload_target_path(&root, &row.path, &row.name)?, &root)?
    };
    let guard = sync_replace::lock(config, &namespace, &relative)?;
    // A concurrent request may have completed while this request waited for
    // the kernel lock. Its receipt wins before interpreting caller revisions.
    let conn = db::open_readonly(&config.db)?;
    row = query_session(config, &conn, user, id)?.context("upload-session-not-found")?;
    if row.scope != scope {
        bail!("sync-token-scope-forbidden")
    }
    if row.state == "complete" {
        drop(conn);
        if let Some(receipt) = sync_replace::upload_receipt(config, &user.id, id)? {
            return Ok((receipt, false));
        }
        return Ok((recover_receipt(config, user, &row, &namespace, &root)?, false));
    }
    if let Some(receipt) = sync_replace::receipt(config, &user.id, id)? {
        if receipt["state"] == "conflict" {
            bail!("sync-revision-conflict")
        }
    }
    sync_replace::require_path_ready_in(&conn, &namespace, &relative)?;
    if !matches!(row.state.as_str(), "created" | "uploading")
        || row.finalizing
        || !row.approved
        || row.expires <= auth::now()
    {
        bail!("upload-session-not-ready")
    }
    drop(conn);
    if auth::scope_write_root(config, user, scope)? != root {
        bail!("sync-revision-conflict")
    }
    let part = uploads_root(&root)?.join(format!("{id}.part"));
    if row.total_bytes == 0 && fs::symlink_metadata(&part).is_err() {
        let file = open_nofollow(&part, true, true, false, true, 0o660)?;
        file.sync_all()?;
    }
    if row.part_size > 0 {
        if !all_parts_ready(config, &row, &root)? {
            bail!("incomplete-upload")
        }
        row.received_bytes = row.total_bytes;
    }
    if row.received_bytes != row.total_bytes {
        bail!("incomplete-upload")
    }
    let source = source(&part)?;
    if source.before.len() != row.total_bytes {
        bail!("incomplete-upload")
    }
    if row.media_sha256.as_deref().is_some_and(|expected| !source.digest.eq_ignore_ascii_case(expected)) {
        bail!("media-hash-mismatch")
    }
    row.artifact_sha256 = Some(source.digest.clone());
    let spec =
        sync_catalog::upload_target_spec_in(config, user, scope, &relative, expected_file_id, expected_revision)?;
    if spec.file_id.is_some() {
        mutations::require_shared_owner(config, user, scope, &relative, false)?;
    }
    let lease = security::random_token(24);
    let (generation, fence) = {
        let mut conn = db::open(&config.db)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if auth::scope_root_checked(&tx, config, user, scope, true)? != root {
            bail!("sync-revision-conflict")
        }
        sync_replace::require_path_ready_in(&tx, &namespace, &relative)?;
        let fresh = query_session(config, &tx, user, id)?.context("upload-session-not-found")?;
        if !matches!(fresh.state.as_str(), "created" | "uploading")
            || fresh.finalizing
            || fresh.generation != row.generation
            || !fresh.approved
            || fresh.expires <= auth::now()
        {
            bail!("upload-session-not-ready")
        }
        require_current(&source.file, &source.before, &part)?;
        let changed=tx.execute("UPDATE upload_sessions SET received_bytes=total_bytes,lease_token=?,lease_expires=?,lease_fence=lease_fence+1,finalizing=1,final_path=?,artifact_bytes=?,artifact_sha256=?,generation=generation+1 WHERE id=? AND owner_id=? AND generation=? AND state IN ('created','uploading') AND finalizing=0 AND (lease_token IS NULL OR lease_expires<=?)",params![lease,auth::now()+60,relative,source.before.len() as i64,source.digest,id,user.id,fresh.generation,auth::now()])?;
        if changed != 1 {
            bail!("upload-lease-conflict")
        }
        let pair = tx.query_row(
            "SELECT generation,lease_fence FROM upload_sessions WHERE id=? AND owner_id=?",
            params![id, user.id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )?;
        let changed=tx.execute("INSERT INTO upload_publications(upload_id,owner_id,scope,target_path,source_device,source_inode,artifact_bytes,artifact_sha256,state,created,updated) VALUES(?,?,?,?,?,?,?,?,'prepared',?,?) ON CONFLICT(upload_id) DO UPDATE SET target_path=excluded.target_path,source_device=excluded.source_device,source_inode=excluded.source_inode,artifact_bytes=excluded.artifact_bytes,artifact_sha256=excluded.artifact_sha256,state='prepared',updated=excluded.updated WHERE upload_publications.state='failed'",params![id,user.id,scope,relative,source.before.dev() as i64,source.before.ino() as i64,source.before.len() as i64,source.digest,auth::now(),auth::now()])?;
        if changed != 1 {
            bail!("upload-state-conflict")
        }
        tx.commit()?;
        pair
    };
    let mut published_new = false;
    let publication = (|| -> Result<fs::Metadata> {
        if spec.file_id.is_some() {
            let intent = sync_replace::prepare(
                config,
                &guard,
                &root,
                id,
                &spec,
                sync_replace::Finalizer { generation, token: &lease, fence, source_meta: &source.before },
            )?;
            if matches!(sync_replace::publish(config, &guard, &intent)?, sync_replace::PublishOutcome::Conflict { .. })
            {
                bail!("sync-revision-conflict")
            }
            let new = (source.before.dev(), source.before.ino());
            crate::comments::replaced(config, &namespace, &relative, (spec.device, spec.inode), new);
        } else {
            if auth::scope_write_root(config, user, scope)? != root {
                bail!("sync-revision-conflict")
            }
            require_current(&source.file, &source.before, &part)?;
            FirstPublication::prepare(&source, &part, &spec.path)?.publish(&mut published_new)?;
        }
        let published = source.file.metadata()?;
        if published.dev() != source.before.dev()
            || published.ino() != source.before.ino()
            || published.len() != source.before.len()
            || published.mtime() != source.before.mtime()
            || published.mtime_nsec() != source.before.mtime_nsec()
        {
            bail!("sync-revision-conflict")
        }
        require_current(&source.file, &published, &spec.path)?;
        Ok(published)
    })();
    let published = match publication {
        Ok(value) => value,
        Err(error) => {
            // A rename followed by an fsync error may already be public. Its
            // finalizer and journal belong to recovery, not a fresh uploader.
            if !published_new {
                let _ = release_finalizer(config, id, &user.id, generation, &lease, fence);
            }
            return Err(error);
        }
    };
    hook(CompleteStage::Published)?;
    notify_publication(config, user, &namespace, id, &relative)?;
    sync_catalog::observe_paths(config, user, scope, &[&relative])?;
    hook(CompleteStage::Observed)?;
    require_current(&source.file, &published, &spec.path)?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if auth::scope_root_checked(&tx, config, user, scope, true)? != root {
        bail!("sync-revision-conflict")
    }
    let response = receipt_body_in(&tx, &namespace, id, &relative, &published)?;
    require_current(&source.file, &published, &spec.path)?;
    sync_replace::validate_publication_in(&tx, id, &published, &source.digest)?;
    let completed = auth::now();
    let changed=tx.execute("UPDATE upload_sessions SET state='complete',finalizing=0,final_path=?,updated=?,lease_token=NULL,lease_expires=0 WHERE id=? AND owner_id=? AND generation=? AND lease_token=? AND lease_fence=? AND finalizing=1 AND lease_expires>? AND artifact_bytes=? AND artifact_sha256=?",params![relative,completed,id,user.id,generation,lease,fence,completed,source.before.len() as i64,source.digest])?;
    if changed != 1 {
        bail!("upload-state-conflict")
    }
    let changed=tx.execute("UPDATE upload_publications SET state='committed',updated=? WHERE upload_id=? AND state='prepared' AND source_device=? AND source_inode=? AND artifact_bytes=? AND artifact_sha256=?",params![completed,id,published.dev() as i64,published.ino() as i64,published.len() as i64,source.digest])?;
    if changed != 1 {
        bail!("upload-state-conflict")
    }
    register_shared_upload_metadata_tx(&tx, config, &row, &relative, completed)?;
    enqueue_media_index_tx(&tx, &row, &relative, completed)?;
    if let Some(rid) = row.reservation_id.as_deref() {
        tx.execute(
            "DELETE FROM quota_reservations WHERE id=? AND user_id=?",
            params![rid, row.quota_owner_id.as_deref().unwrap_or(&row.owner_id)],
        )?;
    }
    // Completion, replacement terminal state and the exact ACK are one commit.
    sync_replace::commit_in(&tx, id, Some(&response))?;
    sync_replace::store_upload_receipt_in(&tx, &user.id, &namespace, id, &published, &source.digest, &response)?;
    tx.commit()?;
    drop(conn);
    remove_parallel_state(&root, id);
    // Cache the exact published FD/version; do not reopen a pathname that may
    // have a different occupant between a metadata check and cache insertion.
    let _ = content_identity::seed_open_file(config, &namespace, &relative, &source.file, &published, &source.digest);
    hook(CompleteStage::Committed)?;
    Ok((response, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _temp: tempfile::TempDir,
        config: Config,
        user: SessionUser,
        root: PathBuf,
    }
    fn fixture() -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let mut config = Config::test(temp.path());
        config.default_quota_admin = 64 * 1024 * 1024;
        config.default_quota_user = 64 * 1024 * 1024;
        config.total_quota_bytes = 128 * 1024 * 1024;
        db::initialize(&config).unwrap();
        let mut conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('sync-ack-user','sync-ack-user','user','fixture',67108864,'active',?)",params![auth::now()]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='resumable_upload'", []).unwrap();
        fs::create_dir_all(config.root.join("homes/sync-ack-user")).unwrap();
        let tx = conn.transaction().unwrap();
        let issued = crate::sync_tokens::issue_scoped_in_transaction(
            &config,
            &tx,
            "sync-ack-user",
            0,
            "ACK contract",
            1,
            auth::now(),
            false,
            2,
            "home",
        )
        .unwrap();
        tx.commit().unwrap();
        drop(conn);
        let mut headers = HeaderMap::new();
        headers.insert("authorization", format!("Bearer {}", issued.token).parse().unwrap());
        let user = crate::sync_tokens::authenticate(&config, &headers, true, "/api/v2/sync/upload/complete").unwrap();
        assert!(user.sid.starts_with("sync-token:"));
        assert!(!user.restricted);
        let root = auth::scope_write_root(&config, &user, "home").unwrap();
        fs::create_dir_all(&root).unwrap();
        Fixture { _temp: temp, config, user, root }
    }
    fn stage(f: &Fixture, key: &str, bytes: &[u8]) -> String {
        let response=create(&f.config,&f.user,&json!({"v":1,"scope":"home","path":"","name":"report.txt","total_bytes":bytes.len(),"idempotency_key":key})).unwrap();
        let id = response["id"].as_str().unwrap().to_owned();
        let part = uploads_root(&f.root).unwrap().join(format!("{id}.part"));
        fs::write(&part, bytes).unwrap();
        File::open(&part).unwrap().sync_all().unwrap();
        let conn = db::open(&f.config.db).unwrap();
        conn.execute("UPDATE upload_sessions SET received_bytes=total_bytes,state='uploading' WHERE id=?", params![id])
            .unwrap();
        id
    }
    fn initial(f: &Fixture, bytes: &[u8]) -> Value {
        fs::write(f.root.join("report.txt"), bytes).unwrap();
        sync_catalog::reconcile(&f.config, &f.user, "home").unwrap();
        sync_catalog::object_by_path_in(&f.config, &f.user, "home", "report.txt").unwrap()
    }
    fn fixed(f: &Fixture, id: &str) -> Value {
        sync_replace::upload_receipt(&f.config, &f.user.id, id).unwrap().unwrap()
    }
    fn before(object: &Value) -> (Option<&str>, i64) {
        (object["file_id"].as_str(), object["revision"].as_i64().unwrap_or(0))
    }
    fn lose_ack(f: &Fixture, id: &str, expected: &Value) {
        let (file_id, revision) = before(expected);
        let error = complete_with_hook(&f.config, &f.user, id, "home", file_id, revision, |stage| {
            if stage == CompleteStage::Committed { bail!("simulated-ack-lost") } else { Ok(()) }
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "simulated-ack-lost");
    }

    #[test]
    fn lost_first_upload_ack_replays_l1_after_same_size_l2_replacement() {
        let f = fixture();
        let l1 = stage(&f, "first-l1", b"1111");
        lose_ack(&f, &l1, &Value::Null);
        let original = fixed(&f, &l1);
        let l2 = stage(&f, "first-l2", b"2222");
        let (file_id, revision) = before(&original["object"]);
        let (second, committed) = complete_sync(&f.config, &f.user, &l2, file_id, revision).unwrap();
        assert!(committed);
        assert!(second["object"]["revision"].as_i64().unwrap() > revision);
        assert_eq!(fs::read(f.root.join("report.txt")).unwrap(), b"2222");
        let (replayed, committed) = complete_sync(&f.config, &f.user, &l1, None, 0).unwrap();
        assert!(!committed);
        assert_eq!(replayed, original);
    }

    #[test]
    fn lost_replacement_ack_replays_l1_and_keeps_original_open_writer_inode() {
        let f = fixture();
        let old = initial(&f, b"0000");
        let mut original_writer = OpenOptions::new().append(true).open(f.root.join("report.txt")).unwrap();
        let old_inode = original_writer.metadata().unwrap().ino();
        let l1 = stage(&f, "replace-l1", b"1111");
        lose_ack(&f, &l1, &old);
        let original = fixed(&f, &l1);
        let l2 = stage(&f, "replace-l2", b"2222");
        let (file_id, revision) = before(&original["object"]);
        complete_sync(&f.config, &f.user, &l2, file_id, revision).unwrap();
        original_writer.write_all(b"-late-save").unwrap();
        original_writer.sync_all().unwrap();
        let publication = sync_replace::publication(&f.config, &f.user.id, &l1).unwrap().unwrap();
        let retained = f.root.join(".versions").join(publication["preserved_version"]["id"].as_str().unwrap());
        assert_eq!(fs::metadata(&retained).unwrap().ino(), old_inode);
        assert_eq!(fs::read(retained).unwrap(), b"0000-late-save");
        assert_eq!(fs::read(f.root.join("report.txt")).unwrap(), b"2222");
        let (file_id, revision) = before(&old);
        assert_eq!(complete_sync(&f.config, &f.user, &l1, file_id, revision).unwrap().0, original);
    }

    #[test]
    fn first_publication_crash_recovers_then_pins_the_missing_ack() {
        let f = fixture();
        let id = stage(&f, "first-crash", b"1111");
        assert_eq!(
            complete_with_hook(
                &f.config,
                &f.user,
                &id,
                "home",
                None,
                0,
                |stage| if stage == CompleteStage::Published { bail!("simulated-process-exit") } else { Ok(()) }
            )
            .unwrap_err()
            .to_string(),
            "simulated-process-exit"
        );
        reconcile_upload_sessions_on_startup(&f.config).unwrap();
        assert!(sync_replace::upload_receipt(&f.config, &f.user.id, &id).unwrap().is_none());
        let (response, committed) = complete_sync(&f.config, &f.user, &id, None, 0).unwrap();
        assert!(!committed);
        assert_eq!(fixed(&f, &id), response);
        assert_eq!(response["object"]["size"], 4);
    }

    #[test]
    fn replacement_publication_crash_recovers_preserved_inode_before_receipt() {
        let f = fixture();
        let old = initial(&f, b"a much longer original");
        let id = stage(&f, "replace-crash", b"new");
        let (file_id, revision) = before(&old);
        assert_eq!(
            complete_with_hook(&f.config, &f.user, &id, "home", file_id, revision, |stage| {
                if stage == CompleteStage::Published { bail!("simulated-process-exit") } else { Ok(()) }
            })
            .unwrap_err()
            .to_string(),
            "simulated-process-exit"
        );
        reconcile_upload_sessions_on_startup(&f.config).unwrap();
        let (response, _) = complete_sync(&f.config, &f.user, &id, file_id, revision).unwrap();
        assert_eq!(response, fixed(&f, &id));
        let publication = sync_replace::publication(&f.config, &f.user.id, &id).unwrap().unwrap();
        assert_eq!(
            fs::read(f.root.join(".versions").join(publication["preserved_version"]["id"].as_str().unwrap())).unwrap(),
            b"a much longer original"
        );
        assert_eq!(fs::read(f.root.join("report.txt")).unwrap(), b"new");
    }

    #[test]
    fn missing_ack_refuses_a_newer_same_inode_version_or_different_inode_with_same_bytes() {
        for new_inode in [false, true] {
            let f = fixture();
            let id = stage(&f, "no-false-ack", b"1111");
            complete_with_hook(&f.config, &f.user, &id, "home", None, 0, |stage| {
                if stage == CompleteStage::Published { bail!("simulated-process-exit") } else { Ok(()) }
            })
            .unwrap_err();
            reconcile_upload_sessions_on_startup(&f.config).unwrap();
            if new_inode {
                fs::write(f.root.join("another-inode"), b"1111").unwrap();
                fs::rename(f.root.join("another-inode"), f.root.join("report.txt")).unwrap();
            } else {
                fs::write(f.root.join("report.txt"), b"2222").unwrap();
            }
            assert_eq!(
                complete_sync(&f.config, &f.user, &id, None, 0).unwrap_err().to_string(),
                "sync-revision-conflict"
            );
            assert!(sync_replace::upload_receipt(&f.config, &f.user.id, &id).unwrap().is_none());
        }
    }

    #[test]
    fn finalizer_applies_permissions_before_hash_and_accepts_no_active_chunk_writer() {
        let f = fixture();
        let id = stage(&f, "permissions", b"1111");
        let part = uploads_root(&f.root).unwrap().join(format!("{id}.part"));
        fs::set_permissions(&part, fs::Permissions::from_mode(0o600)).unwrap();
        let writer = open_nofollow(&part, true, true, false, false, 0).unwrap();
        flock(&writer, libc::LOCK_SH | libc::LOCK_NB).unwrap();
        assert_eq!(complete_sync(&f.config, &f.user, &id, None, 0).unwrap_err().to_string(), "upload-lease-conflict");
        drop(writer);
        let (response, _) = complete_sync(&f.config, &f.user, &id, None, 0).unwrap();
        let meta = fs::metadata(f.root.join("report.txt")).unwrap();
        assert_eq!(meta.permissions().mode() & 0o660, 0o660);
        assert_eq!(response["object"]["ctime_ns"], metadata_ns(meta.ctime(), meta.ctime_nsec()));
    }

    #[test]
    fn completed_ack_still_checks_current_principal_and_requested_namespace() {
        let f = fixture();
        let id = stage(&f, "ack-authority", b"1111");
        complete_sync(&f.config, &f.user, &id, None, 0).unwrap();
        assert!(complete_sync_scoped(&f.config, &f.user, &id, "shared", None, 0).is_err());
        let conn = db::open(&f.config.db).unwrap();
        conn.execute("UPDATE users SET session_epoch=session_epoch+1 WHERE id=?", params![f.user.id]).unwrap();
        drop(conn);
        assert!(complete_sync(&f.config, &f.user, &id, None, 0).is_err());
    }

    fn finish_catalog_work(f: &Fixture) {
        assert!(catalog::process_jobs(&f.config, "after-fixed-ack", 8).unwrap() > 0);
        while sync_feed::project_pending(&f.config, Some(&catalog::namespace(&f.user, "home")), 256).unwrap() > 0 {}
    }

    #[tokio::test]
    async fn fixed_ack_keeps_its_revision_after_catalog_av_and_fulltext_work() {
        for replacing in [false, true] {
            let f = fixture();
            let old = if replacing {
                initial(&f, b"original")
            } else {
                sync_catalog::reconcile(&f.config, &f.user, "home").unwrap();
                Value::Null
            };
            crate::apps::install_for_test(
                &f.config,
                "clamav",
                &crate::antivirus::fake_clamd_action("stream: OK\0", |bytes| assert_eq!(bytes, b"new body")),
            )
            .unwrap();
            let id = stage(&f, "stable-worker-ack", b"new body");
            let (file_id, revision) = before(&old);
            let (response, _) = complete_sync(&f.config, &f.user, &id, file_id, revision).unwrap();
            let namespace = catalog::namespace(&f.user, "home");
            let conn = db::open_readonly(&f.config.db).unwrap();
            assert_eq!(
                conn.query_row(
                    "SELECT COUNT(*) FROM core_events WHERE namespace=? AND operation_id=?",
                    params![namespace, format!("sync-upload:{id}")],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
                1
            );
            assert_eq!(
                conn.query_row(
                    "SELECT COUNT(*) FROM antivirus_queue WHERE namespace=? AND path='report.txt'",
                    params![namespace],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
                1
            );
            drop(conn);
            finish_catalog_work(&f);
            let mut extracted = 0;
            for _ in 0..8 {
                if crate::fulltext::process_one(&f.config, "after-fixed-ack-text").await.unwrap().is_none() {
                    break;
                }
                extracted += 1;
            }
            assert!(extracted > 0);
            assert_eq!(crate::antivirus::process_queue(&f.config, 8).await.unwrap(), 1);
            let observed = sync_catalog::object_by_path_in(&f.config, &f.user, "home", "report.txt").unwrap();
            assert_eq!(observed, response["object"], "worker notification must not create a second revision/ETag");
            assert_eq!(complete_sync(&f.config, &f.user, &id, file_id, revision).unwrap().0, response);
            assert!(crate::antivirus::open_clean_artifact(&f.config, &namespace, "report.txt").is_ok());
            let conn = db::open_readonly(&f.config.db).unwrap();
            let indexed:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM fulltext_documents d JOIN file_catalog f ON f.namespace=d.namespace AND f.path=d.path WHERE f.namespace=? AND f.path='report.txt' AND f.content_version=d.content_version)",params![namespace],|row|row.get(0)).unwrap();
            assert!(indexed, "moving the notification must preserve fulltext scheduling");
        }
    }

    #[test]
    fn crash_after_observation_keeps_the_ack_revision_when_workers_resume() {
        for replacing in [false, true] {
            let f = fixture();
            let old = if replacing {
                initial(&f, b"original")
            } else {
                sync_catalog::reconcile(&f.config, &f.user, "home").unwrap();
                Value::Null
            };
            let id = stage(&f, "observed-before-crash", b"new body");
            let (file_id, revision) = before(&old);
            let mut observed = None;
            let error = complete_with_hook(&f.config, &f.user, &id, "home", file_id, revision, |stage| {
                if stage == CompleteStage::Observed {
                    observed = Some(sync_catalog::object_by_path_in(&f.config, &f.user, "home", "report.txt")?);
                    bail!("simulated-observed-exit")
                }
                Ok(())
            })
            .unwrap_err();
            assert_eq!(error.to_string(), "simulated-observed-exit");
            reconcile_upload_sessions_on_startup(&f.config).unwrap();
            let (response, committed) = complete_sync(&f.config, &f.user, &id, file_id, revision).unwrap();
            assert!(!committed);
            assert_eq!(response["object"], observed.unwrap());
            finish_catalog_work(&f);
            assert_eq!(
                sync_catalog::object_by_path_in(&f.config, &f.user, "home", "report.txt").unwrap(),
                response["object"]
            );
            assert_eq!(fixed(&f, &id), response);
            assert_eq!(
                db::open_readonly(&f.config.db)
                    .unwrap()
                    .query_row(
                        "SELECT COUNT(*) FROM core_events WHERE namespace=? AND operation_id=?",
                        params![catalog::namespace(&f.user, "home"), format!("sync-upload:{id}")],
                        |row| row.get::<_, i64>(0)
                    )
                    .unwrap(),
                1
            );
        }
    }

    #[test]
    fn first_publication_pins_both_parents_and_never_follows_late_symlinks() {
        use std::os::unix::fs::symlink;
        let temporary = tempfile::tempdir().unwrap();
        let stage = temporary.path().join("stage");
        let destination = temporary.path().join("destination");
        let outside = temporary.path().join("outside");
        for directory in [&stage, &destination, &outside] {
            fs::create_dir(directory).unwrap();
        }
        let part = stage.join("incoming.part");
        let target = destination.join("report.txt");
        fs::write(&part, b"held incoming").unwrap();
        fs::write(outside.join("incoming.part"), b"outside sentinel").unwrap();
        let source = source(&part).unwrap();
        let prepared = FirstPublication::prepare(&source, &part, &target).unwrap();
        let held_stage = temporary.path().join("held-stage");
        let held_target = temporary.path().join("held-target");
        fs::rename(&stage, &held_stage).unwrap();
        fs::rename(&destination, &held_target).unwrap();
        symlink(&outside, &stage).unwrap();
        symlink(&outside, &destination).unwrap();
        let mut published = false;
        prepared.publish(&mut published).unwrap();
        assert!(published);
        assert_eq!(fs::read(held_target.join("report.txt")).unwrap(), b"held incoming");
        assert!(!held_stage.join("incoming.part").exists());
        assert_eq!(fs::read(outside.join("incoming.part")).unwrap(), b"outside sentinel");
        assert!(!outside.join("report.txt").exists());
        assert_eq!(
            require_current(&source.file, &source.file.metadata().unwrap(), &target).unwrap_err().to_string(),
            "sync-revision-conflict"
        );
    }
}
