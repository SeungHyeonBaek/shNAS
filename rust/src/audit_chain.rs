//! Tamper-evident audit log.
//!
//! Every audit_log row is sealed into audit_chain with
//! mac = HMAC(key, prev_mac | id | actor_digest | action | path | detail | created).
//! Editing or deleting a sealed row breaks the chain at that row. The admin user
//! purge clears audit_log.actor_id; the keyed actor_digest keeps the row
//! verifiable without keeping the identifier. Truncating the newest rows is not
//! detectable from inside the database; export the head mac to anchor it.
use crate::{config::Config, security};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const SEAL_BATCH: i64 = 5000;

fn key(config: &Config) -> [u8; 32] {
    security::hmac_sha256(&config.secret, b"shnas/audit-chain/v1")
}

fn actor_digest(key: &[u8; 32], actor: Option<&str>) -> String {
    match actor {
        None => String::new(),
        Some(a) => hex::encode(security::hmac_sha256(key, format!("actor\0{a}").as_bytes())),
    }
}

fn mac(
    key: &[u8; 32],
    prev: &str,
    id: i64,
    actor: &str,
    action: &str,
    path: &str,
    detail: &str,
    created: i64,
) -> String {
    let mut data = Vec::with_capacity(160 + action.len() + path.len() + detail.len());
    for part in [prev, &id.to_string(), actor, action, path, detail, &created.to_string()] {
        data.extend_from_slice(&(part.len() as u64).to_be_bytes());
        data.extend_from_slice(part.as_bytes());
    }
    hex::encode(security::hmac_sha256(key, &data))
}

/// Seal up to one batch of unsealed rows. Returns the number sealed.
pub fn seal_pending(config: &Config, conn: &mut Connection) -> Result<usize> {
    let key = key(config);
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let head: Option<(i64, String)> = tx
        .query_row("SELECT audit_id,mac FROM audit_chain ORDER BY audit_id DESC LIMIT 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    let (after, mut prev) = head.unwrap_or((0, GENESIS.to_owned()));
    let rows = {
        let mut stmt =
            tx.prepare("SELECT id,actor_id,action,path,detail,created FROM audit_log WHERE id>? ORDER BY id LIMIT ?")?;
        let rows = stmt
            .query_map(params![after, SEAL_BATCH], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };
    {
        let mut insert = tx.prepare("INSERT INTO audit_chain(audit_id,actor_digest,mac) VALUES(?,?,?)")?;
        for (id, actor, action, path, detail, created) in &rows {
            let digest = actor_digest(&key, actor.as_deref());
            let next = mac(&key, &prev, *id, &digest, action, path, detail, *created);
            insert.execute(params![id, digest, next])?;
            prev = next;
        }
    }
    tx.commit()?;
    Ok(rows.len())
}

pub fn seal_all(config: &Config, conn: &mut Connection) -> Result<usize> {
    let mut total = 0;
    loop {
        let n = seal_pending(config, conn)?;
        total += n;
        if (n as i64) < SEAL_BATCH {
            return Ok(total);
        }
    }
}

/// Walk the whole chain. The first problem found is reported with its row id.
pub fn verify(config: &Config, conn: &Connection) -> Result<Value> {
    let key = key(config);
    let mut stmt = conn.prepare("SELECT l.id,l.actor_id,l.action,l.path,l.detail,l.created,c.actor_digest,c.mac FROM audit_log l LEFT JOIN audit_chain c ON c.audit_id=l.id ORDER BY l.id")?;
    let mut rows = stmt.query([])?;
    let (mut prev, mut sealed, mut unsealed, mut purged) = (GENESIS.to_owned(), 0i64, 0i64, 0i64);
    let mut failure: Option<(i64, &str)> = None;
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        let actor: Option<String> = r.get(1)?;
        let Some(stored) = r.get::<_, Option<String>>(7)? else {
            unsealed += 1;
            continue;
        };
        if unsealed > 0 {
            failure = Some((id, "unsealed-gap"));
            break;
        }
        let digest: String = r.get(6)?;
        match actor.as_deref() {
            Some(a) if actor_digest(&key, Some(a)) != digest => {
                failure = Some((id, "actor-mismatch"));
                break;
            }
            None if !digest.is_empty() => purged += 1,
            _ => {}
        }
        let expected = mac(
            &key,
            &prev,
            id,
            &digest,
            &r.get::<_, String>(2)?,
            &r.get::<_, String>(3)?,
            &r.get::<_, String>(4)?,
            r.get(5)?,
        );
        if expected != stored {
            failure = Some((id, "mac-mismatch"));
            break;
        }
        prev = stored;
        sealed += 1;
    }
    drop(rows);
    let orphans: i64 = conn.query_row(
        "SELECT count(*) FROM audit_chain c LEFT JOIN audit_log l ON l.id=c.audit_id WHERE l.id IS NULL",
        [],
        |r| r.get(0),
    )?;
    if failure.is_none() && orphans > 0 {
        let id: i64 = conn.query_row(
            "SELECT min(c.audit_id) FROM audit_chain c LEFT JOIN audit_log l ON l.id=c.audit_id WHERE l.id IS NULL",
            [],
            |r| r.get(0),
        )?;
        failure = Some((id, "row-deleted"));
    }
    Ok(match failure {
        None => json!({"ok":true,"sealed":sealed,"unsealed":unsealed,"purged_actors":purged,"head":prev}),
        Some((id, reason)) => {
            json!({"ok":false,"sealed":sealed,"unsealed":unsealed,"purged_actors":purged,"broken_at":id,"reason":reason})
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    fn setup() -> (tempfile::TempDir, Config, db::DbConnection) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        std::fs::create_dir(&root).unwrap();
        let config = Config::test(&root);
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        for i in 0..5 {
            conn.execute(
                "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)",
                params![format!("user-{i}"), "file.upload", format!("/f{i}"), "{}", 100 + i],
            )
            .unwrap();
        }
        (dir, config, conn)
    }
    #[test]
    fn sealed_chain_verifies_and_survives_purge() {
        let (_d, config, mut conn) = setup();
        assert_eq!(seal_all(&config, &mut conn).unwrap(), 5);
        assert_eq!(seal_all(&config, &mut conn).unwrap(), 0, "sealing is idempotent");
        assert_eq!(verify(&config, &conn).unwrap()["ok"], true);
        conn.execute("UPDATE audit_log SET actor_id=NULL WHERE actor_id='user-2'", []).unwrap();
        let v = verify(&config, &conn).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["purged_actors"], 1);
        conn.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES('u','login','','',200)", [])
            .unwrap();
        assert_eq!(verify(&config, &conn).unwrap()["unsealed"], 1);
    }
    #[test]
    fn edits_deletes_and_actor_swaps_are_detected() {
        for (sql, reason) in [
            ("UPDATE audit_log SET detail='{\"x\":1}' WHERE id=3", "mac-mismatch"),
            ("UPDATE audit_log SET actor_id='user-0' WHERE id=3", "actor-mismatch"),
            ("DELETE FROM audit_log WHERE id=3", "mac-mismatch"),
            ("DELETE FROM audit_log WHERE id=5", "row-deleted"),
            ("DELETE FROM audit_chain WHERE audit_id=3", "unsealed-gap"),
        ] {
            let (_d, config, mut conn) = setup();
            seal_all(&config, &mut conn).unwrap();
            conn.execute(sql, []).unwrap();
            let v = verify(&config, &conn).unwrap();
            assert_eq!(v["ok"], false, "{sql}");
            assert_eq!(v["reason"], reason, "{sql}");
        }
    }
}
