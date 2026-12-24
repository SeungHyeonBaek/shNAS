use super::*;
use crate::{
    db,
    ssh_key::tests::{ECDSA, ED25519},
};

fn fixture() -> (tempfile::TempDir, Config, Connection) {
    let root = tempfile::tempdir().unwrap();
    let config = Config::test(root.path());
    db::initialize(&config).unwrap();
    let conn = Connection::open(&config.db).unwrap();
    conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='sftp'", []).unwrap();
    for (id, name, role) in [("id-ann", "Ann", "admin"), ("id-bob", "bob.k", "user"), ("id-ssh", "sshd", "user")] {
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,'x',0,'active',1)", params![id, name, role]).unwrap();
        std::fs::create_dir_all(config.root.join("homes").join(id)).unwrap();
        issue(&conn, id, true).unwrap();
    }
    std::fs::create_dir_all(config.root.join("shared")).unwrap();
    (root, config, conn)
}
fn team(conn: &Connection, config: &Config, id: &str, name: &str, member: &str, right: &str) {
    conn.execute("INSERT INTO team_folders(id,name,storage,created) VALUES(?,?,?,1)", params![id, name, id]).unwrap();
    conn.execute(
        "INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES(?,'user',?,?,1)",
        params![id, member, right],
    )
    .unwrap();
    std::fs::create_dir_all(config.root.join("teams").join(id)).unwrap();
}
fn folders(access: &Access, name: &str) -> Vec<(String, String, bool)> {
    let account = access.accounts.iter().find(|one| one.name == name).unwrap();
    account.grant.folders.iter().map(|one| (one.name.clone(), one.path.clone(), one.write)).collect()
}
fn owned(rows: &[(&str, &str, bool)]) -> Vec<(String, String, bool)> {
    rows.iter().map(|(name, path, write)| ((*name).into(), (*path).into(), *write)).collect()
}

#[test]
fn people_find_their_folders_and_no_others() {
    let (_root, config, conn) = fixture();
    team(&conn, &config, "t1", "가족 사진", "id-bob", "write");
    team(&conn, &config, "t2", "my books", "id-bob", "read");
    team(&conn, &config, "t3", "private", "id-ann", "write");
    let now = access(&conn, &config).unwrap();
    let mine = owned(&[
        ("shared", "shared", false),
        ("가족_사진", "teams/t1", true),
        ("my_books", "teams/t2", false),
        ("home", "homes/id-bob", true),
    ]);
    assert_eq!(folders(&now, "bob.k"), mine);
    assert!(folders(&now, "Ann").contains(&("shared".into(), "shared".into(), true)));
    assert!(now.accounts.iter().all(|one| one.name != "sshd"), "that name is taken in there");
    assert_eq!(Access::checked(&serde_json::to_vec(&now).unwrap()), Some(now), "the server believes all of it");
    // Folders that would have the same name all say which one they are.
    team(&conn, &config, "t4", "My_books", "id-bob", "write");
    team(&conn, &config, "t5", "Home", "id-bob", "write");
    let names = folders(&access(&conn, &config).unwrap(), "bob.k").into_iter().map(|one| one.0).collect::<Vec<_>>();
    assert!(
        names[2].starts_with("my_books-") && names[3].starts_with("My_books-") && names[4].starts_with("Home-"),
        "{names:?}"
    );
    assert_eq!((names[0].as_str(), names[1].as_str(), names[5].as_str()), ("shared", "가족_사진", "home"));
}

#[test]
fn whoever_may_not_sign_in_has_no_account() {
    let (_root, config, conn) = fixture();
    let names = || access(&conn, &config).unwrap().accounts.into_iter().map(|one| one.name).collect::<Vec<_>>();
    assert_eq!(names(), ["Ann", "bob.k"]);
    for (change, back) in [
        ("UPDATE users SET state='disabled' WHERE id='id-bob'", "UPDATE users SET state='active' WHERE id='id-bob'"),
        ("UPDATE users SET guest=1 WHERE id='id-bob'", "UPDATE users SET guest=0 WHERE id='id-bob'"),
        (
            "UPDATE users SET must_change_password=1 WHERE id='id-bob'",
            "UPDATE users SET must_change_password=0 WHERE id='id-bob'",
        ),
    ] {
        conn.execute(change, []).unwrap();
        assert_eq!(names(), ["Ann"], "{change}");
        conn.execute(back, []).unwrap();
        assert_eq!(names(), ["Ann", "bob.k"]);
    }
    crate::security_stepup::changed_factor(&conn, "id-bob", None).unwrap();
    assert_eq!(names(), ["Ann"], "a new sign-in password takes this one back");
    conn.execute("UPDATE feature_flags SET enabled=0 WHERE name='sftp'", []).unwrap();
    assert_eq!(access(&conn, &config).unwrap(), Access { v: 1, on: false, accounts: vec![] });
}

