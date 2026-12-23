use super::*;

fn fixture() -> (tempfile::TempDir, Config, PathBuf) {
    let temporary = tempfile::tempdir().unwrap();
    let config = Config::test(temporary.path());
    db::initialize(&config).unwrap();
    let conn = db::open(&config.db).unwrap();
    for owner in ["rename-one", "rename-two"] {
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,'user','synthetic-fixture',104857600,'active',1)", params![owner, owner]).unwrap();
    }
    let root = config.root.join("homes/rename-one");
    fs::create_dir_all(&root).unwrap();
    (temporary, config, root)
}

fn identity(config: &Config, namespace: &str, path: &str) -> (String, i64, bool) {
    db::open_readonly(&config.db)
        .unwrap()
        .query_row(
            "SELECT file_id,content_version,deleted FROM file_catalog WHERE namespace=? AND path=?",
            params![namespace, path],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
}

fn refresh(config: &Config, root: &Path) {
    // Force observation even on filesystems with coarse directory timestamps.
    db::open(&config.db)
        .unwrap()
        .execute("UPDATE catalog_directories SET last_scan=0 WHERE namespace='home:rename-one' AND path='.'", [])
        .unwrap();
    refresh_directory(config, "home:rename-one", root, root).unwrap();
}

#[test]
fn unique_rename_destination_preserves_the_tombstoned_file_identity() {
    let (_temporary, config, root) = fixture();
    fs::write(root.join("before.bin"), b"same inode after rename").unwrap();
    refresh(&config, &root);
    let original = identity(&config, "home:rename-one", "before.bin");

    fs::rename(root.join("before.bin"), root.join("after.bin")).unwrap();
    refresh(&config, &root);
    let renamed = identity(&config, "home:rename-one", "after.bin");
    assert_eq!(renamed.0, original.0);
    assert!(renamed.1 > original.1);
    assert!(!renamed.2);
    assert!(identity(&config, "home:rename-one", "before.bin").2);
}

#[test]
fn ambiguous_new_hardlinks_do_not_choose_a_tombstoned_identity() {
    let (_temporary, config, root) = fixture();
    fs::write(root.join("before.bin"), b"two possible rename destinations").unwrap();
    refresh(&config, &root);
    let original = identity(&config, "home:rename-one", "before.bin").0;

    fs::rename(root.join("before.bin"), root.join("first.bin")).unwrap();
    fs::hard_link(root.join("first.bin"), root.join("second.bin")).unwrap();
    refresh(&config, &root);
    let first = identity(&config, "home:rename-one", "first.bin");
    let second = identity(&config, "home:rename-one", "second.bin");
    assert!(!first.0.is_empty() && !second.0.is_empty());
    assert_ne!(first.0, second.0);
    assert_ne!(first.0, original);
    assert_ne!(second.0, original);
    assert!(!first.2 && !second.2);
    assert!(identity(&config, "home:rename-one", "before.bin").2);
}

#[test]
fn a_new_hardlink_does_not_borrow_an_existing_live_path_identity() {
    let (_temporary, config, root) = fixture();
    fs::write(root.join("existing.bin"), b"live hardlink source").unwrap();
    refresh(&config, &root);
    let original = identity(&config, "home:rename-one", "existing.bin").0;

    fs::hard_link(root.join("existing.bin"), root.join("alias.bin")).unwrap();
    refresh(&config, &root);
    assert_eq!(identity(&config, "home:rename-one", "existing.bin").0, original);
    assert_ne!(identity(&config, "home:rename-one", "alias.bin").0, original);
}

fn seed_legacy(config: &Config, root: &Path) {
    let row = entry(&root.join("same.bin"), root, false).unwrap();
    db::open(&config.db).unwrap().execute(
        "INSERT INTO sync_objects(owner_id,scope,file_id,path,revision,size,mtime_ns,ctime_ns,device,inode,deleted,updated) VALUES('rename-one','home','legacy-stable-identity','same.bin',7,?,?,?,?,?,0,1)",
        params![row.size as i64, row.modified_ns, row.ctime_ns, row.device as i64, row.inode as i64],
    ).unwrap();
}

fn observe(config: &Config, namespace: &str, root: &Path, full: bool) {
    if full {
        reconcile_namespace(config, namespace, root).unwrap();
    } else {
        refresh_directory(config, namespace, root, root).unwrap();
    }
}

#[test]
fn home_legacy_identity_is_reused_by_directory_and_full_observation() {
    for full in [false, true] {
        let (_temporary, config, root) = fixture();
        fs::write(root.join("same.bin"), b"legacy source").unwrap();
        seed_legacy(&config, &root);
        observe(&config, "home:rename-one", &root, full);
        assert_eq!(identity(&config, "home:rename-one", "same.bin").0, "legacy-stable-identity");
    }
}

#[test]
fn legacy_identity_does_not_cross_user_or_shared_namespace() {
    for full in [false, true] {
        let (_temporary, config, root) = fixture();
        fs::write(root.join("same.bin"), b"legacy source").unwrap();
        seed_legacy(&config, &root);
        for (namespace, other_root) in
            [("home:rename-two", config.root.join("homes/rename-two")), ("shared", config.root.join("shared"))]
        {
            fs::create_dir_all(&other_root).unwrap();
            fs::write(other_root.join("same.bin"), b"different principal").unwrap();
            observe(&config, namespace, &other_root, full);
            let current = identity(&config, namespace, "same.bin");
            assert!(!current.0.is_empty());
            assert_ne!(current.0, "legacy-stable-identity");
            assert!(!current.2);
        }
    }
}
