//! Recovery evidence from the local catalog, not a live remote availability test.
//! A successful upload or a verify-only request is never promoted to a tested restore.
use crate::{auth, config::Config, db};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

const MAX_SCHEDULES: usize = 500;
const MAX_TEST_AGE: i64 = 7 * 86400;

fn safe_error(raw: &str) -> &'static str {
    // Never expose credentials, paths, subprocess diagnostics or arbitrary HTML.
    match raw.split(':').next().unwrap_or("") {
        "backup-auth-required" => "reauthorize-backup-target",
        "backup-target-unavailable" => "check-backup-target",
        "backup-space-exhausted" | "backup-no-space" => "check-backup-capacity",
        "backup-permission-denied" => "check-backup-permissions",
        "backup-timeout" => "check-backup-connectivity",
        "backup-authentication-failed" | "backup-content-hash-mismatch" | "backup-integrity-failed" => {
            "inspect-backup-integrity"
        }
        _ => "review-backup-settings",
    }
}

pub fn report(config: &Config) -> Result<Value> {
    report_at(config, auth::now())
}

fn report_at(config: &Config, now: i64) -> Result<Value> {
    let mut conn = db::open_readonly(&config.db)?;
    // All rows describe one committed state, even if a worker finishes concurrently.
    let tx = conn.transaction()?;
    let total: i64 = tx.query_row("SELECT count(*) FROM backup_schedules WHERE deleted=0", [], |r| r.get(0))?;
    let active: i64 =
        tx.query_row("SELECT count(*) FROM backup_schedules WHERE deleted=0 AND enabled=1", [], |r| r.get(0))?;
    let schedules = {
        let mut q = tx.prepare_cached("SELECT id,scope,target,repository_id,source_owner_id,enabled,interval_seconds,COALESCE(last_state,'') FROM backup_schedules WHERE deleted=0 ORDER BY enabled DESC,created,id LIMIT ?")?;
        let rows = q
            .query_map([MAX_SCHEDULES as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, i64>(5)? != 0,
                    r.get::<_, i64>(6)?,
                    r.get::<_, String>(7)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };
    let mut items = Vec::with_capacity(schedules.len());
    let mut failed = 0i64;
    let mut stale = 0i64;
    let mut missing = 0i64;
    let mut unverified = 0i64;
    let mut verified = 0i64;
    let mut drill_failed = 0i64;
    let mut last_success: Option<i64> = None;
    for (id, scope, target, repository, owner, enabled, interval, last_state) in schedules {
        let freshness = interval.saturating_mul(2).max(86400);
        let mut q=tx.prepare_cached("SELECT id,snapshot_id,started,finished,files,logical_bytes,format_version FROM backup_runs WHERE schedule_id=?1 AND repository_id=?2 AND target=?3 AND scope=?4 AND source_owner_id=?5 AND state='succeeded' AND pruned=0 AND snapshot_id IS NOT NULL AND snapshot_id<>'' AND started>0 AND finished>=started AND finished<=?6 ORDER BY finished DESC,started DESC,id DESC LIMIT 1")?;
        let backup=q.query_row(params![id,repository,target,scope,owner,now], |r|Ok(json!({"id":r.get::<_,String>(0)?,"snapshot_id":r.get::<_,String>(1)?,"started":r.get::<_,i64>(2)?,"finished":r.get::<_,i64>(3)?,"files":r.get::<_,Option<i64>>(4)?,"logical_bytes":r.get::<_,Option<i64>>(5)?,"format_version":r.get::<_,Option<i64>>(6)?}))).optional()?;
        drop(q);
        let mut q=tx.prepare_cached("SELECT d.id,d.snapshot_id,b.started,b.finished,d.finished,d.files,d.logical_bytes,d.verify_ms,d.restore_ms,d.rto_ms FROM backup_restore_drills d JOIN backup_runs b ON b.schedule_id=d.schedule_id AND b.repository_id=d.repository_id AND b.target=d.target AND b.snapshot_id=d.snapshot_id AND b.scope=d.scope AND b.source_owner_id=d.source_owner_id AND b.finished=d.backup_finished WHERE b.schedule_id=?1 AND b.repository_id=?2 AND b.target=?3 AND b.scope=?4 AND b.source_owner_id=?5 AND b.state='succeeded' AND b.pruned=0 AND b.started>0 AND b.finished>=b.started AND b.finished<=?6 AND d.state='succeeded' AND d.started>=b.finished AND d.finished>=d.started AND d.finished<=?6 AND d.files>=0 AND d.logical_bytes>=0 AND d.files=b.files AND d.logical_bytes=b.logical_bytes AND d.format_version=b.format_version AND d.format_version>0 AND d.verify_ms>=0 AND d.restore_ms>=0 AND d.rto_ms>=d.verify_ms+d.restore_ms AND typeof(b.started)='integer' AND typeof(b.finished)='integer' AND typeof(d.started)='integer' AND typeof(d.finished)='integer' AND typeof(d.files)='integer' AND typeof(d.logical_bytes)='integer' AND typeof(d.format_version)='integer' AND typeof(d.verify_ms)='integer' AND typeof(d.restore_ms)='integer' AND typeof(d.rto_ms)='integer' ORDER BY b.finished DESC,d.finished DESC,d.id DESC LIMIT 1")?;
        let proof=q.query_row(params![id,repository,target,scope,owner,now], |r|Ok(json!({"id":r.get::<_,String>(0)?,"snapshot_id":r.get::<_,String>(1)?,"snapshot_started":r.get::<_,i64>(2)?,"backup_finished":r.get::<_,i64>(3)?,"tested_at":r.get::<_,i64>(4)?,"files":r.get::<_,i64>(5)?,"logical_bytes":r.get::<_,i64>(6)?,"verify_ms":r.get::<_,i64>(7)?,"restore_ms":r.get::<_,i64>(8)?,"rto_ms":r.get::<_,i64>(9)?}))).optional()?;
        drop(q);
        let mut q=tx.prepare_cached("SELECT id,state,created FROM backup_restore_drills WHERE schedule_id=?1 AND repository_id=?2 AND target=?3 AND scope=?4 AND source_owner_id=?5 AND snapshot_id=?6 AND backup_finished=?7 AND created<=?8 ORDER BY created DESC,id DESC LIMIT 1")?;
        let attempt = q
            .query_row(
                params![
                    id,
                    repository,
                    target,
                    scope,
                    owner,
                    backup.as_ref().and_then(|b| b["snapshot_id"].as_str()),
                    backup.as_ref().and_then(|b| b["finished"].as_i64()),
                    now
                ],
                |r| Ok(json!({"id":r.get::<_,String>(0)?,"state":r.get::<_,String>(1)?,"created":r.get::<_,i64>(2)?})),
            )
            .optional()?;
        drop(q);
        let age = backup.as_ref().and_then(|v| v["started"].as_i64()).map(|at| now.saturating_sub(at));
        let tested_age = proof.as_ref().and_then(|v| v["snapshot_started"].as_i64()).map(|at| now.saturating_sub(at));
        // A retained historical proof is useful evidence, but a newer failed,
        // incomplete or queued attempt cannot inherit its current assurance.
        let current_test = match (&backup, &proof, &attempt) {
            (Some(b), Some(p), Some(a)) => {
                b["snapshot_id"] == p["snapshot_id"]
                    && b["finished"] == p["backup_finished"]
                    && a["id"] == p["id"]
                    && a["state"] == "succeeded"
                    && p["tested_at"].as_i64().is_some_and(|at| now.saturating_sub(at) <= MAX_TEST_AGE)
            }
            _ => false,
        };
        let latest_test_failed = attempt.as_ref().is_some_and(|v| v["state"] == "failed");
        let mut issues = Vec::new();
        if last_state == "failed" {
            issues.push("backup-failed")
        }
        if backup.is_none() {
            issues.push("no-retained-backup")
        } else if age.is_some_and(|a| a > freshness) {
            issues.push("backup-stale")
        }
        if !current_test {
            issues.push("latest-backup-not-restore-tested")
        }
        if latest_test_failed {
            issues.push("latest-restore-test-failed")
        }
        let recovery_state = if !enabled {
            "paused"
        } else if backup.is_none() {
            "no-retained-backup"
        } else if !issues.is_empty() {
            "attention"
        } else {
            "evidence-current"
        };
        let action = if last_state == "failed" {
            let mut q=tx.prepare_cached("SELECT COALESCE(detail,'') FROM backup_runs WHERE schedule_id=? AND repository_id=? AND target=? AND scope=? AND source_owner_id=? AND state='failed' ORDER BY started DESC,id DESC LIMIT 1")?;
            let detail = q
                .query_row(params![id, repository, target, scope, owner], |r| r.get::<_, String>(0))
                .optional()?
                .unwrap_or_default();
            safe_error(&detail)
        } else if backup.is_none() || age.is_some_and(|a| a > freshness) {
            "run-backup"
        } else if !current_test || latest_test_failed {
            "run-isolated-restore-test"
        } else {
            "keep-testing-recovery"
        };
        if enabled {
            if last_state == "failed" {
                failed += 1
            }
            if backup.is_none() {
                missing += 1
            }
            if backup.is_none() || age.is_some_and(|a| a > freshness) {
                stale += 1
            }
            if current_test {
                verified += 1
            } else {
                unverified += 1
            }
            if latest_test_failed {
                drill_failed += 1
            }
            if let Some(at) = backup.as_ref().and_then(|b| b["finished"].as_i64()) {
                last_success = Some(last_success.map_or(at, |v| v.max(at)))
            }
        }
        items.push(json!({"id":id,"scope":scope,"source_owner_id":owner,"enabled":enabled,"status":recovery_state,"issues":issues,"next_action":action,"backup":backup,"restore_test":proof,"latest_test_attempt":attempt,"latest_backup_tested":current_test,"backup_age_seconds":age,"tested_snapshot_age_seconds":tested_age,"freshness_limit_seconds":freshness}));
    }
    tx.commit()?;
    let truncated = total > MAX_SCHEDULES as i64;
    let summary = json!({"total_schedules":total,"active":active,"assessed":items.len(),"failed":failed,"stale":stale,"missing":missing,"unverified":unverified,"latest_tested":verified,"drill_failed":drill_failed,"last_success":last_success});
    let status = if truncated {
        "incomplete"
    } else if active == 0 {
        "not-configured"
    } else if failed + stale + unverified + drill_failed > 0 {
        "attention"
    } else {
        "evidence-current"
    };
    Ok(
        json!({"v":1,"status":status,"checked_at":now,"evidence_source":"local-catalog","remote_checked":false,"truncated":truncated,"restore_test_max_age_seconds":MAX_TEST_AGE,"summary":summary,"schedules":items}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Config) {
        let d = tempfile::tempdir().unwrap();
        let c = Config::test(d.path());
        db::initialize(&c).unwrap();
        let q = db::open(&c.db).unwrap();
        q.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('u','u','admin','x',0,'active',1)",[]).unwrap();
        q.execute("INSERT INTO backup_schedules(id,scope,target,interval_seconds,keep_count,enabled,next_run,created,created_by,repository_id,source_owner_id,deleted) VALUES('s','home','file:///synthetic',3600,2,1,1,1,'u','r','u',0)",[]).unwrap();
        drop(q);
        (d, c)
    }
    fn backup(c: &Config, id: &str, at: i64) {
        db::open(&c.db).unwrap().execute("INSERT INTO backup_runs(id,schedule_id,scope,target,state,started,finished,repository_id,snapshot_id,source_owner_id,files,logical_bytes,format_version,pruned) VALUES(?,'s','home','file:///synthetic','succeeded',?,?,'r',?,'u',2,20,3,0)",params![id,at-10,at,id]).unwrap();
    }
    fn drill(c: &Config, snapshot: &str, at: i64) {
        db::open(&c.db).unwrap().execute("INSERT INTO backup_restore_drills(id,schedule_id,repository_id,target,snapshot_id,scope,source_owner_id,backup_finished,state,created,started,finished,updated,files,logical_bytes,format_version,verify_ms,restore_ms,rto_ms) VALUES(?,'s','r','file:///synthetic',?,'home','u',?,'succeeded',?,?,?, ?,2,20,3,1,2,3)",params![format!("d-{snapshot}"),snapshot,at,at+1,at+1,at+2,at+2]).unwrap();
    }
    fn one(v: &Value) -> &Value {
        &v["schedules"][0]
    }
    #[test]
    fn no_backup_is_not_healthy() {
        let (_d, c) = fixture();
        assert_eq!(one(&report_at(&c, 1000).unwrap())["status"], "no-retained-backup");
    }
    #[test]
    fn backup_without_drill_is_unverified() {
        let (_d, c) = fixture();
        backup(&c, "b", 900);
        let v = report_at(&c, 1000).unwrap();
        assert_eq!(v["summary"]["unverified"], 1);
        assert!(one(&v)["restore_test"].is_null());
    }
    #[test]
    fn exact_retained_restore_evidence_is_current() {
        let (_d, c) = fixture();
        backup(&c, "b", 900);
        drill(&c, "b", 900);
        let v = report_at(&c, 1000).unwrap();
        assert_eq!(v["status"], "evidence-current");
        assert_eq!(one(&v)["tested_snapshot_age_seconds"], 110);
        assert_eq!(v["remote_checked"], false);
    }
    #[test]
    fn newer_backup_is_not_certified_by_older_drill() {
        let (_d, c) = fixture();
        backup(&c, "b", 800);
        drill(&c, "b", 800);
        backup(&c, "c", 900);
        let v = report_at(&c, 1000).unwrap();
        assert_eq!(one(&v)["latest_backup_tested"], false);
        assert_eq!(one(&v)["restore_test"]["snapshot_id"], "b");
    }
    #[test]
    fn pruning_invalidates_prior_proof() {
        let (_d, c) = fixture();
        backup(&c, "b", 900);
        drill(&c, "b", 900);
        db::open(&c.db).unwrap().execute("UPDATE backup_runs SET pruned=1", []).unwrap();
        let v = report_at(&c, 1000).unwrap();
        assert!(one(&v)["restore_test"].is_null());
        assert_eq!(v["summary"]["missing"], 1);
    }
    #[test]
    fn cross_repository_proof_is_rejected() {
        let (_d, c) = fixture();
        backup(&c, "b", 900);
        drill(&c, "b", 900);
        db::open(&c.db).unwrap().execute("UPDATE backup_restore_drills SET repository_id='other'", []).unwrap();
        assert!(one(&report_at(&c, 1000).unwrap())["restore_test"].is_null());
    }
    #[test]
    fn source_mismatch_proof_is_rejected() {
        let (_d, c) = fixture();
        backup(&c, "b", 900);
        drill(&c, "b", 900);
        db::open(&c.db).unwrap().execute("UPDATE backup_restore_drills SET source_owner_id='other'", []).unwrap();
        assert!(one(&report_at(&c, 1000).unwrap())["restore_test"].is_null());
    }
    #[test]
    fn incomplete_success_receipt_is_not_evidence() {
        let (_d, c) = fixture();
        backup(&c, "b", 900);
        drill(&c, "b", 900);
        db::open(&c.db).unwrap().execute("UPDATE backup_restore_drills SET restore_ms=NULL", []).unwrap();
        assert!(one(&report_at(&c, 1000).unwrap())["restore_test"].is_null());
    }
    #[test]
    fn future_evidence_fails_closed() {
        let (_d, c) = fixture();
        backup(&c, "b", 1100);
        drill(&c, "b", 1100);
        let v = report_at(&c, 1000).unwrap();
        assert!(one(&v)["backup"].is_null());
        assert!(one(&v)["restore_test"].is_null());
    }
    #[test]
    fn stale_snapshot_does_not_become_fresh_when_tested() {
        let (_d, c) = fixture();
        backup(&c, "b", 100);
        drill(&c, "b", 100);
        let q = db::open(&c.db).unwrap();
        q.execute("UPDATE backup_restore_drills SET created=100000,started=100000,finished=100001", []).unwrap();
        drop(q);
        let v = report_at(&c, 100002).unwrap();
        assert_eq!(v["summary"]["stale"], 1);
        assert_ne!(v["status"], "evidence-current");
    }
    #[test]
    fn paused_schedules_do_not_contribute_to_active_assurance() {
        let (_d, c) = fixture();
        db::open(&c.db).unwrap().execute("UPDATE backup_schedules SET enabled=0", []).unwrap();
        let v = report_at(&c, 1000).unwrap();
        assert_eq!(v["status"], "not-configured");
        assert_eq!(v["summary"]["missing"], 0);
        assert_eq!(one(&v)["status"], "paused");
    }
    #[test]
    fn deleted_schedules_are_not_reported() {
        let (_d, c) = fixture();
        db::open(&c.db).unwrap().execute("UPDATE backup_schedules SET deleted=1", []).unwrap();
        assert!(report_at(&c, 1000).unwrap()["schedules"].as_array().unwrap().is_empty());
    }
    #[test]
    fn error_remediation_never_echoes_diagnostics() {
        assert_eq!(safe_error("backup-auth-required: token=secret"), "reauthorize-backup-target");
        assert_eq!(safe_error("<script>secret</script>"), "review-backup-settings");
    }
    #[test]
    fn report_does_not_mutate_catalog() {
        let (_d, c) = fixture();
        backup(&c, "b", 900);
        let q = db::open(&c.db).unwrap();
        let version: i64 = q.query_row("PRAGMA data_version", [], |r| r.get(0)).unwrap();
        for _ in 0..3 {
            report_at(&c, 1000).unwrap();
        }
        let after: i64 = q.query_row("PRAGMA data_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, after);
    }
    fn qa12_attempt(c: &Config, id: &str, state: &str, finished: i64, backup_finished: i64) {
        db::open(&c.db).unwrap().execute("INSERT INTO backup_restore_drills(id,schedule_id,repository_id,target,snapshot_id,scope,source_owner_id,backup_finished,state,created,started,finished,updated,files,logical_bytes,format_version,verify_ms,restore_ms,rto_ms) VALUES(?,'s','r','file:///synthetic','b','home','u',?,?,930,931,?,?,2,20,3,1,2,3)",params![id,backup_finished,state,finished,finished]).unwrap();
    }
    #[test]
    fn qa12_new_failed_test_withdraws_old_assurance() {
        let (_d, c) = fixture();
        backup(&c, "b", 900);
        drill(&c, "b", 900);
        qa12_attempt(&c, "later", "failed", 950, 900);
        let v = report_at(&c, 1000).unwrap();
        assert_eq!(v["summary"]["latest_tested"], 0);
        assert_eq!(one(&v)["latest_backup_tested"], false);
        assert!(one(&v)["restore_test"].is_object(), "keep historical proof, not current assurance");
    }
    #[test]
    fn qa12_different_backup_finished_does_not_poison_current_test() {
        let (_d, c) = fixture();
        backup(&c, "b", 900);
        drill(&c, "b", 900);
        qa12_attempt(&c, "different-run", "failed", 950, 899);
        let v = report_at(&c, 1000).unwrap();
        assert_eq!(v["status"], "evidence-current");
        assert_eq!(v["summary"]["drill_failed"], 0);
    }
    #[test]
    fn qa12_new_incomplete_success_does_not_reuse_old_proof() {
        let (_d, c) = fixture();
        backup(&c, "b", 900);
        drill(&c, "b", 900);
        qa12_attempt(&c, "incomplete", "succeeded", 950, 900);
        db::open(&c.db)
            .unwrap()
            .execute("UPDATE backup_restore_drills SET restore_ms=NULL WHERE id='incomplete'", [])
            .unwrap();
        let v = report_at(&c, 1000).unwrap();
        assert_eq!(one(&v)["latest_backup_tested"], false);
    }
    #[test]
    fn qa12_stale_untested_backup_requests_new_backup_first() {
        let (_d, c) = fixture();
        backup(&c, "b", 100);
        let v = report_at(&c, 100000).unwrap();
        assert_eq!(one(&v)["next_action"], "run-backup");
    }
    #[test]
    fn qa12_integrity_failure_is_not_remote_reauthorization() {
        assert_eq!(safe_error("backup-authentication-failed"), "inspect-backup-integrity");
        assert_eq!(safe_error("backup-content-hash-mismatch"), "inspect-backup-integrity");
        assert_eq!(safe_error("backup-auth-required"), "reauthorize-backup-target");
    }
    #[test]
    fn qa12_noninteger_drill_metric_does_not_abort_all_reports() {
        let (_d, c) = fixture();
        backup(&c, "b", 900);
        drill(&c, "b", 900);
        db::open(&c.db).unwrap().execute("UPDATE backup_restore_drills SET rto_ms='invalid-metric'", []).unwrap();
        let v = report_at(&c, 1000).expect("invalid proof is excluded, not accepted and not a global outage");
        assert_eq!(one(&v)["latest_backup_tested"], false);
    }
}
