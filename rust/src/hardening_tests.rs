//! Behavioral regression checks for the r203 audit fixes. All data is temporary.
use crate::{auth, backup, config::Config, db, editors, files, mutations, security, snapshots};
use rusqlite::params;
use std::{
    fs,
    sync::{Arc, Barrier},
    thread,
};

fn fixture() -> (tempfile::TempDir, Config) {
    let temp = tempfile::tempdir().unwrap();
    let config = Config::test(temp.path());
    db::initialize(&config).unwrap();
    let conn = db::open(&config.db).unwrap();
    conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest) VALUES('audit-user','audit-user','admin','x',100,'active',1,0)",[]).unwrap();
    fs::create_dir_all(config.root.join("homes/audit-user")).unwrap();
    fs::create_dir_all(config.root.join("shared")).unwrap();
    (temp, config)
}
fn guest() -> auth::SessionUser {
    auth::SessionUser {
        id: "audit-user".into(),
        username: "guest".into(),
        role: "user".into(),
        state: "active".into(),
        quota_bytes: 100,
        must_change_password: false,
        session_epoch: 0,
        guest: true,
        created: 1,
        password_changed: 1,
        privacy_mode: false,
        csrf: "csrf".into(),
        sid: "session-a".into(),
        restricted: false,
        device_id: "device-a".into(),
        display_name: String::new(),
        email: String::new(),
        timezone: String::new(),
        locale: String::new(),
    }
}

#[test]
fn sqlite_runtime_contains_wal_reset_fix() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    let version: String = conn.query_row("SELECT sqlite_version()", [], |r| r.get(0)).unwrap();
    assert!(rusqlite::version_number() >= 3_051_003, "unsafe bundled SQLite {version}");
}

#[test]
fn one_time_credentials_have_exactly_one_concurrent_winner() {
    let (_temp, config) = fixture();
    let conn = db::open(&config.db).unwrap();
    conn.execute(
        "INSERT INTO security_credentials(user_id,totp_secret,totp_last_counter,created) VALUES('audit-user',?,0,1)",
        params![vec![7u8; 32]],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO recovery_codes(user_id,code_hash,used,created) VALUES('audit-user','fixture-hash',0,1)",
        [],
    )
    .unwrap();
    drop(conn);
    for recovery in [false, true] {
        let barrier = Arc::new(Barrier::new(8));
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let c = config.clone();
            let b = barrier.clone();
            tasks.push(thread::spawn(move || {
                let conn = db::open(&c.db).unwrap();
                b.wait();
                if recovery {
                    auth::consume_recovery_code(&conn, "audit-user", "fixture-hash").unwrap()
                } else {
                    auth::consume_totp_counter(&conn, "audit-user", &[7u8; 32], 1234).unwrap()
                }
            }));
        }
        assert_eq!(tasks.into_iter().map(|task| task.join().unwrap() as usize).sum::<usize>(), 1);
    }
    let conn = db::open(&config.db).unwrap();
    assert!(
        !auth::consume_totp_counter(&conn, "audit-user", &[8u8; 32], 1235).unwrap(),
        "a rotated credential cannot be consumed using old proof"
    );
    assert!(auth::consume_totp_counter(&conn, "audit-user", &[7u8; 32], 1235).unwrap());
}

#[test]
fn persistent_security_budget_is_atomic_and_survives_new_connections() {
    let (_temp, config) = fixture();
    let barrier = Arc::new(Barrier::new(12));
    let mut tasks = Vec::new();
    for _ in 0..12 {
        let c = config.clone();
        let b = barrier.clone();
        tasks.push(thread::spawn(move || {
            b.wait();
            auth::security_budget(&c, "test", "same-subject", 5, 300).unwrap()
        }));
    }
    assert_eq!(tasks.into_iter().map(|task| task.join().unwrap() as usize).sum::<usize>(), 5);
    assert!(!auth::security_budget(&config.clone(), "test", "same-subject", 5, 300).unwrap());
    assert!(auth::security_budget(&config, "test", "other-subject", 5, 300).unwrap());
    let conn = db::open_readonly(&config.db).unwrap();
    let key: String = conn.query_row("SELECT bucket FROM security_budgets LIMIT 1", [], |r| r.get(0)).unwrap();
    assert_eq!(key.len(), 64);
    assert!(!key.contains("subject"));
}

