use anyhow::{bail, Context, Result};
use rusqlite::{Connection, OpenFlags};
use std::{fs, path::Path, time::Duration};

pub const SCHEMA_VERSION: i64 = 46;

pub fn open(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_FULL_MUTEX)
        .with_context(|| format!("open sqlite {}", path.display()))?;
    conn.busy_timeout(Duration::from_secs(15))?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "secure_delete", "ON")?;
    Ok(conn)
}

pub fn require_current_schema(conn: &Connection) -> Result<()> {
    let exists: i64 = conn.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'", [], |r| r.get(0))?;
    if exists == 0 { bail!("fresh-schema-not-initialized"); }
    let version: i64 = conn.query_row("SELECT COALESCE(MAX(version),0) FROM schema_migrations", [], |r| r.get(0))?;
    if version != SCHEMA_VERSION { bail!("unsupported-schema-version:{version}; expected:{SCHEMA_VERSION}"); }
    Ok(())
}
