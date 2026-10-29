use super::*;
use crate::storage_backend::native::MountIdentity;

pub(super) struct Fixture {
    pub _temp: tempfile::TempDir,
    pub config: Config,
    pub user: auth::SessionUser,
    pub source: TargetIdentity,
    pub target: TargetIdentity,
    pub binding: MoveBinding,
}
fn identity(path: &Path, native_id: &str) -> TargetIdentity {
    let m = fs::metadata(path).unwrap();
    TargetIdentity {
        path: path.into(),
        device: m.dev(),
        inode: m.ino(),
        mount: MountIdentity {
            mount_id: 1,
            major_minor: "0:1".into(),
            root: "/".into(),
            mountpoint: path.into(),
            filesystem: "btrfs".into(),
            source: "disposable-test-observation".into(),
            security_options: Vec::new(),
        },
        backend: BackendKind::Btrfs,
        dataset: None,
        native_id: native_id.into(),
        filesystem_id: "00000000-0000-4000-8000-000000000111".into(),
    }
}
pub(super) fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let config = Config::test(temp.path());
    db::initialize(&config).unwrap();
    let conn = db::open(&config.db).unwrap();
    conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('move-admin','moveadmin','admin','synthetic-no-password',0,'active',1)",[]).unwrap();
    conn.execute("INSERT INTO sessions(id,user_id,csrf,expires,epoch,created) VALUES('move-session','move-admin','csrf',?,0,1)",params![auth::now()+3600]).unwrap();
    let source = config.root.join("homes/move-admin");
    let target = config.root.join("move-private/data");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(&target).unwrap();
    fs::set_permissions(target.parent().unwrap(), fs::Permissions::from_mode(0o700)).unwrap();
    let source = identity(&source, "256:00000000-0000-4000-8000-000000000001");
    let target = identity(&target, "257:00000000-0000-4000-8000-000000000002");
    let endpoint = |value: &TargetIdentity| Endpoint {
        path: value.path.clone(),
        backend: value.backend,
        dataset: value.dataset.clone(),
        native_id: value.native_id.clone(),
        filesystem_id: value.filesystem_id.clone(),
    };
    let binding = MoveBinding {
        namespace: "home:move-admin".into(),
        target_id: "next".into(),
        generation: 1,
        source: endpoint(&source),
        target: endpoint(&target),
        external_exports: ExternalExports::None,
        max_bytes: 16 * 1024 * 1024,
        max_entries: 1000,
        retention_seconds: 86400,
        deadline_seconds: 600,
    };
    // Synthetic observations test the authenticated API contract only. These
    // directories remain ordinary filesystems; no test treats them as Btrfs.
    conn.execute("INSERT INTO namespace_move_targets(namespace,target_id,policy_sha256,policy_generation,contract_json,source_identity_json,target_identity_json,source_relative,target_relative,preflight_json,state,observed) VALUES(?,? ,?,1,?,?,?,?,?,?, 'ready',?)",params![binding.namespace,binding.target_id,"ab".repeat(32),serde_json::to_string(&binding).unwrap(),serde_json::to_string(&source).unwrap(),serde_json::to_string(&target).unwrap(),"homes/move-admin","move-private/data",json!({"source_generation":0,"files":0,"logical_bytes":0}).to_string(),auth::now()]).unwrap();
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("cookie", "nas_session=move-session".parse().unwrap());
    let user = auth::authenticate(
        &config,
        &headers,
        false,
        true,
        "/api/v2/admin/storage/moves",
    )
    .unwrap();
    Fixture {
        _temp: temp,
        config,
        user,
        source,
        target,
        binding,
    }
}
pub(super) fn prepared(f: &Fixture) -> Value {
    prepare(
        &f.config,
        &f.user,
        &json!({"v":1,"scope":"home","operation":"copy","target_id":"next"}),
    )
    .unwrap()
}
pub(super) fn grant(f: &Fixture, target: &str) -> String {
    let conn = db::open(&f.config.db).unwrap();
    let binding = security_stepup::binding(&conn, &f.user, "native-storage", target).unwrap();
    security_stepup::issue(&conn, &f.config, &f.user, &binding, "password").unwrap()
        ["step_up_token"]
        .as_str()
        .unwrap()
        .into()
}
pub(super) fn queued(f: &Fixture) -> Value {
    let plan = prepared(f);
    let token = grant(f, plan["target"].as_str().unwrap());
    enqueue(&f.config, &f.user, &plan["prepared"], &token).unwrap()
}

