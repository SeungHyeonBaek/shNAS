use super::super::tests::{fixture, queued, Fixture};
use super::*;

fn claimed(f: &Fixture) -> (jobs::Job, Move) {
    let receipt = queued(f);
    let job = jobs::claim(&f.config, KIND, "fixture-worker", JOB_LEASE)
        .unwrap()
        .unwrap();
    let conn = db::open(&f.config.db).unwrap();
    let row = move_record(&conn, receipt["move_id"].as_str().unwrap()).unwrap();
    (job, row)
}

#[test]
fn revoked_authority_or_stolen_job_lease_stops_before_native_policy_or_io() {
    let f = fixture();
    fs::write(f.source.path.join("original"), b"retained").unwrap();
    let (job, _) = claimed(&f);
    let conn = db::open(&f.config.db).unwrap();
    assert_eq!(
        execute(&f.config, &job, "another-worker")
            .unwrap_err()
            .to_string(),
        "namespace-move-job-lease-lost"
    );
    conn.execute(
        "UPDATE core_jobs SET lease_fence=lease_fence+1 WHERE id=?",
        params![job.id],
    )
    .unwrap();
    assert_eq!(
        execute(&f.config, &job, "fixture-worker")
            .unwrap_err()
            .to_string(),
        "namespace-move-job-lease-lost"
    );
    conn.execute(
        "UPDATE core_jobs SET lease_fence=? WHERE id=?",
        params![job.fence, job.id],
    )
    .unwrap();
    conn.execute(
        "UPDATE sessions SET revoked=1 WHERE id=?",
        params![f.user.sid],
    )
    .unwrap();
    assert_eq!(
        execute(&f.config, &job, "fixture-worker")
            .unwrap_err()
            .to_string(),
        "namespace-move-session-invalid"
    );
    conn.execute(
        "UPDATE sessions SET revoked=0 WHERE id=?",
        params![f.user.sid],
    )
    .unwrap();
    conn.execute(
        "UPDATE users SET role='user' WHERE id=?",
        params![f.user.id],
    )
    .unwrap();
    assert_eq!(
        execute(&f.config, &job, "fixture-worker")
            .unwrap_err()
            .to_string(),
        "namespace-move-admin-required"
    );
    assert_eq!(
        fs::read(f.source.path.join("original")).unwrap(),
        b"retained"
    );
    assert_eq!(fs::read_dir(&f.target.path).unwrap().count(), 0);
    assert_eq!(
        conn.query_row("SELECT count(*) FROM namespace_write_barriers", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap(),
        0
    );
}

#[test]
fn expired_worker_is_fenced_without_thawing_or_discarding_recovery_state() {
    let f = fixture();
    let (job, row) = claimed(&f);
    let conn = db::open(&f.config.db).unwrap();
    // This tests the durable recovery protocol, not a native read-only mount.
    conn.execute("UPDATE namespace_moves SET phase='frozen',source_frozen=1,lease_owner='fixture-worker',lease_generation=1,lease_until=? WHERE id=?",params![auth::now()-1,row.id]).unwrap();
    conn.execute("INSERT INTO namespace_write_barriers(namespace,move_id,source_generation,created) VALUES(?,?,0,?)",params![row.namespace,row.id,auth::now()]).unwrap();
    conn.execute(
        "UPDATE core_jobs SET lease_expires=? WHERE id=?",
        params![auth::now() - 1, job.id],
    )
    .unwrap();
    recover_expired(&f.config).unwrap();
    assert_eq!(
        job_owned(&conn, &job, "fixture-worker", &f.user.id)
            .unwrap_err()
            .to_string(),
        "namespace-move-job-lease-lost"
    );
    assert!(
        jobs::claim(&f.config, KIND, "replacement-worker", JOB_LEASE)
            .unwrap()
            .is_none()
    );
    let recovered = move_record(&conn, &row.id).unwrap();
    assert_eq!(recovered.phase, "frozen");
    assert!(recovered.source_frozen);
    assert_eq!(
        recovered.last_error,
        "namespace-move-interrupted-review-required"
    );
    assert!(namespace_root_in(&conn, &f.config, &row.namespace, true).is_err());
    assert_eq!(
        namespace_root_in(&conn, &f.config, &row.namespace, false).unwrap(),
        f.source.path
    );
    let plan = prepare(
        &f.config,
        &f.user,
        &json!({"v":1,"scope":"home","operation":"quiesce","move_id":row.id}),
    )
    .unwrap();
    assert!(enqueue(
        &f.config,
        &f.user,
        &plan["prepared"],
        "stale-or-absent-approval"
    )
    .is_err());
    assert_eq!(
        conn.query_row("SELECT count(*) FROM namespace_write_barriers", [], |r| r
            .get::<_, i64>(
            0
        ))
        .unwrap(),
        1
    );
}

#[test]
fn freeze_intent_or_a_forged_or_cross_kernel_guard_never_becomes_write_denial_evidence() {
    let f = fixture();
    let (_, mut row) = claimed(&f);
    row.source_frozen = true;
    let intent = json!({"v":1,"attempted":true,"existing_fd_denied":false,"existing_dirty_shared_mapping_denied":false,"source_root_owned_by_root":true,"kernel_release":"test-kernel"});
    row.guard = Some(signed_guard(&f.config, &row, intent).unwrap());
    assert_eq!(
        verified_guard(&f.config, &row, "test-kernel")
            .unwrap_err()
            .to_string(),
        "namespace-move-kernel-guard-unverified"
    );
    row.guard.as_mut().unwrap()["existing_fd_denied"] = json!(true);
    row.guard.as_mut().unwrap()["existing_dirty_shared_mapping_denied"] = json!(true);
    assert_eq!(
        verified_guard(&f.config, &row, "test-kernel")
            .unwrap_err()
            .to_string(),
        "namespace-move-kernel-guard-authentication-failed"
    );
    row.guard = Some(signed_guard(&f.config, &row, row.guard.clone().unwrap()).unwrap());
    verified_guard(&f.config, &row, "test-kernel").unwrap();
    assert_eq!(
        verified_guard(&f.config, &row, "different-kernel")
            .unwrap_err()
            .to_string(),
        "namespace-move-kernel-guard-unverified"
    );
    row.id = uuid::Uuid::new_v4().to_string();
    assert!(verified_guard(&f.config, &row, "test-kernel").is_err());
}

fn sealed_copy(f: &Fixture, row: &mut Move) -> Vec<(tree::Entry, tree::Fingerprint)> {
    fs::write(f.source.path.join("document"), b"verified bytes").unwrap();
    let source = tree::Root::open(&f.source.path, BackendKind::Other).unwrap();
    let target = tree::Root::open(&f.target.path, BackendKind::Other).unwrap();
    let plan = tree::scan(&source, 100, 1024, false, &mut || Ok(())).unwrap();
    tree::copy_tree(
        &source,
        &target,
        plan,
        100,
        1024,
        &mut || Ok(()),
        &mut |_| Ok(None),
    )
    .unwrap();
    let proof = tree::verify_trees(&source, &target, 100, 1024, &mut || Ok(())).unwrap();
    let target = tree::scan(&target, 100, 1024, false, &mut || Ok(())).unwrap();
    row.phase = "verified".into();
    row.manifest_sha256 = Some(proof.digest().unwrap());
    row.files = proof.files;
    row.bytes = proof.bytes;
    let entries = proof
        .entries
        .into_iter()
        .zip(target.entries)
        .map(|(source, target)| (source, target.fingerprint))
        .collect::<Vec<_>>();
    row.verification_mac = Some(verification_mac(&f.config, row, &entries).unwrap());
    entries
}
fn save_entries(conn: &Connection, row: &Move, entries: &[(tree::Entry, tree::Fingerprint)]) {
    conn.execute(
        "DELETE FROM namespace_move_entries WHERE move_id=?",
        params![row.id],
    )
    .unwrap();
    for (entry, target) in entries {
        conn.execute("INSERT INTO namespace_move_entries(move_id,relative_path,kind,source_fingerprint,target_fingerprint,metadata_json,content_sha256,bytes,phase,updated) VALUES(?,?,?,?,?,?,?,?,'verified',?)",params![row.id,entry.path,entry.kind.name(),serde_json::to_string(&entry.fingerprint).unwrap(),serde_json::to_string(target).unwrap(),serde_json::to_string(entry).unwrap(),entry.sha256,if matches!(entry.kind,tree::Kind::File|tree::Kind::Hardlink){entry.fingerprint.len as i64}else{0},auth::now()]).unwrap();
    }
}

#[test]
fn partial_or_tampered_durable_manifest_cannot_authorize_publication() {
    let f = fixture();
    let (_, mut row) = claimed(&f);
    let entries = sealed_copy(&f, &mut row);
    let conn = db::open(&f.config.db).unwrap();
    save_entries(&conn, &row, &entries);
    authenticated_entries(&conn, &f.config, &row).unwrap();
    conn.execute(
        "UPDATE namespace_move_entries SET phase='pending' WHERE move_id=? AND kind='file'",
        params![row.id],
    )
    .unwrap();
    assert_eq!(
        authenticated_entries(&conn, &f.config, &row)
            .unwrap_err()
            .to_string(),
        "namespace-move-verification-record-invalid"
    );
    save_entries(&conn, &row, &entries);
    // Keep redundant SQL columns internally consistent while changing the
    // content digest. Only authentication of the whole proof detects this.
    let mut changed = entries.clone();
    changed
        .iter_mut()
        .find(|(entry, _)| entry.kind == tree::Kind::File)
        .unwrap()
        .0
        .sha256 = Some("ba".repeat(32));
    save_entries(&conn, &row, &changed);
    assert_eq!(
        authenticated_entries(&conn, &f.config, &row)
            .unwrap_err()
            .to_string(),
        "namespace-move-verification-authentication-failed"
    );
    save_entries(&conn, &row, &entries);
    row.target.device = row.target.device.wrapping_add(1);
    assert_eq!(
        authenticated_entries(&conn, &f.config, &row)
            .unwrap_err()
            .to_string(),
        "namespace-move-verification-authentication-failed"
    );
    assert_eq!(
        fs::read(f.source.path.join("document")).unwrap(),
        b"verified bytes"
    );
    assert_eq!(
        fs::read(f.target.path.join("document")).unwrap(),
        b"verified bytes"
    );
    assert_eq!(
        conn.query_row("SELECT count(*) FROM namespace_locations", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
