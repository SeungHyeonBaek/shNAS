//! Cross-module public byte and publication contracts, using a real TCP INSTREAM
//! fixture and disposable users/files. No production scanner or NAS data is used.
use crate::{antivirus, apps, auth, config::Config, db, public_files, shares, uploads};
use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, HeaderValue, Method, StatusCode},
};
use rusqlite::params;
use serde_json::json;
use std::{fs, path::PathBuf};

fn fixture() -> (tempfile::TempDir, Config, auth::SessionUser, PathBuf) {
    let temporary = tempfile::tempdir().unwrap();
    let config = Config::test(temporary.path());
    db::initialize(&config).unwrap();
    db::open(&config.db).unwrap().execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('public-owner','public-owner','user','x',10485760,'active',1)",[]).unwrap();
    let user = public_files::principal(&config, "public-owner", None).unwrap();
    let root = config.root.join("homes/public-owner");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("sample.txt"), b"0123456789").unwrap();
    (temporary, config, user, root)
}
fn share(config: &Config, user: &auth::SessionUser, max: i64) -> String {
    shares::create(config, user, &json!({"scope":"home","path":"sample.txt","max_downloads":max})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}
fn count(config: &Config, id: &str) -> i64 {
    db::open_readonly(&config.db)
        .unwrap()
        .query_row("SELECT download_count FROM shares WHERE id=?", params![id], |r| r.get(0))
        .unwrap()
}
fn install(config: &Config, reply: &'static str) {
    db::open(&config.db).unwrap().execute("DELETE FROM app_installs WHERE app_id='clamav'", []).unwrap();
    apps::install_for_test(config, "clamav", &antivirus::fake_clamd(reply)).unwrap();
}

#[test]
fn public_guest_principal_is_revoked_when_guest_access_is_switched_off() {
    let (_dir, config, _, _) = fixture();
    let conn = db::open(&config.db).unwrap();
    conn.execute("UPDATE users SET guest=1 WHERE id='public-owner'", []).unwrap();
    assert!(public_files::principal(&config, "public-owner", None).is_err());
    conn.execute("INSERT OR REPLACE INTO settings(name,value) VALUES('guest_access','1')", []).unwrap();
    assert!(public_files::principal(&config, "public-owner", None).is_ok());
    conn.execute("UPDATE settings SET value='0' WHERE name='guest_access'", []).unwrap();
    assert!(public_files::principal(&config, "public-owner", None).is_err());
}

#[tokio::test]
async fn public_pending_and_disabled_scanner_never_offload_or_consume_a_download() {
    let (_dir, config, user, _) = fixture();
    let id = share(&config, &user, 1);
    for head in [false, true] {
        let response = shares::public_get(&config, &id, "127.0.0.1", &HeaderMap::new(), head).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()["retry-after"], "30");
        assert!(!response.headers().contains_key("x-accel-redirect"));
        assert_eq!(count(&config, &id), 0);
    }
    apps::install_for_test(&config, "clamav", "127.0.0.1:9").unwrap();
    let response = shares::public_get(&config, &id, "127.0.0.1", &HeaderMap::new(), false).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(count(&config, &id), 0);
    assert_eq!(
        db::open_readonly(&config.db)
            .unwrap()
            .query_row("SELECT count(*) FROM antivirus_queue", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn public_head_conditional_and_resume_share_one_byte_contract_and_counter() {
    let (_dir, config, user, _) = fixture();
    install(&config, "stream: OK\0");
    let id = share(&config, &user, 3);
    antivirus::scan_one(&config, "home:public-owner", "sample.txt").await.unwrap();
    let mut headers = HeaderMap::new();
    headers.insert("range", HeaderValue::from_static("bytes=2-5"));
    let response = shares::public_get(&config, &id, "127.0.0.1", &headers, true).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-length"], "10");
    assert_eq!(count(&config, &id), 0);
    let etag = response.headers()["etag"].clone();
    assert!(to_bytes(response.into_body(), 100).await.unwrap().is_empty());
    headers.insert("if-range", etag.clone());
    let response = shares::public_get(&config, &id, "127.0.0.1", &headers, false).await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(response.headers()["content-range"], "bytes 2-5/10");
    assert!(!response.headers().contains_key("x-accel-redirect"));
    assert_eq!(&to_bytes(response.into_body(), 100).await.unwrap()[..], b"2345");
    assert_eq!(count(&config, &id), 1);
    headers.insert("if-none-match", etag);
    let response = shares::public_get(&config, &id, "127.0.0.1", &headers, false).await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert!(!response.headers().contains_key("content-length"));
    drop(response);
    assert_eq!(count(&config, &id), 1);
    headers.remove("if-none-match");
    headers.insert("if-range", HeaderValue::from_static("\"old\""));
    let response = shares::public_get(&config, &id, "127.0.0.1", &headers, false).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(&to_bytes(response.into_body(), 100).await.unwrap()[..], b"0123456789");
    assert_eq!(count(&config, &id), 2);
    headers.remove("if-range");
    headers.insert("range", HeaderValue::from_static("bytes=99-"));
    let response = shares::public_get(&config, &id, "127.0.0.1", &headers, false).await;
    assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(response.headers()["content-range"], "bytes */10");
    drop(response);
    assert_eq!(count(&config, &id), 2);
}

#[tokio::test]
async fn changing_the_live_file_cannot_change_an_already_authorized_public_body() {
    let (_dir, config, user, root) = fixture();
    install(&config, "stream: OK\0");
    let id = share(&config, &user, 0);
    antivirus::scan_one(&config, "home:public-owner", "sample.txt").await.unwrap();
    let response = shares::public_get(&config, &id, "127.0.0.1", &HeaderMap::new(), false).await;
    assert_eq!(response.status(), StatusCode::OK);
    fs::write(root.join("sample.txt"), b"ATTACKDATA").unwrap();
    assert_eq!(&to_bytes(response.into_body(), 100).await.unwrap()[..], b"0123456789");
    assert_eq!(
        shares::public_get(&config, &id, "127.0.0.1", &HeaderMap::new(), false).await.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn infected_or_disabled_owner_cannot_use_an_existing_share() {
    let (_dir, config, user, _) = fixture();
    install(&config, "stream: Eicar-Test-Signature FOUND\0");
    let id = share(&config, &user, 1);
    antivirus::scan_one(&config, "home:public-owner", "sample.txt").await.unwrap();
    assert_eq!(
        shares::public_get(&config, &id, "127.0.0.1", &HeaderMap::new(), false).await.status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(count(&config, &id), 0);
    db::open(&config.db).unwrap().execute("UPDATE users SET state='disabled' WHERE id=?", params![user.id]).unwrap();
    assert_eq!(
        shares::public_get(&config, &id, "127.0.0.1", &HeaderMap::new(), false).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(count(&config, &id), 0);
}

#[tokio::test]
async fn public_upload_publishes_only_clean_bytes_and_preserves_existing_names() {
    let (_dir, config, user, root) = fixture();
    let mut headers = HeaderMap::new();
    headers.insert("content-length", HeaderValue::from_static("5"));
    install(&config, "stream: Eicar-Test-Signature FOUND\0");
    let target = root.join("received.txt");
    let error = uploads::public_upload(&config, &user.id, "home", &root, &target, &headers, Body::from("EICAR"))
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "antivirus-infected");
    assert!(!target.exists());
    install(&config, "stream: OK\0");
    fs::write(&target, b"old").unwrap();
    let saved =
        uploads::public_upload(&config, &user.id, "home", &root, &target, &headers, Body::from("clean")).await.unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"old");
    assert_eq!(fs::read(&saved).unwrap(), b"clean");
    assert_ne!(saved, target);
    assert!(fs::read_dir(config.root.join(".public-ingress")).unwrap().next().is_none());
    assert_eq!(
        db::open_readonly(&config.db)
            .unwrap()
            .query_row("SELECT count(*) FROM quota_reservations", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn public_upload_rechecks_owner_after_the_scanner_finishes() {
    let (_dir, config, user, root) = fixture();
    let worker_config = config.clone();
    let endpoint = antivirus::fake_clamd_action("stream: OK\0", move |_| {
        db::open(&worker_config.db)
            .unwrap()
            .execute("UPDATE users SET state='disabled' WHERE id='public-owner'", [])
            .unwrap();
    });
    apps::install_for_test(&config, "clamav", &endpoint).unwrap();
    let mut headers = HeaderMap::new();
    headers.insert("content-length", HeaderValue::from_static("5"));
    let target = root.join("revoked.txt");
    let error = uploads::public_upload(&config, &user.id, "home", &root, &target, &headers, Body::from("clean"))
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "not-found");
    assert!(!target.exists());
    assert_eq!(
        db::open_readonly(&config.db)
            .unwrap()
            .query_row("SELECT count(*) FROM quota_reservations", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn public_upload_rechecks_a_revoked_drop_link_after_scanning() {
    let (_dir, config, user, root) = fixture();
    let id = shares::create(&config, &user, &json!({"scope":"home","path":".","upload_only":true})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let grant = shares::authorize(&config, &id, "", false, "127.0.0.1", false).unwrap();
    let worker_config = config.clone();
    let endpoint = antivirus::fake_clamd_action("stream: OK\0", move |_| {
        db::open(&worker_config.db).unwrap().execute("UPDATE shares SET revoked=1 WHERE id=?", params![id]).unwrap();
    });
    apps::install_for_test(&config, "clamav", &endpoint).unwrap();
    let mut headers = HeaderMap::new();
    headers.insert("content-length", HeaderValue::from_static("5"));
    let target = root.join("revoked-share.txt");
    let error =
        uploads::public_share_upload(&config, &grant, &root, &target, &headers, Body::from("clean")).await.unwrap_err();
    assert_eq!(error.to_string(), "not-found");
    assert!(!target.exists());
}

#[tokio::test]
async fn public_upload_cancellation_keeps_the_reservation_until_publication_finishes() {
    let (_dir, config, user, root) = fixture();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (continue_tx, continue_rx) = std::sync::mpsc::channel();
    let endpoint = antivirus::fake_clamd_action("stream: OK\0", move |_| {
        let _ = entered_tx.send(());
        continue_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    });
    apps::install_for_test(&config, "clamav", &endpoint).unwrap();
    let worker_config = config.clone();
    let worker_root = root.clone();
    let target = root.join("cancelled-client.txt");
    let worker_target = target.clone();
    let request = tokio::spawn(async move {
        let mut headers = HeaderMap::new();
        headers.insert("content-length", HeaderValue::from_static("5"));
        uploads::public_upload(
            &worker_config,
            &user.id,
            "home",
            &worker_root,
            &worker_target,
            &headers,
            Body::from("clean"),
        )
        .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), entered_rx).await.unwrap().unwrap();
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());
    let reservations = || {
        db::open_readonly(&config.db)
            .unwrap()
            .query_row("SELECT count(*) FROM quota_reservations", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    let staged = || fs::read_dir(config.root.join(".public-ingress")).unwrap().next().is_some();
    assert_eq!(reservations(), 1);
    assert!(!target.exists());
    continue_tx.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while reservations() != 0 || staged() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await
        }
    })
    .await
    .expect("the reservation and the staged copy are both released");
    assert_eq!(fs::read(&target).unwrap(), b"clean");
    let exists:bool=db::open_readonly(&config.db).unwrap().query_row("SELECT EXISTS(SELECT 1 FROM core_events WHERE namespace='home:public-owner' AND path='cancelled-client.txt' AND kind='file.public-uploaded')",[],|r|r.get(0)).unwrap();
    assert!(exists, "the detached writer must finish catalog bookkeeping");
}

#[tokio::test]
async fn descriptor_response_survives_path_replacement_and_returns_validator_errors() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("data.txt");
    fs::write(&path, b"original").unwrap();
    let fd = fs::File::open(&path).unwrap();
    fs::rename(&path, directory.path().join("old.txt")).unwrap();
    fs::write(&path, b"replaced").unwrap();
    let response =
        crate::http_file::serve_opened(fd, "data.txt", &HeaderMap::new(), &Method::GET, None, Some("\"a\""), None)
            .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(&to_bytes(response.into_body(), 100).await.unwrap()[..], b"original");
    let mut headers = HeaderMap::new();
    headers.insert("if-match", HeaderValue::from_static("\"old\""));
    let response = crate::http_file::serve_opened(
        fs::File::open(&path).unwrap(),
        "data.txt",
        &headers,
        &Method::GET,
        None,
        Some("\"new\""),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(response.headers()["content-length"], "0");
}
