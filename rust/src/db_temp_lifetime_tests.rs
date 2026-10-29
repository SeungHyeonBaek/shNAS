use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

struct ConnectionLifetime(Arc<AtomicBool>);
impl ConnectionLifetime {
    fn active(&self) -> i64 {
        i64::from(!self.0.load(Ordering::SeqCst))
    }
}
impl Drop for ConnectionLifetime {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn temp_connection(path: &Path, closed: Arc<AtomicBool>) -> DbConnection {
    let mut conn = open(path).unwrap();
    // Tests normally disable pooling. Exercise the real production drop path.
    conn.poolable = true;
    let lifetime = ConnectionLifetime(closed);
    conn.create_scalar_function(
        "temp_connection_active",
        0,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8,
        move |_| Ok(lifetime.active()),
    )
    .unwrap();
    conn.execute_batch(
        "PRAGMA temp_store=FILE;
         PRAGMA temp.cache_size=8;
         CREATE TEMP TABLE catalog_lifetime_shadow(body BLOB);
         INSERT INTO catalog_lifetime_shadow VALUES(zeroblob(262144));",
    )
    .unwrap();
    assert_eq!(
        conn.query_row("PRAGMA temp_store", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        conn.query_row(
            "SELECT length(body) FROM catalog_lifetime_shadow",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        262144
    );
    assert!(
        conn.query_row("PRAGMA temp.page_count", [], |row| row.get::<_, i64>(0))
            .unwrap()
            > 8
    );
    // Dropping the shadow is different from closing the SQLite connection.
    conn.execute_batch("DROP TABLE catalog_lifetime_shadow;")
        .unwrap();
    assert_eq!(
        conn.query_row("SELECT temp_connection_active()", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    conn
}

#[test]
fn retired_temp_connections_close_after_success_error_and_unwind() {
    let temporary = tempfile::tempdir().unwrap();
    let pooled_path = temporary.path().join("pooled.sqlite");
    let pooled_closed = Arc::new(AtomicBool::new(false));
    drop(temp_connection(&pooled_path, pooled_closed.clone()));
    assert!(
        !pooled_closed.load(Ordering::SeqCst),
        "the control connection must remain alive in the pool after DROP TABLE"
    );
    let pooled = CONNECTION_POOL
        .lock()
        .unwrap()
        .remove(&(pooled_path, false))
        .unwrap();
    drop(pooled);
    assert!(pooled_closed.load(Ordering::SeqCst));

    for outcome in ["success", "error", "unwind"] {
        let path = temporary.path().join(format!("{outcome}.sqlite"));
        let closed = Arc::new(AtomicBool::new(false));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
            let mut conn = temp_connection(&path, closed.clone());
            conn.prepare_catalog_observation()?;
            match outcome {
                "error" => bail!("synthetic-observation-error"),
                "unwind" => panic!("synthetic-observation-unwind"),
                _ => Ok(()),
            }
        }));
        match outcome {
            "error" => assert!(result.unwrap().is_err()),
            "unwind" => assert!(result.is_err()),
            _ => result.unwrap().unwrap(),
        }
        // SQLite invokes the real function destructor when this handle closes;
        // this checks lifetime, not only the wrapper's poolable flag.
        assert!(
            closed.load(Ordering::SeqCst),
            "{outcome} retained the SQLite TEMP connection"
        );
    }
}

#[test]
fn catalog_observation_cache_is_private_and_preserves_temp_and_durability() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("private-cache.sqlite");
    let closed = Arc::new(AtomicBool::new(false));
    let mut observation = temp_connection(&path, closed.clone());
    let existing = open(&path).unwrap();
    let default_cache: i64 = existing
        .query_row("PRAGMA main.cache_size", [], |row| row.get(0))
        .unwrap();
    assert_ne!(default_cache, -16_384);
    let unchanged_settings = |conn: &Connection| {
        [
            "temp.cache_size",
            "temp_store",
            "temp.cache_spill",
            "main.synchronous",
            "temp.synchronous",
            "secure_delete",
            "foreign_keys",
            "wal_autocheckpoint",
        ]
        .map(|name| {
            conn.query_row(&format!("PRAGMA {name}"), [], |row| row.get::<_, i64>(0))
                .unwrap()
        })
    };
    let before = unchanged_settings(&observation);
    assert_eq!(before[0], 8, "retain the fixture's explicit TEMP cache");
    assert_eq!(before[1], 1, "TEMP must remain FILE");
    assert!(before[2] > 0, "TEMP cache spilling must remain enabled");
    assert_eq!(before[3], 2, "WAL writes retain synchronous FULL");
    assert_eq!(before[5], 1, "secure deletion remains enabled");
    assert_eq!(before[6], 1, "foreign keys remain enabled");
    observation.prepare_catalog_observation().unwrap();
    assert_eq!(
        observation
            .query_row("PRAGMA main.cache_size", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        -16_384
    );
    assert_eq!(unchanged_settings(&observation), before);
    assert!(
        observation
            .query_row("PRAGMA main.cache_spill", [], |row| row.get::<_, i64>(0))
            .unwrap()
            > 0,
        "the main spill threshold may follow cache size, but spilling stays enabled"
    );
    assert_eq!(
        observation
            .query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "wal"
    );
    let newly_opened = open(&path).unwrap();
    for conn in [&existing, &newly_opened] {
        assert_eq!(
            conn.query_row("PRAGMA main.cache_size", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            default_cache,
            "existing and newly opened ordinary connections keep their default cache"
        );
    }
    drop(observation);
    assert!(
        closed.load(Ordering::SeqCst),
        "the enlarged cache must close with its SQLite handle, not enter the pool"
    );
    assert!(!CONNECTION_POOL.lock().unwrap().contains_key(&(path, false)));
}