#[test]
fn changing_guest_session_does_not_reset_file_guess_budget() {
    let (_temp, config) = fixture();
    let root = config.root.join("shared");
    let target = root.join("note.txt");
    fs::write(&target, b"hello").unwrap();
    let verifier = security::guest_file_password_verifier(&config.secret, "9237").unwrap();
    let conn = db::open(&config.db).unwrap();
    conn.execute(
        "INSERT INTO guest_file_credentials(path,owner_id,verifier,created) VALUES('note.txt','audit-user',?,1)",
        params![verifier],
    )
    .unwrap();
    drop(conn);
    for i in 0..10 {
        let mut visitor = guest();
        visitor.sid = format!("new-session-{i}");
        assert_eq!(
            editors::require_guest_file_password(&config, &visitor, "shared", &root, &target, Some("0000"), false)
                .unwrap_err()
                .to_string(),
            "guest-file-password-invalid"
        );
    }
    let mut visitor = guest();
    visitor.sid = "yet-another-session".into();
    assert_eq!(
        editors::require_guest_file_password(&config, &visitor, "shared", &root, &target, Some("0001"), false)
            .unwrap_err()
            .to_string(),
        "guest-file-throttled"
    );
}

#[test]
fn team_quota_counts_pending_reservations_before_bytes_arrive() {
    let (_temp, mut config) = fixture();
    config.total_quota_bytes = 0;
    let root = config.root.join("teams/audit-team");
    fs::create_dir_all(&root).unwrap();
    let conn = db::open(&config.db).unwrap();
    conn.execute("INSERT INTO team_folders(id,name,storage,created,created_by,quota_bytes) VALUES('audit-team','Audit','audit-team',1,'audit-user',100)",[]).unwrap();
    drop(conn);
    let first = mutations::check_quota(&config, Some("audit-user"), &root, "team:audit-team", 60).unwrap();
    assert!(first.is_some());
    assert_eq!(
        mutations::check_quota(&config, Some("audit-user"), &root, "team:audit-team", 60).unwrap_err().to_string(),
        "folder-quota-exceeded"
    );
    mutations::release_quota(&config, first.as_deref());
    assert!(mutations::check_quota(&config, Some("audit-user"), &root, "team:audit-team", 60).unwrap().is_some());
}

#[test]
fn group_quota_caps_combined_member_storage() {
    let (_temp, mut config) = fixture();
    config.total_quota_bytes = 0;
    let conn = db::open(&config.db).unwrap();
    conn.execute("UPDATE users SET quota_bytes=1000 WHERE id='audit-user'", []).unwrap();
    conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest) VALUES('peer','peer','user','x',1000,'active',1,0)",[]).unwrap();
    conn.execute("INSERT INTO groups(id,name,created,owner_id,quota_bytes) VALUES('g','Team',1,'audit-user',100)", [])
        .unwrap();
    conn.execute("INSERT INTO group_members(group_id,user_id,added) VALUES('g','audit-user',1),('g','peer',1)", [])
        .unwrap();
    drop(conn);
    let own = config.root.join("homes/audit-user");
    let peer = config.root.join("homes/peer");
    fs::create_dir_all(&peer).unwrap();
    fs::write(peer.join("a"), [0u8; 70]).unwrap();
    // 70 bytes held by another member leave 30 for the group.
    assert_eq!(
        mutations::check_quota(&config, Some("audit-user"), &own, "home", 40).unwrap_err().to_string(),
        "group-quota-exceeded"
    );
    let ok = mutations::check_quota(&config, Some("audit-user"), &own, "home", 20).unwrap();
    assert!(ok.is_some());
    // The admin view counts the same bytes, including the pending 20.
    assert_eq!(mutations::group_usage(&config, "g").unwrap(), 90);
    // A pending reservation from one member counts for the others too.
    assert_eq!(
        mutations::check_quota(&config, Some("peer"), &peer, "home", 20).unwrap_err().to_string(),
        "group-quota-exceeded"
    );
    mutations::release_quota(&config, ok.as_deref());
    // Personal quota still applies first, and a zero group ceiling means unlimited.
    db::open(&config.db).unwrap().execute("UPDATE groups SET quota_bytes=0", []).unwrap();
    assert!(mutations::check_quota(&config, Some("peer"), &peer, "home", 500).unwrap().is_some());
    assert_eq!(
        mutations::check_quota(&config, Some("peer"), &peer, "home", 2000).unwrap_err().to_string(),
        "quota-exceeded"
    );
}

