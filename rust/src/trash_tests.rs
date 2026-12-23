//! What is known about a file goes into the trash with it and comes back with it.
use super::*;
use crate::control::sessionless_user;

fn nas() -> (tempfile::TempDir, Config) {
    let temp = tempfile::tempdir().unwrap();
    let config = Config::test(temp.path());
    db::initialize(&config).unwrap();
    fs::create_dir_all(config.root.join("shared/trip")).unwrap();
    let conn = db::open(&config.db).unwrap();
    for (name, role, guest) in [("root1", "admin", 0), ("ann", "user", 0), ("bob", "user", 0), ("visitor", "user", 1)] {
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest) VALUES(?1,?1,?2,'x',1000000,'active',1,?3)", params![name, role, guest]).unwrap();
    }
    for (path, owner) in [("trip/a.jpg", "ann"), ("trip/b.jpg", "bob")] {
        fs::write(config.root.join("shared").join(path), path).unwrap();
        conn.execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES(?,?,5)", [path, owner]).unwrap();
        conn.execute("INSERT INTO media_assets(id,owner_id,scope,path,kind,size,modified,created,captured_at,dated) VALUES(?1,?2,'shared',?1,'photo',1,1,1,777,1)", [path, owner]).unwrap();
    }
    for owner in ["ann", "bob"] {
        conn.execute("INSERT INTO file_metadata(owner_id,scope,path,tags,favorite,accessed) VALUES(?1,'shared','trip/a.jpg','[\"'||?1||'\"]',1,1)", [owner]).unwrap();
    }
    (temp, config)
}

fn known(config: &Config) -> Vec<String> {
    let conn = db::open(&config.db).unwrap();
    let rows = conn
        .prepare("SELECT 'owner '||path||' '||owner_id||' '||created FROM shared_path_owners UNION ALL SELECT 'photo '||path||' '||owner_id||' '||captured_at||' '||dated FROM media_assets UNION ALL SELECT 'tag '||path||' '||owner_id||' '||tags FROM file_metadata ORDER BY 1")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<String>>>()
        .unwrap();
    rows
}

#[test]
fn a_folder_of_several_people_comes_back_as_it_was() {
    let (_temp, config) = nas();
    let (root, admin) = (config.root.join("shared"), sessionless_user(&config, "root1").unwrap());
    let before = known(&config);
    assert_eq!(before.len(), 6);
    let id =
        delete(&config, &admin, "shared", &root, &root.join("trip")).unwrap()["trash_id"].as_str().unwrap().to_owned();
    assert!(known(&config).is_empty() && !root.join("trip").exists());

    // Somebody else uses the name for a while, and one of the accounts is deleted.
    fs::create_dir(root.join("trip")).unwrap();
    fs::write(root.join("trip/a.jpg"), "other").unwrap();
    register_shared_owner(&config, "root1", "trip/a.jpg").unwrap();
    let row = owned_trash(&config, &admin, "shared", &id).unwrap();
    assert_eq!(
        restore_from_trash(&config, &admin, "shared", &root, &row).unwrap_err().to_string(),
        "destination-exists"
    );
    fs::remove_dir_all(root.join("trip")).unwrap();
    restore_from_trash(&config, &admin, "shared", &root, &row).unwrap();
    assert_eq!(known(&config), before);
    assert_eq!(fs::read(root.join("trip/b.jpg")).unwrap(), b"trip/b.jpg");

    let id =
        delete(&config, &admin, "shared", &root, &root.join("trip")).unwrap()["trash_id"].as_str().unwrap().to_owned();
    db::open(&config.db).unwrap().execute("DELETE FROM users WHERE id='bob'", []).unwrap();
    let row = owned_trash(&config, &admin, "shared", &id).unwrap();
    restore_from_trash(&config, &admin, "shared", &root, &row).unwrap();
    assert_eq!(known(&config), before.iter().filter(|line| !line.contains(" bob ")).cloned().collect::<Vec<_>>());
}

#[test]
fn what_a_guest_deletes_is_not_kept_for_the_other_guests() {
    let (_temp, config) = nas();
    let (root, guest) = (config.root.join("shared"), sessionless_user(&config, "visitor").unwrap());
    let said = delete(&config, &guest, "shared", &root, &root.join("trip/a.jpg")).unwrap();
    assert_eq!(said, json!({"permanent":true}));
    assert!(!root.join("trip/a.jpg").exists() && root.join("trip/b.jpg").exists());
    assert_eq!(known(&config), ["owner trip/b.jpg bob 5", "photo trip/b.jpg bob 777 1"]);
    let count: i64 =
        db::open(&config.db).unwrap().query_row("SELECT count(*) FROM trash", [], |row| row.get(0)).unwrap();
    assert_eq!(count, 0);
}