#[test]
fn immutable_review_single_use_and_namespace_capacity_are_enforced() {
    let f = fixture();
    let plan = prepared(&f);
    let token = grant(&f, plan["target"].as_str().unwrap());
    let mut changed = plan["prepared"].clone();
    changed["binding"]["max_bytes"] = json!(1);
    assert!(enqueue(&f.config, &f.user, &changed, &token).is_err());
    let queued = enqueue(&f.config, &f.user, &plan["prepared"], &token).unwrap();
    assert!(enqueue(&f.config, &f.user, &plan["prepared"], &token).is_err());
    let state = job_status(&f.config, &f.user, plan["target"].as_str().unwrap()).unwrap();
    assert_eq!(state["job_id"], queued["job_id"]);
    assert_eq!(state["move"]["phase"], "planned");
    let conn = db::open(&f.config.db).unwrap();
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM core_jobs WHERE kind='storage.move'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        conn.query_row("SELECT count(*) FROM namespace_moves", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn raw_paths_unknown_options_and_stale_observations_cannot_be_approved() {
    let f = fixture();
    for request in [
        json!({"v":1,"scope":"home","operation":"copy","target_id":"next","path":"/etc"}),
        json!({"v":2,"scope":"home","operation":"copy","target_id":"next"}),
        json!({"v":1,"scope":"home","operation":"copy","target_id":"../escape"}),
        json!({"v":1,"scope":"home","operation":"commit","target_id":"next"}),
    ] {
        assert!(prepare(&f.config, &f.user, &request).is_err());
    }
    let conn = db::open(&f.config.db).unwrap();
    conn.execute(
        "UPDATE namespace_move_targets SET observed=?",
        params![auth::now() - OBSERVATION_TTL - 1],
    )
    .unwrap();
    assert_eq!(
        prepare(
            &f.config,
            &f.user,
            &json!({"v":1,"scope":"home","operation":"copy","target_id":"next"})
        )
        .unwrap_err()
        .to_string(),
        "namespace-move-observation-stale"
    );
}

#[test]
fn current_administrator_epoch_and_session_revocation_apply_to_queued_work() {
    let f = fixture();
    let queued = queued(&f);
    let conn = db::open(&f.config.db).unwrap();
    conn.execute(
        "UPDATE sessions SET revoked=1 WHERE id=?",
        params![f.user.sid],
    )
    .unwrap();
    assert!(job_status(&f.config, &f.user, queued["job_id"].as_str().unwrap()).is_err());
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
    assert!(status(&f.config, &f.user, "home").is_err());
    conn.execute(
        "UPDATE users SET role='admin',session_epoch=1 WHERE id=?",
        params![f.user.id],
    )
    .unwrap();
    assert!(status(&f.config, &f.user, "home").is_err());
}

#[test]
fn recovery_review_uses_durable_phase_and_requires_new_action_bound_approval() {
    let f = fixture();
    let first = queued(&f);
    let conn = db::open(&f.config.db).unwrap();
    conn.execute(
        "UPDATE core_jobs SET state='failed' WHERE id=?",
        params![first["job_id"].as_str().unwrap()],
    )
    .unwrap();
    conn.execute(
        "UPDATE namespace_moves SET phase='copied' WHERE id=?",
        params![first["move_id"].as_str().unwrap()],
    )
    .unwrap();
    conn.execute(
        "UPDATE namespace_move_targets SET observed=1,state='unavailable',reason='source-in-move'",
        [],
    )
    .unwrap();
    let plan = prepare(
        &f.config,
        &f.user,
        &json!({"v":1,"scope":"home","operation":"quiesce","move_id":first["move_id"]}),
    )
    .unwrap();
    let token = grant(&f, plan["target"].as_str().unwrap());
    let mut changed = plan["prepared"].clone();
    changed["request"]["operation"] = json!("cancel");
    assert!(enqueue(&f.config, &f.user, &changed, &token).is_err());
    assert!(enqueue(&f.config, &f.user, &plan["prepared"], &token).is_ok());
}

#[test]
fn pending_sync_and_legacy_mutation_journals_block_migration_admission() {
    let f = fixture();
    let conn = db::open(&f.config.db).unwrap();
    for phase in ["prepared", "exchanged", "preserved", "blocked"] {
        conn.execute("INSERT INTO sync_replacements(upload_id,owner_id,namespace,target_path,version_id,state,payload,created,updated) VALUES('pending-sync','move-admin','home:move-admin','file','retained',?,'{}',1,1) ON CONFLICT(upload_id) DO UPDATE SET state=excluded.state",params![phase]).unwrap();
        assert_eq!(
            prepare(
                &f.config,
                &f.user,
                &json!({"v":1,"scope":"home","operation":"copy","target_id":"next"})
            )
            .unwrap_err()
            .to_string(),
            "namespace-move-pending-writer-recovery-required"
        );
    }
    conn.execute("UPDATE sync_replacements SET state='committed'", [])
        .unwrap();
    assert!(prepare(
        &f.config,
        &f.user,
        &json!({"v":1,"scope":"home","operation":"copy","target_id":"next"})
    )
    .is_ok());
    conn.execute("INSERT INTO mutation_journal(id,actor_id,scope,operation,source_path,target_path,state,created,updated) VALUES('pending-move','move-admin','home','rename','before','after','prepared',1,1)",[]).unwrap();
    assert!(prepare(
        &f.config,
        &f.user,
        &json!({"v":1,"scope":"home","operation":"copy","target_id":"next"})
    )
    .is_err());
}

#[test]
fn barrier_blocks_normal_writers_and_stale_durable_admission_but_allows_authorized_recovery() {
    let f = fixture();
    let queued = queued(&f);
    let conn = db::open(&f.config.db).unwrap();
    conn.execute("INSERT INTO namespace_write_barriers(namespace,move_id,source_generation,created) VALUES('home:move-admin',?,0,1)",params![queued["move_id"].as_str().unwrap()]).unwrap();
    assert_eq!(
        auth::scope_root_checked(&conn, &f.config, &f.user, "home", true)
            .unwrap_err()
            .to_string(),
        "namespace-move-write-barrier"
    );
    assert_eq!(
        auth::scope_root_checked(&conn, &f.config, &f.user, "home", false).unwrap(),
        f.source.path
    );
    assert_eq!(
        auth::scope_root_authorized(&conn, &f.config, &f.user, "home", true).unwrap(),
        f.source.path
    );
    assert!(conn.execute("INSERT INTO upload_sessions(id,owner_id,scope,path,name,total_bytes,state,expires,created,updated) VALUES('stale','move-admin','home','','file',1,'created',9999999999,1,1)",[]).is_err());
    assert!(conn.execute("INSERT INTO mutation_journal(id,actor_id,scope,operation,source_path,target_path,state,created,updated) VALUES('stale','move-admin','home','rename','a','b','prepared',1,1)",[]).is_err());
    for phase in ["prepared", "exchanged", "preserved", "blocked"] {
        let error=conn.execute("INSERT INTO sync_replacements(upload_id,owner_id,namespace,target_path,version_id,state,payload,created,updated) VALUES('stale-sync','move-admin','home:move-admin','file','stale-version',?,'{}',1,1)",params![phase]).unwrap_err();
        assert!(error.to_string().contains("namespace-move-write-barrier"));
    }
    conn.execute("INSERT INTO sync_replacements(upload_id,owner_id,namespace,target_path,version_id,state,payload,created,updated) VALUES('old-committed','move-admin','home:move-admin','file','old-version','committed','{}',1,1)",[]).unwrap();
    assert!(conn
        .execute(
            "UPDATE sync_replacements SET state='prepared' WHERE upload_id='old-committed'",
            []
        )
        .unwrap_err()
        .to_string()
        .contains("namespace-move-write-barrier"));
    conn.execute("UPDATE users SET session_epoch=1 WHERE id='move-admin'", [])
        .unwrap();
    assert!(auth::scope_root_authorized(&conn, &f.config, &f.user, "home", true).is_err());
}

#[test]
fn acl_only_recovery_helper_never_bypasses_a_revoked_team_grant() {
    let f = fixture();
    let conn = db::open(&f.config.db).unwrap();
    conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('folder-owner','folderowner','admin','x',0,'active',1)",[]).unwrap();
    conn.execute("INSERT INTO team_folders(id,name,storage,created_by,created) VALUES('team-a','Team A','team-a','folder-owner',1)",[]).unwrap();
    conn.execute("INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES('team-a','user','move-admin','write',1)",[]).unwrap();
    assert!(auth::scope_root_authorized(&conn, &f.config, &f.user, "team:team-a", true).is_ok());
    conn.execute("DELETE FROM folder_grants WHERE folder_id='team-a'", [])
        .unwrap();
    assert!(auth::scope_root_authorized(&conn, &f.config, &f.user, "team:team-a", true).is_err());
}

#[test]
fn signed_locations_fail_closed_on_tamper_activation_and_replaced_directory() {
    let f = fixture();
    let conn = db::open(&f.config.db).unwrap();
    let move_id = uuid::Uuid::new_v4().to_string();
    let mut value = Location {
        namespace: "home:move-admin".into(),
        generation: 1,
        relative_root: "move-private/data".into(),
        identity: f.target.clone(),
        move_id,
        state: "activating".into(),
        updated: auth::now(),
    };
    {
        let tx = conn.unchecked_transaction().unwrap();
        write_location(&tx, &f.config, &value).unwrap();
        tx.commit().unwrap();
    }
    assert_eq!(
        namespace_root_in(&conn, &f.config, &value.namespace, false)
            .unwrap_err()
            .to_string(),
        "namespace-move-activating"
    );
    value.state = "active".into();
    {
        let tx = conn.unchecked_transaction().unwrap();
        write_location(&tx, &f.config, &value).unwrap();
        tx.commit().unwrap();
    }
    assert_eq!(
        namespace_root_in(&conn, &f.config, &value.namespace, true).unwrap(),
        f.target.path
    );
    conn.execute(
        "UPDATE namespace_locations SET relative_root='homes/move-admin' WHERE namespace=?",
        params![value.namespace],
    )
    .unwrap();
    assert_eq!(
        namespace_root_in(&conn, &f.config, &value.namespace, true)
            .unwrap_err()
            .to_string(),
        "namespace-location-authentication-failed"
    );
    {
        let tx = conn.unchecked_transaction().unwrap();
        write_location(&tx, &f.config, &value).unwrap();
        tx.commit().unwrap();
    }
    fs::rename(&f.target.path, f.target.path.with_extension("retained")).unwrap();
    fs::create_dir(&f.target.path).unwrap();
    assert_eq!(
        namespace_root_in(&conn, &f.config, &value.namespace, false)
            .unwrap_err()
            .to_string(),
        "namespace-location-identity-changed"
    );
    assert!(f.source.path.exists());
}

#[test]
fn generation_change_invalidates_a_prepared_copy_and_retention_blocks_namespace_purge() {
    let f = fixture();
    let plan = prepared(&f);
    let token = grant(&f, plan["target"].as_str().unwrap());
    let conn = db::open(&f.config.db).unwrap();
    let value = Location {
        namespace: "home:move-admin".into(),
        generation: 1,
        relative_root: "move-private/data".into(),
        identity: f.target.clone(),
        move_id: uuid::Uuid::new_v4().to_string(),
        state: "active".into(),
        updated: auth::now(),
    };
    {
        let tx = conn.unchecked_transaction().unwrap();
        write_location(&tx, &f.config, &value).unwrap();
        tx.commit().unwrap();
    }
    assert!(enqueue(&f.config, &f.user, &plan["prepared"], &token).is_err());
    conn.execute("DELETE FROM namespace_locations", []).unwrap();
    let queued = enqueue(&f.config, &f.user, &plan["prepared"], &token).unwrap();
    assert_eq!(
        require_deletion_allowed(&conn, &value.namespace)
            .unwrap_err()
            .to_string(),
        "namespace-move-retention-active"
    );
    conn.execute(
        "UPDATE namespace_moves SET phase='committed',retained_until=1 WHERE id=?",
        params![queued["move_id"].as_str().unwrap()],
    )
    .unwrap();
    assert!(require_deletion_allowed(&conn, &value.namespace).is_err());
    conn.execute(
        "UPDATE namespace_moves SET phase='cancelled' WHERE id=?",
        params![queued["move_id"].as_str().unwrap()],
    )
    .unwrap();
    assert!(require_deletion_allowed(&conn, &value.namespace).is_ok());
}

#[test]
fn cross_filesystem_or_weaker_mount_restrictions_are_rejected_before_native_quota_probes() {
    let mut f = fixture();
    f.source.mount.security_options = vec!["nodev".into(), "nosuid".into()];
    assert_eq!(
        same_quota_contract(&f.source, &f.target)
            .unwrap_err()
            .to_string(),
        "namespace-move-mount-security-mismatch"
    );
    f.target.mount.security_options = f.source.mount.security_options.clone();
    f.target.filesystem_id = "another-filesystem".into();
    assert_eq!(
        same_quota_contract(&f.source, &f.target)
            .unwrap_err()
            .to_string(),
        "namespace-move-cross-filesystem-encryption-unverified"
    );
}
