use super::*;

fn nas() -> (tempfile::TempDir, Config) {
    let temp = tempfile::tempdir().unwrap();
    let config = Config::test(temp.path());
    db::initialize(&config).unwrap();
    fs::create_dir_all(config.root.join("shared")).unwrap();
    let conn = db::open(&config.db).unwrap();
    conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest) VALUES('ann','ann','user','x',1000000,'active',1,0)", []).unwrap();
    fs::create_dir_all(config.root.join("homes/ann")).unwrap();
    (temp, config)
}

fn put(config: &Config, name: &str, owned: i64, dated: i64, expires: i64) {
    fs::write(config.root.join("shared").join(name), name).unwrap();
    let conn = db::open(&config.db).unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO shared_path_owners(path,owner_id,created) VALUES(?,'ann',?)",
        params![name, owned],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO shared_expiries(path,owner_id,expires,created) VALUES(?,'ann',?,?)",
        params![name, expires, dated],
    )
    .unwrap();
}

#[test]
fn a_new_installation_cleans_up_and_one_with_files_waits_for_the_administrator() {
    let (_temp, config) = nas();
    assert!(policy(&config).unwrap().automatic);
    let conn = db::open(&config.db).unwrap();
    conn.execute("DELETE FROM settings WHERE name='retention:auto'", []).unwrap();
    db::initialize(&config).unwrap();
    assert!(!policy(&config).unwrap().automatic);
}

#[tokio::test]
async fn nothing_is_removed_while_the_clean_up_is_off() {
    let (_temp, config) = nas();
    let now = auth::now();
    put(&config, "old.txt", now - 100, now - 100, now - 10);
    let conn = db::open(&config.db).unwrap();
    conn.execute("UPDATE settings SET value='0' WHERE name='retention:auto'", []).unwrap();
    turn(&config).await.unwrap();
    assert!(config.root.join("shared/old.txt").is_file());
    let mut items = [json!({"path":"old.txt"})];
    add_dates(&config, &mut items).unwrap();
    assert_eq!(items[0], json!({"path":"old.txt"}), "a date that nothing keeps to is not shown");
    assert_eq!(preview(&config).unwrap(), json!({"trash":0,"versions":0,"shared":1}));
    conn.execute("UPDATE settings SET value='1' WHERE name='retention:auto'", []).unwrap();
    turn(&config).await.unwrap();
    assert!(!config.root.join("shared/old.txt").exists());
}

#[test]
fn a_file_in_shared_goes_to_the_trash_of_its_owner_and_can_come_back() {
    let (_temp, config) = nas();
    let (now, shared) = (auth::now(), config.root.join("shared"));
    put(&config, "old.txt", now - 100, now - 100, now - 10);
    put(&config, "later.txt", now - 100, now - 100, now + 1000);
    put(&config, "replaced.txt", now - 5, now - 100, now - 10);
    put(&config, "gone.txt", now - 100, now - 100, now - 10);
    fs::remove_file(shared.join("gone.txt")).unwrap();
    let mut items = [json!({"path":"later.txt"}), json!({"path":"other.txt"})];
    add_dates(&config, &mut items).unwrap();
    assert_eq!(items[0]["expires"], json!(now + 1000));
    assert!(items[1].get("expires").is_none());

    assert_eq!(sweep(&config).unwrap(), Swept { shared: 1, ..Swept::default() });
    assert!(!shared.join("old.txt").exists() && shared.join("later.txt").is_file());
    assert!(shared.join("replaced.txt").is_file(), "the date was for the file that was there before");
    assert_eq!(sweep(&config).unwrap(), Swept::default());

    let ann = control::sessionless_user(&config, "ann").unwrap();
    let id: String = db::open(&config.db).unwrap().query_row("SELECT id FROM trash", [], |row| row.get(0)).unwrap();
    let row = mutations::owned_trash(&config, &ann, "shared", &id).unwrap();
    mutations::restore_from_trash(&config, &ann, "shared", &shared, &row).unwrap();
    assert_eq!(fs::read(shared.join("old.txt")).unwrap(), b"old.txt");
    mutations::require_shared_owner(&config, &ann, "shared", "old.txt", false).unwrap();
    assert_eq!(sweep(&config).unwrap(), Swept::default(), "a file that was brought back stays");
}

#[test]
fn the_trash_and_the_versions_keep_to_their_limits() {
    let (_temp, config) = nas();
    let (now, home) = (auth::now(), config.root.join("homes/ann"));
    let ann = control::sessionless_user(&config, "ann").unwrap();
    for name in ["old.txt", "new.txt"] {
        fs::write(home.join(name), name).unwrap();
        mutations::move_to_trash(&config, &ann, "home", &home, &home.join(name)).unwrap();
    }
    let conn = db::open(&config.db).unwrap();
    conn.execute("UPDATE trash SET created=? WHERE path='old.txt'", [now - 31 * DAY]).unwrap();
    fs::create_dir_all(home.join(".versions")).unwrap();
    for (name, value) in [("trash_days", 30), ("version_keep", 2), ("version_days", 90)] {
        conn.execute("INSERT INTO settings(name,value) VALUES('retention:'||?,?)", params![name, value.to_string()])
            .unwrap();
    }
    for (id, path, age) in [("a", "one.txt", 1), ("b", "one.txt", 2), ("c", "one.txt", 3), ("d", "two.txt", 91)] {
        let storage = format!(".versions/{id}");
        fs::write(home.join(&storage), id).unwrap();
        conn.execute(
            "INSERT INTO versions(id,owner_id,scope,path,storage,size,created) VALUES(?,'ann','home',?,?,1,?)",
            params![id, path, storage, now - age * DAY],
        )
        .unwrap();
    }
    assert_eq!(preview(&config).unwrap(), json!({"trash":1,"versions":2,"shared":0}));
    assert_eq!(sweep(&config).unwrap(), Swept { trash: 1, versions: 2, ..Swept::default() });
    let left: String = conn
        .query_row("SELECT group_concat(id,'') FROM (SELECT id FROM versions ORDER BY id)", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, "ab");
    assert!(!home.join(".versions/c").exists() && home.join(".versions/a").is_file());
    let left: String = conn.query_row("SELECT group_concat(path) FROM trash", [], |row| row.get(0)).unwrap();
    assert_eq!(left, "new.txt");
}
