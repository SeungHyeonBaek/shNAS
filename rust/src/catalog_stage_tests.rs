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

#[cfg(target_os = "linux")]
fn open_disk_temps() -> std::collections::HashSet<(u64, u64)> {
    fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let target = fs::read_link(&path).ok()?;
            let name = target.file_name()?.to_str()?;
            let metadata = fs::metadata(path).ok()?;
            // SQLite 3.54+ opens temp files with O_TMPFILE on Linux; those are
            // anonymous inodes that /proc shows as "#<inode> (deleted)".
            let anonymous = name
                .strip_prefix('#')
                .and_then(|rest| rest.strip_suffix(" (deleted)"))
                .is_some_and(|inode| inode == metadata.ino().to_string());
            if !name.starts_with("etilqs_") && !anonymous {
                return None;
            }
            (metadata.is_file() && metadata.blocks() > 0)
                .then_some((metadata.dev(), metadata.ino()))
        })
        .collect()
}

#[test]
fn disk_temp_batch_allows_main_writer_and_immediate_control_blocks_it() {
    let (_temporary, config, _first, _second) = roots();
    let mut conn = db::open(&config.db).unwrap();
    conn.pragma_update(None, "temp_store", "FILE").unwrap();
    conn.pragma_update(Some("temp"), "cache_size", 8).unwrap();
    #[cfg(target_os = "linux")]
    let before = open_disk_temps();
    conn.execute_batch(CATALOG_STAGE_CREATE).unwrap();
    let mut other = db::open(&config.db).unwrap();
    other
        .busy_timeout(std::time::Duration::from_millis(100))
        .unwrap();
    {
        let mut batch = CatalogStageBatch::new(&mut conn).unwrap();
        let token = "private-temp-data".repeat(16_384);
        batch
            .insert(
                CatalogStageInsert::Term,
                params![token, "large.txt"],
                token.len() + 9,
            )
            .unwrap();
        assert!(!batch.conn.is_autocommit());
        batch.conn.cache_flush().unwrap();
        assert!(
            batch
                .conn
                .query_row("PRAGMA temp.page_count", [], |row| row.get::<_, i64>(0))
                .unwrap()
                > 8
        );
        #[cfg(target_os = "linux")]
        assert!(
            !open_disk_temps()
                .difference(&before)
                .collect::<Vec<_>>()
                .is_empty(),
            "the open TEMP transaction must spill to an actual disk-backed SQLite file"
        );
        let transaction = other
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        transaction
            .execute(
                "INSERT INTO settings(name,value) VALUES('temp-batch-main-writer','committed')",
                [],
            )
            .unwrap();
        transaction.commit().unwrap();
        assert!(
            !batch.conn.is_autocommit(),
            "main commit must succeed while the TEMP writer is still open"
        );
        batch.finish().unwrap();
    }
    assert_eq!(
        conn.query_row(
            "SELECT value FROM settings WHERE name='temp-batch-main-writer'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "committed"
    );
    let reserved = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let blocked = other.execute("INSERT INTO settings(name,value) VALUES('temp-batch-positive-control','must-not-commit')", []).unwrap_err();
    assert!(
        matches!(blocked, rusqlite::Error::SqliteFailure(code, _) if code.code == rusqlite::ErrorCode::DatabaseBusy)
    );
    reserved.rollback().unwrap();
    assert_eq!(
        other
            .query_row(
                "SELECT count(*) FROM settings WHERE name='temp-batch-positive-control'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}

#[test]
fn term_statements_rotate_a_batch_and_rollback_only_the_uncommitted_tail() {
    let (_temporary, config, _first, _second) = roots();
    let mut conn = db::open(&config.db).unwrap();
    conn.execute_batch(CATALOG_STAGE_CREATE).unwrap();
    {
        let mut batch = CatalogStageBatch::new(&mut conn).unwrap();
        for index in 0..CATALOG_STAGE_BATCH_STATEMENTS {
            // Isolate the statement bound from the separately cooperative clock.
            batch.started = std::time::Instant::now();
            let token = format!("term-{index}");
            batch
                .insert(
                    CatalogStageInsert::Term,
                    params![token, "one-path"],
                    token.len() + 8,
                )
                .unwrap();
        }
        assert!(
            batch.conn.is_autocommit(),
            "1024 term INSERTs must commit even when they belong to one path"
        );
        batch
            .insert(
                CatalogStageInsert::Term,
                params!["abandoned-tail", "one-path"],
                22,
            )
            .unwrap();
        assert!(!batch.conn.is_autocommit());
    }
    assert!(conn.is_autocommit());
    assert_eq!(
        conn.query_row("SELECT count(*) FROM temp.catalog_term_stage", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap(),
        i64::try_from(CATALOG_STAGE_BATCH_STATEMENTS).unwrap()
    );
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM temp.catalog_term_stage WHERE token='abandoned-tail'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn open_batch_errors_and_unwinds_clear_committed_shadows_before_connection_reuse() {
    let (_temporary, config, first, second) = roots();
    let mut conn = db::open(&config.db).unwrap();
    conn.pragma_update(None, "temp_store", "FILE").unwrap();
    conn.execute_batch("CREATE TEMP TABLE keep_this_temp(marker TEXT); INSERT INTO keep_this_temp VALUES('unrelated');").unwrap();
    for panic in [false, true] {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
            let mut stage = CatalogStage {
                conn: &mut conn,
                clean: false,
            };
            stage.clear()?;
            stage.clean = false;
            stage.conn.execute_batch(CATALOG_STAGE_CREATE)?;
            let mut batch = CatalogStageBatch::new(stage.conn)?;
            for index in 0..CATALOG_STAGE_BATCH_STATEMENTS {
                let token = format!("previous-namespace-{index}");
                batch.insert(
                    CatalogStageInsert::Term,
                    params![token, "private-path"],
                    token.len() + 12,
                )?;
            }
            batch.finish()?;
            batch.insert(
                CatalogStageInsert::Directory,
                params!["duplicate", 1, 1, 1, 1],
                41,
            )?;
            assert!(!batch.conn.is_autocommit());
            if panic {
                panic!("synthetic unwind with an open TEMP batch");
            }
            // A real SQLite uniqueness failure occurs inside the live batch.
            batch.insert(
                CatalogStageInsert::Directory,
                params!["duplicate", 2, 2, 2, 2],
                41,
            )?;
            Ok(())
        }));
        if panic {
            assert!(result.is_err());
        } else {
            assert!(result.unwrap().is_err());
        }
        assert_clean(&conn);
        assert_eq!(
            conn.query_row("SELECT count(*) FROM file_catalog", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    reconcile_namespace_reusing(
        &mut conn,
        &config,
        "home:stage-one",
        &first,
        None,
        || Ok(()),
    )
    .unwrap();
    reconcile_namespace_reusing(&mut conn, &config, "home:stage-two", &second, None, || {
        Ok(())
    })
    .unwrap();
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
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM catalog_terms WHERE token LIKE 'previous-namespace-%'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn batched_observation_rejects_newer_sequence_and_signed_root_publication() {
    for change_root in [false, true] {
        let (_temporary, config, first, second) = roots();
        // Enough actual source terms to cross the statement bound before the
        // existing final observation hook runs. The source is never published.
        let body = (0..250)
            .map(|index| format!("needle{index} "))
            .collect::<String>();
        for index in 0..5 {
            fs::write(first.join(format!("batch-{index}.txt")), &body).unwrap();
        }
        let mut conn = db::open(&config.db).unwrap();
        conn.pragma_update(None, "temp_store", "FILE").unwrap();
        conn.execute_batch("CREATE TEMP TABLE keep_this_temp(marker TEXT); INSERT INTO keep_this_temp VALUES('unrelated');").unwrap();
        let error =
            reconcile_namespace_reusing(&mut conn, &config, "home:stage-one", &first, None, || {
                if !change_root {
                    return mark_dirty(&config, "home:stage-one", "one.txt", "file.updated", None);
                }
                let metadata = fs::metadata(&second)?;
                let target = crate::storage_backend::native::TargetIdentity {
                    path: second.clone(),
                    device: metadata.dev(),
                    inode: metadata.ino(),
                    mount: crate::storage_backend::native::MountIdentity {
                        mount_id: 1,
                        major_minor: "0:1".into(),
                        root: "/".into(),
                        mountpoint: second.clone(),
                        filesystem: "btrfs".into(),
                        source: "synthetic-root-switch-only".into(),
                        security_options: Vec::new(),
                    },
                    backend: crate::storage_backend::BackendKind::Btrfs,
                    dataset: None,
                    native_id: "257:00000000-0000-4000-8000-000000000002".into(),
                    filesystem_id: "00000000-0000-4000-8000-000000000111".into(),
                };
                // The existing helper signs through the real location writer; this
                // ordinary-directory fixture does not certify a native backend.
                crate::namespace_move::test_publish_root(&config, "home:stage-one", &target)
            })
            .unwrap_err();
        assert_eq!(error.to_string(), "catalog-observation-changed");
        assert_clean(&conn);
        assert_eq!(
            conn.query_row("SELECT count(*) FROM file_catalog", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM catalog_terms", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        reconcile_namespace_reusing(&mut conn, &config, "home:stage-two", &second, None, || {
            Ok(())
        })
        .unwrap();
        assert_clean(&conn);
        assert_eq!(
            conn.query_row("SELECT path FROM file_catalog WHERE deleted=0", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap(),
            "two.txt"
        );
    }
}