#[test]
fn a_limit_says_how_much_is_left() {
    let (_root, config, conn) = fixture();
    conn.execute("UPDATE users SET quota_bytes=? WHERE id='id-bob'", params![10 * MIB as i64 + 5]).unwrap();
    crate::files::display_namespace_usage(&config, "home:id-bob");
    crate::files::process_usage_observations(&config, "test", 8).unwrap();
    let room = || {
        let now = access(&conn, &config).unwrap();
        now.accounts.iter().find(|one| one.name == "bob.k").unwrap().grant.folders.last().unwrap().room
    };
    assert_eq!(room(), Some(10 * MIB), "in whole steps, so that not every file changes it");
    let ann = access(&conn, &config).unwrap().accounts.remove(0);
    assert!(ann.grant.folders.iter().all(|folder| folder.name != "home" || folder.room.is_none()));
}

#[test]
fn passwords_have_the_form_of_every_linux_system() {
    // Made with `openssl passwd -6`.
    let known =
        "$6$abcdefgh12345678$Eg87WnR5b0UisvM94HL2G8Qyrt2SvCf7Mxw11QJGLJg3/oCF3h8XbjpbzR2rDOduBRIrjJ/755qeads6oylAI/";
    assert_eq!(crypt("abcde-fghij-kmnpq-rstuv", "abcdefgh12345678").unwrap(), known);
    let (_root, _config, conn) = fixture();
    let stored = || {
        conn.query_row("SELECT password FROM sftp_logins WHERE owner_id='id-ann'", [], |r| r.get::<_, String>(0))
            .unwrap()
    };
    let first = stored();
    let secret = issue(&conn, "id-ann", false).unwrap();
    assert_eq!((secret.len(), secret.matches('-').count()), (23, 3));
    assert_ne!(stored(), first);
    assert!(!stored().contains(&secret));
    let salt = stored().split('$').nth(2).unwrap().to_owned();
    assert_eq!(crypt(&secret, &salt).unwrap(), stored());
}

#[test]
fn keys_open_the_same_folders_as_a_password() {
    let (_root, config, conn) = fixture();
    let ann = || access(&conn, &config).unwrap().accounts.into_iter().find(|one| one.name == "Ann");
    let change = |body: Value| {
        let change = Change::asked(&body)?;
        let (action, detail) = change.audit();
        change.apply(&conn, "id-ann").map(|answer| (action, detail, answer))
    };
    let (action, detail, answer) = change(json!({"key":format!("{ED25519} ann@laptop"),"keep_deleted":false})).unwrap();
    assert_eq!((action, &detail["name"]), ("sftp.key.added", &json!("ann@laptop")));
    let now = ann().unwrap();
    assert_eq!(now.keys, [ED25519]);
    assert!(!now.password.is_empty() && now.grant.keep_deleted, "neither the password nor its choice changes");
    let whole = access(&conn, &config).unwrap();
    assert_eq!(Access::checked(&serde_json::to_vec(&whole).unwrap()), Some(whole), "the server believes it");
    // The same key once more only gets another name.
    change(json!({"key":ED25519,"name":" desk\u{7}top "})).unwrap();
    assert_eq!(keys(&conn, "id-ann").unwrap().iter().map(|key| key.name.as_str()).collect::<Vec<_>>(), ["desktop"]);
    change(json!({"key":ECDSA})).unwrap();
    change(json!({"remove_password":true})).unwrap();
    let now = ann().unwrap();
    assert_eq!((now.password.as_str(), now.keys.len()), ("", 2));
    change(json!({"keep_deleted":true})).unwrap();
    assert_eq!((ann().unwrap().password.is_empty(), ann().unwrap().keys.len()), (false, 2), "a password beside them");
    change(json!({"remove_password":true})).unwrap();
    change(json!({"remove_key":ssh_key::fingerprint(ECDSA)})).unwrap();
    assert_eq!(ann().unwrap().keys, [ED25519]);
    change(json!({"remove_key":answer["sha256"]})).unwrap();
    assert_eq!(ann(), None, "nothing is left to come in with");
    // A key alone is enough, and then it is asked what happens to deleted files.
    change(json!({"key":ED25519,"keep_deleted":false})).unwrap();
    assert!(ann().unwrap().password.is_empty() && !ann().unwrap().grant.keep_deleted);
    crate::security_stepup::changed_factor(&conn, "id-ann", None).unwrap();
    assert_eq!(ann(), None);
    assert!(keys(&conn, "id-ann").unwrap().is_empty(), "a new sign-in password takes back the keys too");
    change(json!({"remove_password":true})).unwrap();
    for n in 0..KEYS {
        conn.execute("INSERT INTO sftp_keys VALUES('id-ann',?,'x','',1)", params![n.to_string()]).unwrap();
    }
    assert_eq!(change(json!({"key":ED25519})).unwrap_err().to_string(), "ssh-key-limit");
    assert_eq!(change(json!({"key":"nothing"})).unwrap_err().to_string(), "ssh-key-invalid");
    let opens = |body: Value| Change::asked(&body).unwrap().lets_in();
    assert!(opens(json!({})) && opens(json!({"key":ED25519})));
    for body in [json!({"revoke":true}), json!({"remove_password":true}), json!({"remove_key":"x"})] {
        assert!(!opens(body));
    }
}

