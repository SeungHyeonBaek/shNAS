//! Root-switch regressions use the real signed location writer and an actual
//! authenticated account. The native binding is synthetic on a disposable FS.
use super::*;
use crate::storage_backend::native::TargetIdentity;

struct Fixture {
    _temporary: tempfile::TempDir,
    config: Config,
    user: auth::SessionUser,
    namespace: String,
    source: PathBuf,
    target: TargetIdentity,
}

fn fixture() -> Fixture {
    let (temporary, config, user) = crate::namespace_move::test_api_fixture();
    let namespace = format!("home:{}", user.id);
    let source = auth::scope_write_root(&config, &user, "home").unwrap();
    let conn = db::open_readonly(&config.db).unwrap();
    let encoded: String = conn
        .query_row(
            "SELECT target_identity_json FROM namespace_move_targets WHERE namespace=?",
            params![namespace],
            |row| row.get(0),
        )
        .unwrap();
    let target = serde_json::from_str(&encoded).unwrap();
    Fixture {
        _temporary: temporary,
        config,
        user,
        namespace,
        source,
        target,
    }
}

fn current_row(f: &Fixture, path: &str) -> (String, i64, i64, i64, i64, bool, bool) {
    db::open_readonly(&f.config.db).unwrap().query_row(
        "SELECT file_id,content_version,size,device,inode,content_pending,deleted FROM file_catalog WHERE namespace=? AND path=?",
        params![f.namespace, path],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?)),
    ).unwrap()
}

#[test]
fn exact_path_observation_cannot_adopt_a_new_sequence_for_the_retained_old_root() {
    let f = fixture();
    fs::write(f.source.join("report.txt"), b"old source bytes").unwrap();
    fs::write(
        f.target.path.join("report.txt"),
        b"targetneedle current bytes",
    )
    .unwrap();
    reconcile_namespace(&f.config, &f.namespace, &f.source).unwrap();
    // This is the root a completed managed mutation resolved before cutover.
    let retained_root = auth::scope_write_root(&f.config, &f.user, "home").unwrap();
    crate::namespace_move::test_publish_root(&f.config, &f.namespace, &f.target).unwrap();
    reconcile_namespace(&f.config, &f.namespace, &f.target.path).unwrap();
    crate::sync_feed::project_paths(&f.config, &f.namespace, &["report.txt"]).unwrap();
    let before = current_row(&f, "report.txt");
    let conn = db::open_readonly(&f.config.db).unwrap();
    let projected = crate::sync_feed::object_by_path_in(&conn, &f.namespace, "report.txt").unwrap();
    drop(conn);
    assert_eq!(
        auth::scope_write_root(&f.config, &f.user, "home").unwrap(),
        f.target.path
    );
    assert!(observe_sync_paths(&f.config, &f.namespace, &retained_root, &["report.txt"]).is_err());
    assert_eq!(current_row(&f, "report.txt"), before);
    crate::sync_feed::project_paths(&f.config, &f.namespace, &["report.txt"]).unwrap();
    let conn = db::open_readonly(&f.config.db).unwrap();
    assert_eq!(
        crate::sync_feed::object_by_path_in(&conn, &f.namespace, "report.txt").unwrap(),
        projected
    );
    assert_eq!(
        search_paths(&f.config, &f.namespace, &f.target.path, "targetneedle", 10).unwrap(),
        ["report.txt"]
    );
    // A caller that resolves the current root can still make the observation.
    observe_sync_paths(&f.config, &f.namespace, &f.target.path, &["report.txt"]).unwrap();
    assert_eq!(current_row(&f, "report.txt"), before);
}

#[test]
fn missing_directory_observation_cannot_tombstone_a_new_root_after_cutover() {
    let f = fixture();
    fs::create_dir(f.source.join("gone")).unwrap();
    fs::write(f.source.join("gone/report.txt"), b"old source bytes").unwrap();
    fs::create_dir(f.target.path.join("gone")).unwrap();
    fs::write(
        f.target.path.join("gone/report.txt"),
        b"targetneedle preserved bytes",
    )
    .unwrap();
    reconcile_namespace(&f.config, &f.namespace, &f.source).unwrap();
    fs::remove_dir_all(f.source.join("gone")).unwrap();
    // A child notification queues its now-missing parent directly, without a
    // prior parent refresh retiring that dirty row before this branch runs.
    mark_dirty(
        &f.config,
        &f.namespace,
        "gone/report.txt",
        "file.external-delete",
        None,
    )
    .unwrap();
    let owner = "root-switch-missing-directory";
    let job = jobs::claim(&f.config, "catalog.reconcile", owner, 300)
        .unwrap()
        .unwrap();
    let mut observations = 0;
    let mut expected = None;
    let result =
        process_namespace_observed(&f.config, &f.namespace, &f.source, &job, owner, || {
            observations += 1;
            if observations == 1 {
                // The source stat has returned ENOENT. Publish a signed root and
                // observe its live directory before the old worker starts its TX.
                crate::namespace_move::test_publish_root(&f.config, &f.namespace, &f.target)?;
                reconcile_namespace(&f.config, &f.namespace, &f.target.path)?;
                // Keep a new dirty generation for this directory. A mere stale
                // sequence retry would otherwise consume it using the old root.
                mark_dirty(
                    &f.config,
                    &f.namespace,
                    "gone/new-file.txt",
                    "file.created",
                    None,
                )?;
                expected = Some(current_row(&f, "gone/report.txt"));
            }
            Ok(())
        });
    assert!(result.is_err());
    assert_eq!(
        observations, 1,
        "the old worker must stop at its first publication boundary"
    );
    let expected = expected.unwrap();
    assert_eq!(current_row(&f, "gone/report.txt"), expected);
    assert!(!expected.5 && !expected.6);
    assert_eq!(
        search_paths(&f.config, &f.namespace, &f.target.path, "targetneedle", 10).unwrap(),
        ["gone/report.txt"]
    );
    assert_eq!(
        fs::read(f.target.path.join("gone/report.txt")).unwrap(),
        b"targetneedle preserved bytes"
    );
    assert_eq!(
        auth::scope_write_root(&f.config, &f.user, "home").unwrap(),
        f.target.path
    );
}