#[test]
fn completed_external_write_is_seen_after_reservation_disappears() {
    let (_temp, mut config) = fixture();
    config.total_quota_bytes = 0;
    let root = config.root.join("homes/audit-user");
    fs::write(root.join("before"), [0u8; 50]).unwrap();
    assert_eq!(files::enforcement_quota_usage(&root), 50);
    let reservation = mutations::check_quota(&config, Some("audit-user"), &root, "home", 40).unwrap();
    // A second process has its own cache. Publishing a completed payload and
    // retiring the reservation must not let a stale reader admit 20 more bytes.
    let published = root.clone();
    thread::spawn(move || fs::write(published.join("other-writer"), [0u8; 40]).unwrap()).join().unwrap();
    mutations::release_quota(&config, reservation.as_deref());
    assert_eq!(
        mutations::check_quota_fast(&config, Some("audit-user"), &root, "home", 20).unwrap_err().to_string(),
        "quota-exceeded"
    );
    assert!(mutations::check_quota_fast(&config, Some("audit-user"), &root, "home", 10).unwrap().is_some());
}

#[test]
fn quota_scan_does_not_hide_user_nested_internal_names() {
    let (_temp, config) = fixture();
    let home = config.root.join("homes/audit-user");
    fs::create_dir_all(home.join("ordinary/.uploads")).unwrap();
    fs::write(home.join("ordinary/.uploads/file"), [0u8; 40]).unwrap();
    fs::create_dir_all(home.join(".uploads")).unwrap();
    fs::write(home.join(".uploads/reserved"), [0u8; 60]).unwrap();
    assert_eq!(files::checked_quota_usage(&home).unwrap(), 40);
    assert_eq!(
        files::enforcement_quota_usage(&home.join("missing")),
        u64::MAX,
        "an unavailable scope cannot have zero usage"
    );
}

#[test]
fn backup_failure_is_recorded_and_queues_email_without_webhook_destination() {
    let (_temp, config) = fixture();
    let conn = db::open(&config.db).unwrap();
    let now = auth::now();
    conn.execute("INSERT INTO notification_config(user_id,enabled,updated,channel,email_to,destination_env) VALUES('audit-user',1,?,'email','operator@example.invalid','')",params![now]).unwrap();
    conn.execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,last_run,next_run,created,repository_id,source_owner_id) VALUES('audit-backup','home','file:///tmp/audit-target',3600,2,1,0,0,?,'audit-repository','audit-user')",params![now]).unwrap();
    drop(conn);
    let due = snapshots::DueBackup {
        id: "audit-backup".into(),
        scope: "home".into(),
        target: "file:///tmp/audit-target".into(),
        interval: 3600,
        keep: 2,
        repository_id: "audit-repository".into(),
        source_owner_id: "audit-user".into(),
    };
    let run = snapshots::claim_backup_run(&config, &due, "audit-worker", now, 3600).unwrap().unwrap();
    snapshots::finish_backup_run(
        &config,
        &run,
        "failed",
        "backup-target-authentication-required",
        None,
        None,
        None,
        now + 1,
    )
    .unwrap();
    let conn = db::open_readonly(&config.db).unwrap();
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM notification_events WHERE kind='backup.failed' AND owner_id='audit-user'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        conn.query_row("SELECT count(*) FROM audit_log WHERE action='backup.failed'", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        conn.query_row("SELECT last_state FROM backup_schedules WHERE id='audit-backup'", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "failed"
    );
    drop(conn);
    let ready = crate::operations::readiness(&config).unwrap();
    assert_eq!(ready["backups"]["last_error"], "backup-target-authentication-required");
    assert!(ready["backups"]["last_success"].is_null());
    db::open(&config.db).unwrap().execute("UPDATE backup_runs SET detail='Token abc123: secret text'", []).unwrap();
    assert!(
        crate::operations::readiness(&config).unwrap()["backups"]["last_error"].is_null(),
        "provider text must not reach the readiness view"
    );
}

#[test]
fn rclone_error_categories_never_contain_raw_secrets() {
    for (input, expected) in [
        ("invalid_grant token=DO-NOT-LOG", "backup-target-authentication-required"),
        ("storageQuotaExceeded", "backup-target-quota-exceeded"),
        ("Permission denied secret=DO-NOT-LOG", "backup-target-forbidden"),
        ("context deadline exceeded", "backup-target-timeout"),
    ] {
        assert_eq!(backup::rclone_failure_code(input.as_bytes()), Some(expected));
    }
    assert_eq!(backup::rclone_failure_code(b"directory not found"), None);
}