#[test]
fn the_server_believes_nothing_shnas_would_not_write() {
    let (_root, config, conn) = fixture();
    let good = serde_json::to_value(access(&conn, &config).unwrap()).unwrap();
    let count = |value: &Value| Access::checked(value.to_string().as_bytes()).map(|access| access.accounts.len());
    assert_eq!(count(&good), Some(2));
    let with = |change: &dyn Fn(&mut Value)| {
        let mut value = good.clone();
        change(&mut value);
        count(&value)
    };
    assert_eq!(with(&|value| value["v"] = json!(2)), None);
    assert_eq!(with(&|value| value["more"] = json!(1)), None);
    assert_eq!(with(&|value| value["accounts"][0]["grant"]["shell"] = json!("/bin/sh")), None);
    for name in ["sshd", "", "a:b", "a\nroot", "../a", "-x", "bob.K"] {
        let left = with(&|value| value["accounts"][0]["name"] = json!(name));
        assert_eq!(left, Some(1), "{name:?}");
    }
    for password in ["", "!", "*", "$6$abcdefgh$short", "$1$abcdefgh$x", "x:0:0"] {
        assert_eq!(with(&|value| value["accounts"][0]["password"] = json!(password)), Some(1), "{password:?}");
    }
    let keys = |keys: Value, password: &str| {
        with(&|value| {
            value["accounts"][0]["keys"] = keys.clone();
            if password != "as before" {
                value["accounts"][0]["password"] = json!(password);
            }
        })
    };
    assert_eq!((keys(json!([ED25519, ECDSA]), "as before"), keys(json!([ED25519]), "")), (Some(2), Some(2)));
    assert_eq!((keys(json!([ED25519]), "*"), keys(json!(vec![ED25519; 11]), "")), (Some(1), Some(1)));
    for key in ["", "restrict", &format!("command=\"sh\" {ED25519}"), &format!("{ED25519}\n{ECDSA}")] {
        assert_eq!(keys(json!([ED25519, key]), "as before"), Some(1), "{key:?}");
    }
    // Written by the version before keys.
    assert_eq!(with(&|value| drop(value["accounts"][0].as_object_mut().unwrap().remove("keys"))), Some(2));
    for path in
        ["", "/", "homes", "teams", "../shared", "homes/../..", "shared/x", "homes/.trash", "/etc", "homes/a/b/c/d/e"]
    {
        let left = with(&|value| value["accounts"][0]["grant"]["folders"][0]["path"] = json!(path));
        assert_eq!(left, Some(1), "{path:?}");
    }
    for name in ["", "a/b", "..", "home", "a b"] {
        let left = with(&|value| value["accounts"][0]["grant"]["folders"][0]["name"] = json!(name));
        assert_eq!(left, Some(1), "{name:?}");
    }
    assert!(Access::checked(b"").is_none());
}
