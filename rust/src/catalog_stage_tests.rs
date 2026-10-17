use super::*;

fn roots() -> (tempfile::TempDir, Config, PathBuf, PathBuf) {
    let temporary = tempfile::tempdir().unwrap();
    let config = Config::test(temporary.path());
    db::initialize(&config).unwrap();
    let conn = db::open(&config.db).unwrap();
    for id in ["stage-one", "stage-two"] {
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,'user','synthetic-fixture',0,'active',1)", params![id, id]).unwrap();
    }
    let first = config.root.join("homes/stage-one");
    let second = config.root.join("homes/stage-two");
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    fs::write(first.join("one.txt"), b"first namespace private text").unwrap();
    fs::write(second.join("two.txt"), b"second namespace private text").unwrap();
    (temporary, config, first, second)
}

fn assert_clean(conn: &rusqlite::Connection) {
    let shadows: i64 = conn.query_row("SELECT count(*) FROM sqlite_temp_master WHERE name IN ('catalog_stage','catalog_term_stage','catalog_dir_stage','catalog_changed','catalog_affected','catalog_stage_parent_idx')", [], |row| row.get(0)).unwrap();
    assert_eq!(
        shadows, 0,
        "no namespace rows may remain in a pooled connection"
    );
    assert_eq!(
        conn.query_row("SELECT marker FROM keep_this_temp", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "unrelated"
    );
    assert!(conn.is_autocommit());
}

#[test]
fn one_real_connection_reconciles_multiple_namespaces_without_reusing_shadow_rows() {
    let (_temporary, config, first, second) = roots();
    let mut conn = db::open(&config.db).unwrap();
    conn.pragma_update(None, "temp_store", "FILE").unwrap();
    conn.execute_batch("CREATE TEMP TABLE keep_this_temp(marker TEXT); INSERT INTO keep_this_temp VALUES('unrelated'); CREATE TEMP TABLE catalog_stage(stale_private_path TEXT); INSERT INTO catalog_stage VALUES('previous-namespace-secret');").unwrap();
    // The normal test build disables the connection pool. Explicitly reusing
    // this exact connection exercises the production failure, including a
    // shadow left by an older process implementation.
    assert_eq!(
        reconcile_namespace_reusing(
            &mut conn,
            &config,
            "home:stage-one",
            &first,
            None,
            || Ok(())
        )
        .unwrap(),
        1
    );
    assert_clean(&conn);
    assert_eq!(
        reconcile_namespace_reusing(&mut conn, &config, "home:stage-two", &second, None, || Ok(
            ()
        ))
        .unwrap(),
        1
    );
    assert_clean(&conn);
    let rows = conn
        .prepare("SELECT namespace,path FROM file_catalog WHERE deleted=0 ORDER BY namespace,path")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        rows,
        [
            ("home:stage-one".into(), "one.txt".into()),
            ("home:stage-two".into(), "two.txt".into())
        ]
    );
}

#[test]
fn failed_and_unwound_scans_leave_the_same_connection_ready_for_a_clean_retry() {
    let (_temporary, config, first, second) = roots();
    let mut conn = db::open(&config.db).unwrap();
    conn.pragma_update(None, "temp_store", "FILE").unwrap();
    conn.execute_batch("CREATE TEMP TABLE keep_this_temp(marker TEXT); INSERT INTO keep_this_temp VALUES('unrelated');").unwrap();
    let failure =
        reconcile_namespace_reusing(&mut conn, &config, "home:stage-one", &first, None, || {
            bail!("synthetic-observation-stop")
        })
        .unwrap_err();
    assert_eq!(failure.to_string(), "synthetic-observation-stop");
    assert_clean(&conn);
    assert_eq!(
        conn.query_row("SELECT count(*) FROM file_catalog", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = reconcile_namespace_reusing(
            &mut conn,
            &config,
            "home:stage-two",
            &second,
            None,
            || panic!("synthetic stage unwind"),
        );
    }));
    assert!(unwound.is_err());
    assert_clean(&conn);
    assert_eq!(
        conn.query_row("SELECT count(*) FROM file_catalog", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        reconcile_namespace_reusing(
            &mut conn,
            &config,
            "home:stage-one",
            &first,
            None,
            || Ok(())
        )
        .unwrap(),
        1
    );
    assert_eq!(
        reconcile_namespace_reusing(&mut conn, &config, "home:stage-two", &second, None, || Ok(
            ()
        ))
        .unwrap(),
        1
    );
    assert_clean(&conn);
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM file_catalog WHERE deleted=0",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
}