#[test]
fn operational_backup_staging_is_not_logical_user_payload() {
    let (_temp, config) = fixture();
    let conn = db::open_readonly(&config.db).unwrap();
    let before = files::enforcement_total_usage_with_connection(&config, &conn).unwrap();
    fs::create_dir(config.root.join(".backup-batches")).unwrap();
    fs::write(config.root.join(".backup-batches/encrypted-staging"), [0u8; 80]).unwrap();
    assert_eq!(files::enforcement_total_usage_with_connection(&config, &conn).unwrap(), before);
    let home = config.root.join("homes/audit-user");
    fs::create_dir(home.join(".backup-batches")).unwrap();
    fs::write(home.join(".backup-batches/user-file"), [0u8; 25]).unwrap();
    assert_eq!(files::enforcement_total_usage_with_connection(&config, &conn).unwrap(), before + 25);
}
#[test]
fn disk_capacity_includes_reservations_and_safety_floor() {
    assert!(mutations::disk_admits(1000, 200, 300, 500));
    assert!(!mutations::disk_admits(999, 200, 300, 500));
    assert!(!mutations::disk_admits(u64::MAX, u64::MAX, 1, 0));
}

#[test]
fn group_quota_reuses_the_members_counts_and_counts_again_before_refusing() {
    let (_temp, mut config) = fixture();
    config.total_quota_bytes = 0;
    let conn = db::open(&config.db).unwrap();
    conn.execute("UPDATE users SET quota_bytes=10000 WHERE id='audit-user'", []).unwrap();
    conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest) VALUES('peer','peer','user','x',10000,'active',1,0)",[]).unwrap();
    conn.execute("INSERT INTO groups(id,name,created,owner_id,quota_bytes) VALUES('g','Team',1,'audit-user',1000)", [])
        .unwrap();
    conn.execute("INSERT INTO group_members(group_id,user_id,added) VALUES('g','audit-user',1),('g','peer',1)", [])
        .unwrap();
    let own = config.root.join("homes/audit-user");
    let peer = config.root.join("homes/peer");
    fs::create_dir_all(&peer).unwrap();
    fs::write(own.join("own"), [0u8; 300]).unwrap();
    fs::write(peer.join("a"), [0u8; 300]).unwrap();
    let admit = |bytes: u64| {
        let held = mutations::check_quota(&config, Some("audit-user"), &own, "home", bytes);
        if let Ok(held) = &held {
            mutations::release_quota(&config, held.as_deref());
        }
        held.map(|_| ()).map_err(|error| error.to_string())
    };
    let ledger = |user: &str| {
        conn.query_row("SELECT bytes FROM user_usage WHERE user_id=?", [user], |r| r.get::<_, i64>(0)).unwrap()
    };
    admit(100).unwrap();
    assert_eq!((ledger("audit-user"), ledger("peer")), (400, 300));
    // Written past admission: not seen while the count is fresh, so the folder was not walked.
    fs::write(peer.join("b"), [0u8; 50]).unwrap();
    admit(100).unwrap();
    assert_eq!((ledger("audit-user"), ledger("peer")), (500, 300));
    // 500 + 300 + 300 is over the limit by the counts, 300 + 350 + 300 is not.
    admit(300).unwrap();
    assert_eq!(admit(400).unwrap_err(), "group-quota-exceeded");
    // Space the uploader or another member has just freed counts at once.
    fs::remove_file(own.join("own")).unwrap();
    admit(400).unwrap();
    fs::remove_file(peer.join("a")).unwrap();
    admit(900).unwrap();
    // An old count is replaced.
    conn.execute("UPDATE user_usage SET calculated=calculated-3600", []).unwrap();
    admit(1).unwrap();
    assert_eq!((ledger("audit-user"), ledger("peer")), (1, 50));
}

