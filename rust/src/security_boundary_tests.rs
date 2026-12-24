//! What one account must not be able to do to another, or to the server.
use crate::{auth, config::Config, control, db, federation, sync_catalog};
use axum::{
    body::to_bytes,
    http::{HeaderMap, StatusCode},
};
use rusqlite::params;
use serde_json::{Value, json};
use std::fs;

fn person(config: &Config, name: &str, role: &str) -> auth::SessionUser {
    let conn = db::open(&config.db).unwrap();
    conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest) VALUES(?1,?1,?2,'x',1000000,'active',1,0)", params![name, role]).unwrap();
    conn.execute(
        "INSERT INTO sessions(id,user_id,csrf,expires,epoch,created) VALUES(?1||'-session',?1,'csrf',?2,0,1)",
        params![name, auth::now() + 3600],
    )
    .unwrap();
    fs::create_dir_all(config.root.join("homes").join(name)).unwrap();
    auth::SessionUser {
        id: name.into(),
        username: name.into(),
        role: role.into(),
        state: "active".into(),
        quota_bytes: 1_000_000,
        must_change_password: false,
        session_epoch: 0,
        guest: false,
        created: 1,
        password_changed: 1,
        privacy_mode: false,
        csrf: "csrf".into(),
        sid: format!("{name}-session"),
        restricted: false,
        device_id: String::new(),
        display_name: String::new(),
        email: String::new(),
        timezone: String::new(),
        locale: String::new(),
    }
}
fn nas() -> (tempfile::TempDir, Config) {
    let temp = tempfile::tempdir().unwrap();
    let config = Config::test(temp.path());
    db::initialize(&config).unwrap();
    fs::create_dir_all(config.root.join("shared")).unwrap();
    (temp, config)
}

#[test]
fn syncing_does_not_delete_what_someone_else_put_into_shared() {
    let (_temp, config) = nas();
    let (owner, other) = (person(&config, "owner-user", "user"), person(&config, "other-user", "user"));
    fs::write(config.root.join("shared/report.txt"), b"theirs").unwrap();
    db::open(&config.db)
        .unwrap()
        .execute("INSERT INTO shared_path_owners(path,owner_id,created) VALUES('report.txt',?,1)", params![owner.id])
        .unwrap();
    sync_catalog::reconcile(&config, &other, "shared").unwrap();
    let seen = sync_catalog::changes_v2(&config, &other, "shared", "", 100, "").unwrap();
    let file = &seen["items"][0];
    let id = file["file_id"].as_str().unwrap();
    let id = sync_catalog::decode_file_id(&config, &other, "shared", id, 2, true).unwrap();
    let revision = file["revision"].as_str().unwrap().parse().unwrap();
    let refused = sync_catalog::delete_in(&config, &other, "shared", &id, revision).unwrap_err();
    assert_eq!(refused.to_string(), "shared-owner-required");
    assert!(config.root.join("shared/report.txt").is_file());
    sync_catalog::delete_in(&config, &owner, "shared", &id, revision).unwrap();
    assert!(!config.root.join("shared/report.txt").exists());
}

#[tokio::test]
async fn only_an_admin_may_send_with_the_passwords_of_the_server_and_only_those_for_mail() {
    let (_temp, config) = nas();
    let (admin, user) = (person(&config, "admin-user", "admin"), person(&config, "plain-user", "user"));
    let mail = |password: &str| {
        json!({"enabled":true,"provider":{"kind":"email","email_to":"me@example.com","smtp_host":"mail.example.com",
            "smtp_port":587,"smtp_security":"starttls","smtp_from":"nas@example.com",
            "smtp_username_env":"NAS_SMTP_USERNAME","smtp_password_env":password}})
    };
    let webhook = |name: &str| json!({"enabled":true,"provider":{"kind":"webhook","destination_env":name}});
    let send = async |who: &auth::SessionUser, body: Value| {
        let mut headers = HeaderMap::new();
        headers.insert("cookie", format!("nas_session={}", who.sid).parse().unwrap());
        headers.insert("x-csrf-token", who.csrf.parse().unwrap());
        let path = "/api/v2/notifications/config";
        let response = control::post(&config, &headers, path, &body, "127.0.0.1".parse().unwrap());
        let status = response.status();
        let text = to_bytes(response.into_body(), 65536).await.unwrap();
        (status, String::from_utf8(text.to_vec()).unwrap())
    };
    for body in [mail("NAS_SMTP_PASSWORD"), webhook("NAS_NOTIFICATION_WEBHOOK_URL")] {
        let (status, text) = send(&user, body.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert!(text.contains("notification-admin-only"), "{text}");
        let (status, text) = send(&admin, body).await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }
    for body in [mail("NAS_SECRET"), mail("NAS_BACKUP_KEK"), webhook("NAS_SECRET"), webhook("NAS_TOTP_KEYRING")] {
        let (status, text) = send(&admin, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    }
}

#[test]
fn another_nas_gets_only_what_the_shared_folder_shows() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("album");
    fs::create_dir_all(root.join(".versions")).unwrap();
    fs::write(root.join(".versions/old"), b"earlier").unwrap();
    fs::write(root.join("photo.jpg"), b"photo").unwrap();
    let grant = federation::OutgoingGrant {
        id: "grant".into(),
        name: "album".into(),
        root: root.clone(),
        resource_type: "folder".into(),
        scope_root: temp.path().to_path_buf(),
        namespace: "home:someone".into(),
    };
    assert_eq!(federation::resolve_in_grant(&grant, "photo.jpg").unwrap(), root.join("photo.jpg"));
    // The address is decoded once, by the web server: what is left of a % belongs to the name.
    assert_eq!(federation::resolve_in_grant(&grant, "100%25 a%20b.jpg").unwrap(), root.join("100%25 a%20b.jpg"));
    for hidden in [".versions/old", "%2eversions/old", ".versions", "../album/photo.jpg", "a/../../x"] {
        assert!(federation::resolve_in_grant(&grant, hidden).is_err(), "{hidden}");
    }
}
