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
            conn.retire();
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
