//! Which file an open Office document belongs to.
//!
//! The document server knows a document only by a key. Everybody with the same key edits together,
//! and what it saves goes back to the file of that key. So the key must be the same for people who
//! open the same file, also after it was saved in between, and never the same for two files.
use crate::{auth, db, security};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
pub struct Session {
    /// Where the next save goes. Another file than the one that was opened, once that one had been
    /// changed by somebody else.
    pub path: String,
    /// The content the document server started from or saved last.
    pub digest: String,
}

fn fresh_key(namespace: &str, path: &str, digest: &str, salt: &str) -> String {
    let text = format!("shnas/office-key/v4\0{namespace}\0{path}\0{digest}\0{salt}");
    hex::encode(security::sha256(text.as_bytes()))[..32].to_owned()
}

/// The key to open this content with. Who only looks joins an open session but starts none.
pub fn open(db: &Path, namespace: &str, path: &str, digest: &str, edit: bool, life: i64) -> Result<String> {
    let mut conn = db::open(db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let now = auth::now();
    tx.execute("DELETE FROM office_sessions WHERE updated<=?", params![now - life])?;
    let joined = tx
        .query_row(
            "SELECT key FROM office_sessions WHERE namespace=? AND path=? AND digest=? ORDER BY updated DESC,key LIMIT 1",
            params![namespace, path, digest],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    let key = match joined {
        Some(key) => key,
        None => {
            // The document server keeps what it converted under this key, so the same content opens
            // faster next time. A session that went on from the same content has the key already.
            let key = fresh_key(namespace, path, digest, "");
            let taken: bool =
                tx.query_row("SELECT EXISTS(SELECT 1 FROM office_sessions WHERE key=?)", params![key], |r| r.get(0))?;
            if taken { fresh_key(namespace, path, digest, &security::random_token(16)) } else { key }
        }
    };
    if edit {
        tx.execute(
            "INSERT INTO office_sessions(key,namespace,path,digest,updated) VALUES(?,?,?,?,?)
             ON CONFLICT(key) DO UPDATE SET updated=excluded.updated",
            params![key, namespace, path, digest, now],
        )?;
    }
    tx.commit()?;
    Ok(key)
}

/// None for a key from before sessions were remembered.
pub fn find(conn: &Connection, key: &str, namespace: &str) -> Result<Option<Session>> {
    Ok(conn
        .query_row(
            "SELECT path,digest FROM office_sessions WHERE key=? AND namespace=?",
            params![key, namespace],
            |r| Ok(Session { path: r.get(0)?, digest: r.get(1)? }),
        )
        .optional()?)
}

pub fn saved(conn: &Connection, key: &str, namespace: &str, path: &str, digest: &str) -> Result<()> {
    conn.execute(
        "UPDATE office_sessions SET path=?,digest=?,updated=? WHERE key=? AND namespace=?",
        params![path, digest, auth::now(), key, namespace],
    )?;
    Ok(())
}

/// Everybody has closed the document.
pub fn close(conn: &Connection, key: &str, namespace: &str) -> Result<()> {
    conn.execute("DELETE FROM office_sessions WHERE key=? AND namespace=?", params![key, namespace])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_file_is_edited_together_and_two_files_never_are() {
        let folder = tempfile::tempdir().unwrap();
        let config = crate::config::Config::test(folder.path());
        db::initialize(&config).unwrap();
        let open =
            |namespace: &str, path: &str, digest: &str| open(&config.db, namespace, path, digest, true, 3600).unwrap();
        let mine = open("home:a", "new.docx", "d0");
        assert_ne!(mine, open("home:b", "new.docx", "d0"), "the same new document of two people");
        assert_ne!(mine, open("home:a", "other.docx", "d0"));
        assert_eq!(mine, open("home:a", "new.docx", "d0"));
        let conn = db::open_readonly(&config.db).unwrap();
        assert!(find(&conn, &mine, "home:b").unwrap().is_none(), "a key is worth nothing in another folder");
        drop(conn);
        let conn = rusqlite::Connection::open(&config.db).unwrap();
        saved(&conn, &mine, "home:a", "new.docx", "d1").unwrap();
        assert_eq!(mine, open("home:a", "new.docx", "d1"), "who opens it after a save joins the others");
        let restored = open("home:a", "new.docx", "d0");
        assert_ne!(mine, restored, "the older content is not what the others are editing");
        saved(&conn, &mine, "home:a", "new (2).docx", "d2").unwrap();
        assert_eq!(
            find(&conn, &mine, "home:a").unwrap(),
            Some(Session { path: "new (2).docx".into(), digest: "d2".into() })
        );
        close(&conn, &mine, "home:a").unwrap();
        assert!(find(&conn, &mine, "home:a").unwrap().is_none());
        conn.execute("UPDATE office_sessions SET updated=1", []).unwrap();
        open("home:a", "z.docx", "d0");
        let left: i64 = conn.query_row("SELECT count(*) FROM office_sessions", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 1, "forgotten sessions go away");
    }
}
