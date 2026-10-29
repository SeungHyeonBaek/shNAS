use super::*;
use crate::{control, files, mutations, snapshots};
use axum::{
    body::to_bytes,
    http::{HeaderMap, StatusCode},
    response::Response,
};
use std::collections::HashMap;

fn headers(user: &auth::SessionUser) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        "cookie",
        format!("nas_session={}", user.sid).parse().unwrap(),
    );
    headers.insert("x-csrf-token", user.csrf.parse().unwrap());
    headers
}
async fn body(response: Response) -> Value {
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

#[test]
fn mapped_home_drives_backup_restore_mutation_and_quota_display() {
    let f = tests::fixture();
    let conn = db::open(&f.config.db).unwrap();
    conn.execute(
        "UPDATE users SET quota_bytes=1048576 WHERE id=?",
        params![f.user.id],
    )
    .unwrap();
    fs::write(f.source.path.join("payload"), b"old").unwrap();
    fs::write(f.target.path.join("payload"), b"current-data").unwrap();
    test_publish_root(&f.config, &f.binding.namespace, &f.target).unwrap();
    assert_eq!(
        snapshots::backup_scope_root(&f.config, &f.user.id, "home").unwrap(),
        f.target.path
    );
    assert_eq!(
        snapshots::restore_scope_root(&f.config, &f.user.id, "home").unwrap(),
        f.target.path
    );
    assert!(files::display_namespace_usage(&f.config, &f.binding.namespace)["bytes"].is_null());
    files::process_usage_observations(&f.config, "move-usage-fixture", 4).unwrap();
    assert_eq!(
        files::display_namespace_usage(&f.config, &f.binding.namespace)["bytes"],
        12
    );
    assert_eq!(
        files::capabilities_me(&f.config, &f.user).unwrap()["user"]["usage_bytes"],
        12
    );
    assert_eq!(
        mutations::check_quota(&f.config, Some(&f.user.id), &f.source.path, "home", 1)
            .unwrap_err()
            .to_string(),
        "namespace-location-changed"
    );
    let reservation =
        mutations::check_quota(&f.config, Some(&f.user.id), &f.target.path, "home", 1).unwrap();
    mutations::release_quota(&f.config, reservation.as_deref());
    let journal = mutations::prepare_mutation(
        &f.config,
        &f.user,
        "home",
        "rename",
        "payload",
        "renamed",
        &f.target.path,
    )
    .unwrap();
    fs::rename(f.target.path.join("payload"), f.target.path.join("renamed")).unwrap();
    mutations::finalize_mutation(&f.config, &journal).unwrap();
    assert_eq!(
        conn.query_row(
            "SELECT state FROM mutation_journal WHERE id=?",
            params![journal],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "committed"
    );
    assert_eq!(fs::read(f.source.path.join("payload")).unwrap(), b"old");
    assert_eq!(
        fs::read(f.target.path.join("renamed")).unwrap(),
        b"current-data"
    );
    // A scheduled backup retains its established owner-state policy. Requiring
    // an interactive login would suspend protection during a password change.
    conn.execute(
        "UPDATE users SET state='password_change_required',must_change_password=1 WHERE id=?",
        params![f.user.id],
    )
    .unwrap();
    assert_eq!(
        snapshots::backup_scope_root(&f.config, &f.user.id, "home").unwrap(),
        f.target.path
    );
}

#[test]
fn a_frozen_namespace_allows_backup_reads_but_denies_restore_and_quota_writes() {
    let f = tests::fixture();
    let queued = tests::queued(&f);
    let conn = db::open(&f.config.db).unwrap();
    conn.execute("INSERT INTO namespace_write_barriers(namespace,move_id,source_generation,created) VALUES(?,?,0,1)", params![f.binding.namespace, queued["move_id"].as_str().unwrap()]).unwrap();
    assert_eq!(
        snapshots::backup_scope_root(&f.config, &f.user.id, "home").unwrap(),
        f.source.path
    );
    assert_eq!(
        snapshots::restore_scope_root(&f.config, &f.user.id, "home")
            .unwrap_err()
            .to_string(),
        "namespace-move-write-barrier"
    );
    assert_eq!(
        mutations::check_quota(&f.config, Some(&f.user.id), &f.source.path, "home", 1)
            .unwrap_err()
            .to_string(),
        "namespace-move-write-barrier"
    );
    assert_eq!(
        conn.query_row("SELECT count(*) FROM quota_reservations", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn a_walk_of_the_retained_source_cannot_publish_after_the_root_switch() {
    let f = tests::fixture();
    fs::write(f.source.path.join("note.txt"), b"retained secret needle").unwrap();
    fs::write(f.target.path.join("note.txt"), b"current destination").unwrap();
    crate::catalog::reconcile_namespace(&f.config, &f.binding.namespace, &f.source.path).unwrap();
    let conn = db::open_readonly(&f.config.db).unwrap();
    let old_version: i64 = conn
        .query_row(
            "SELECT content_version FROM file_catalog WHERE namespace=? AND path='note.txt'",
            params![f.binding.namespace],
            |row| row.get(0),
        )
        .unwrap();
    let old_generation: i64 = conn
        .query_row(
            "SELECT generation FROM catalog_directories WHERE namespace=? AND path='.'",
            params![f.binding.namespace],
            |row| row.get(0),
        )
        .unwrap();
    let error = crate::catalog::reconcile_namespace_observed(
        &f.config,
        &f.binding.namespace,
        &f.source.path,
        None,
        || test_publish_root(&f.config, &f.binding.namespace, &f.target),
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "catalog-observation-changed");
    let (pending, version): (bool, i64) = conn.query_row("SELECT content_pending,content_version FROM file_catalog WHERE namespace=? AND path='note.txt'", params![f.binding.namespace], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
    assert!(pending);
    assert_eq!(version, old_version + 1);
    let new_generation: i64 = conn
        .query_row(
            "SELECT generation FROM catalog_directories WHERE namespace=? AND path='.'",
            params![f.binding.namespace],
            |row| row.get(0),
        )
        .unwrap();
    assert!(new_generation > old_generation);
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM fulltext_documents WHERE namespace=?",
            params![f.binding.namespace],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert!(
        crate::fulltext::search(&f.config, &f.binding.namespace, "needle", 10)
            .unwrap()
            .is_empty()
    );
    let current = namespace_root_in(&conn, &f.config, &f.binding.namespace, false).unwrap();
    crate::catalog::reconcile_namespace(&f.config, &f.binding.namespace, &current).unwrap();
    let catalog_device: i64 = conn
        .query_row(
            "SELECT device FROM file_catalog WHERE namespace=? AND path='note.txt'",
            params![f.binding.namespace],
            |row| row.get(0),
        )
        .unwrap();
    let catalog_inode: i64 = conn
        .query_row(
            "SELECT inode FROM file_catalog WHERE namespace=? AND path='note.txt'",
            params![f.binding.namespace],
            |row| row.get(0),
        )
        .unwrap();
    let target = fs::metadata(f.target.path.join("note.txt")).unwrap();
    assert_eq!(catalog_device, target.dev() as i64);
    assert_eq!(catalog_inode, target.ino() as i64);
    assert_eq!(
        fs::read(f.source.path.join("note.txt")).unwrap(),
        b"retained secret needle"
    );
}

#[tokio::test]
async fn retention_respects_the_barrier_and_only_removes_versions_from_the_current_root() {
    let f = tests::fixture();
    let queued = tests::queued(&f);
    let conn = db::open(&f.config.db).unwrap();
    conn.execute("INSERT INTO settings(name,value) VALUES('retention:version_days','1') ON CONFLICT(name) DO UPDATE SET value=excluded.value", []).unwrap();
    for root in [&f.source.path, &f.target.path] {
        fs::create_dir(root.join(".versions")).unwrap();
        fs::write(root.join(".versions/old-version"), b"preserved history").unwrap();
    }
    conn.execute("INSERT INTO versions(id,path,storage,size,created,owner_id,scope,original_name) VALUES('old-version','note.txt','.versions/old-version',17,1,'move-admin','home','note.txt')", []).unwrap();
    conn.execute("INSERT INTO namespace_write_barriers(namespace,move_id,source_generation,created) VALUES(?,?,0,1)", params![f.binding.namespace, queued["move_id"].as_str().unwrap()]).unwrap();
    let response = control::post(
        &f.config,
        &headers(&f.user),
        "/api/v2/admin/retention/run",
        &json!({}),
        "127.0.0.1".parse().unwrap(),
    );
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body(response).await["versions_removed"], 0);
    assert!(f.source.path.join(".versions/old-version").is_file());
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM versions WHERE id='old-version'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    test_publish_root(&f.config, &f.binding.namespace, &f.target).unwrap();
    conn.execute(
        "DELETE FROM namespace_write_barriers WHERE namespace=?",
        params![f.binding.namespace],
    )
    .unwrap();
    let response = control::post(
        &f.config,
        &headers(&f.user),
        "/api/v2/admin/retention/run",
        &json!({}),
        "127.0.0.1".parse().unwrap(),
    );
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body(response).await["versions_removed"], 1);
    assert!(!f.target.path.join(".versions/old-version").exists());
    assert_eq!(
        fs::read(f.source.path.join(".versions/old-version")).unwrap(),
        b"preserved history"
    );
}

#[test]
fn an_incremental_retry_never_treats_a_retained_root_as_a_new_observation() {
    let f = tests::fixture();
    fs::write(f.source.path.join("note.txt"), b"retained obsolete content").unwrap();
    fs::write(
        f.target.path.join("note.txt"),
        b"current destination content",
    )
    .unwrap();
    crate::catalog::reconcile_namespace(&f.config, &f.binding.namespace, &f.source.path).unwrap();
    crate::catalog::mark_dirty(&f.config, &f.binding.namespace, ".", "test.reobserve", None)
        .unwrap();
    let mut observations = 0;
    let error = crate::catalog::refresh_directory_observed(
        &f.config,
        &f.binding.namespace,
        &f.source.path,
        &f.source.path,
        || {
            observations += 1;
            if observations == 1 {
                test_publish_root(&f.config, &f.binding.namespace, &f.target)?;
                crate::catalog::reconcile_namespace(
                    &f.config,
                    &f.binding.namespace,
                    &f.target.path,
                )?;
            }
            Ok(())
        },
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "namespace-location-changed");
    assert_eq!(
        observations, 1,
        "the old physical root must not be retried under a new sequence"
    );
    let conn = db::open_readonly(&f.config.db).unwrap();
    let inode: i64 = conn.query_row("SELECT inode FROM file_catalog WHERE namespace=? AND path='note.txt' AND deleted=0 AND content_pending=0", params![f.binding.namespace], |row| row.get(0)).unwrap();
    assert_eq!(
        inode,
        fs::metadata(f.target.path.join("note.txt")).unwrap().ino() as i64
    );
    // A worker that captured the old root but starts only after the switch
    // cannot adopt the new sequence and publish the retained tree either.
    assert_eq!(
        crate::catalog::reconcile_namespace(&f.config, &f.binding.namespace, &f.source.path)
            .unwrap_err()
            .to_string(),
        "namespace-location-changed"
    );
    assert_eq!(
        crate::catalog::refresh_directory(
            &f.config,
            &f.binding.namespace,
            &f.source.path,
            &f.source.path
        )
        .unwrap_err()
        .to_string(),
        "namespace-location-changed"
    );
    assert_eq!(
        fs::read(f.source.path.join("note.txt")).unwrap(),
        b"retained obsolete content"
    );
}

#[tokio::test]
async fn user_and_team_purge_cannot_remove_a_retained_namespace_even_when_forced() {
    let f = tests::fixture();
    tests::queued(&f);
    let conn = db::open(&f.config.db).unwrap();
    conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('purge-admin','purgeadmin','admin','x',0,'active',1)", []).unwrap();
    conn.execute("INSERT INTO sessions(id,user_id,csrf,expires,epoch,created) VALUES('purge-session','purge-admin','purge-csrf',?,0,1)", params![auth::now()+3600]).unwrap();
    let mut admin_headers = HeaderMap::new();
    admin_headers.insert("cookie", "nas_session=purge-session".parse().unwrap());
    admin_headers.insert("x-csrf-token", "purge-csrf".parse().unwrap());
    let response = control::delete(
        &f.config,
        &admin_headers,
        "/api/v2/admin/users/move-admin/purge",
        &HashMap::new(),
    );
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        body(response).await["error"]["code"],
        "namespace-move-retention-active"
    );
    assert!(f.source.path.is_dir());
    assert!(conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM users WHERE id='move-admin')",
            [],
            |row| row.get::<_, bool>(0)
        )
        .unwrap());

    conn.execute("INSERT INTO team_folders(id,name,storage,created_by,created) VALUES('moved-team','Moved team','moved-team','move-admin',1)", []).unwrap();
    let legacy = f.config.root.join("teams/moved-team");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("retained"), b"team source").unwrap();
    let mut target = f.target.clone();
    target.path = f.config.root.join("team-destination/data");
    fs::create_dir_all(&target.path).unwrap();
    fs::write(target.path.join("current"), b"team destination").unwrap();
    let metadata = fs::metadata(&target.path).unwrap();
    target.device = metadata.dev();
    target.inode = metadata.ino();
    test_publish_root(&f.config, "team:moved-team", &target).unwrap();
    let response = control::get(
        &f.config,
        &headers(&f.user),
        "/api/v2/folders",
        &HashMap::new(),
    );
    assert_eq!(response.status(), StatusCode::OK);
    let _ = body(response).await;
    let query = [("force".into(), "true".into())].into_iter().collect();
    let response = control::delete(
        &f.config,
        &headers(&f.user),
        "/api/v2/folders/moved-team",
        &query,
    );
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        body(response).await["error"]["code"],
        "namespace-move-retention-active"
    );
    assert_eq!(fs::read(legacy.join("retained")).unwrap(), b"team source");
    assert_eq!(
        fs::read(target.path.join("current")).unwrap(),
        b"team destination"
    );
}