#[test]
fn personal_quota_ledger_skips_rescans_and_rescans_before_refusing() {
    let (_temp, mut config) = fixture();
    config.total_quota_bytes = 0;
    let root = config.root.join("homes/audit-user");
    db::open(&config.db).unwrap().execute("UPDATE users SET quota_bytes=1000 WHERE id='audit-user'", []).unwrap();
    fs::write(root.join("seed"), [0u8; 100]).unwrap();
    let first = mutations::check_quota(&config, Some("audit-user"), &root, "home", 100).unwrap();
    // The fresh ledger (100 used + 100 admitted) admits without walking the tree,
    // and keeps counting admitted bytes even after the reservation is retired.
    let ledger = || {
        db::open_readonly(&config.db)
            .unwrap()
            .query_row("SELECT bytes FROM user_usage WHERE user_id='audit-user'", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(ledger(), 200);
    mutations::release_quota(&config, first.as_deref());
    fs::write(root.join("published"), [0u8; 100]).unwrap();
    for _ in 0..3 {
        let r = mutations::check_quota(&config, Some("audit-user"), &root, "home", 100).unwrap();
        mutations::release_quota(&config, r.as_deref());
    }
    assert_eq!(ledger(), 500, "admitted bytes accumulate between scans");
    // A refusal rescans: deleting files frees space immediately.
    fs::remove_file(root.join("published")).unwrap();
    let big = mutations::check_quota(&config, Some("audit-user"), &root, "home", 800).unwrap();
    assert!(big.is_some(), "a stale over-count must not refuse");
    assert_eq!(ledger(), 900);
    assert_eq!(
        mutations::check_quota(&config, Some("audit-user"), &root, "home", 200).unwrap_err().to_string(),
        "quota-exceeded"
    );
}

#[test]
fn appliance_quota_ledger_admits_without_rescanning_and_rescans_before_refusing() {
    let (_temp, mut config) = fixture();
    let root = config.root.join("homes/audit-user");
    db::open(&config.db).unwrap().execute("UPDATE users SET quota_bytes=1000000000 WHERE id='audit-user'", []).unwrap();
    let base = {
        let conn = db::open_readonly(&config.db).unwrap();
        files::enforcement_total_usage_with_connection(&config, &conn).unwrap()
    };
    config.total_quota_bytes = base + 1000;
    let ledger = || {
        let raw: String = db::open_readonly(&config.db)
            .unwrap()
            .query_row("SELECT value FROM settings WHERE name='quota:appliance_ledger'", [], |r| r.get(0))
            .unwrap();
        raw.split_once(':').unwrap().0.parse::<u64>().unwrap()
    };
    let first = mutations::check_quota(&config, Some("audit-user"), &root, "home", 300).unwrap();
    mutations::release_quota(&config, first.as_deref());
    let after_first = ledger();
    assert!(after_first >= base + 300, "the admitted bytes are counted");
    let second = mutations::check_quota(&config, Some("audit-user"), &root, "home", 300).unwrap();
    mutations::release_quota(&config, second.as_deref());
    assert_eq!(ledger(), after_first + 300, "a fresh ledger is reused, not rescanned");
    // 600 bytes were admitted but never written: the rescan frees them.
    let third = mutations::check_quota(&config, Some("audit-user"), &root, "home", 600).unwrap();
    assert!(third.is_some(), "a stale over-count must not refuse");
    assert!(
        mutations::check_quota(&config, Some("audit-user"), &root, "home", 900).is_err(),
        "the pending 600 still counts"
    );
}

#[test]
fn shared_and_team_uploads_do_not_count_the_whole_folder_every_time() {
    let (_temp, config) = fixture();
    let shared = config.root.join("shared");
    fs::create_dir_all(&shared).unwrap();
    let admit = |scope: &str, root: &std::path::Path, bytes: u64| {
        mutations::check_quota(&config, Some("audit-user"), root, scope, bytes)
            .map(|id| {
                mutations::release_quota(&config, id.as_deref());
            })
            .map_err(|error| error.to_string())
    };
    let conn = db::open(&config.db).unwrap();
    let limit = |bytes: u64| {
        conn.execute("INSERT OR REPLACE INTO settings(name,value) VALUES('quota:shared_bytes',?)", [bytes.to_string()])
            .unwrap();
        mutations::forget_quota_ledger(&conn, "shared").unwrap();
    };
    let ledger = || {
        conn.query_row("SELECT value FROM settings WHERE name='quota:shared_ledger'", [], |r| r.get::<_, String>(0))
            .ok()
            .map(|raw| raw.split_once(':').unwrap().0.parse::<u64>().unwrap())
    };
    // Without a limit nothing is counted at all.
    fs::write(shared.join("a"), vec![0; 400]).unwrap();
    admit("shared", &shared, 500).unwrap();
    assert_eq!(ledger(), None);
    limit(1000);
    admit("shared", &shared, 100).unwrap();
    assert_eq!(ledger(), Some(500));
    admit("shared", &shared, 100).unwrap();
    assert_eq!(ledger(), Some(600), "the count is reused");
    // The two admitted writes never happened, so the refusal is preceded by a real count.
    admit("shared", &shared, 600).unwrap();
    assert_eq!(ledger(), Some(1000));
    fs::write(shared.join("b"), vec![0; 600]).unwrap();
    assert_eq!(admit("shared", &shared, 1).unwrap_err(), "shared-quota-exceeded");
    // Bytes written while there was no limit are seen as soon as one is set again.
    limit(0);
    fs::write(shared.join("c"), vec![0; 900]).unwrap();
    admit("shared", &shared, 900).unwrap();
    limit(2000);
    assert_eq!(admit("shared", &shared, 200).unwrap_err(), "shared-quota-exceeded");
}
