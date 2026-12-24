//! The update button. This server only leaves a request for the host's updater service
//! (`scripts/update.py --agent`): "look again" or "install the version the administrator saw".
//! It cannot name a source, a command or an older version, so taking over this process does
//! not give more than starting an update that is offered anyway.
use crate::{auth, db};
use anyhow::{Result, bail};
use axum::http::StatusCode;
use rusqlite::params;
use serde_json::{Value, json};
use std::{
    fs::OpenOptions,
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const DESK: &str = ".updater";
const REQUEST: &str = ".updater/inbox/request.json";
const MAX_STATUS: u64 = 64 * 1024;

fn status(root: &Path) -> Value {
    report(root, "status.json")
}
/// What the host's service says about its work, in a file only that service can write.
pub fn report(root: &Path, name: &str) -> Value {
    let Ok(file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(root.join(DESK).join(name))
    else {
        return Value::Null;
    };
    let mut raw = Vec::new();
    if file.take(MAX_STATUS).read_to_end(&mut raw).is_err() {
        return Value::Null;
    }
    serde_json::from_slice::<Value>(&raw).ok().filter(|value| value["v"] == 1).unwrap_or(Value::Null)
}

pub fn desk_ready(root: &Path) -> bool {
    root.join(DESK).join("inbox").is_dir()
}
pub fn waiting(root: &Path) -> bool {
    root.join(REQUEST).exists()
}
/// The host's service is stopped after three hours; a state older than that is nobody's any more.
const LONGEST: i64 = 3 * 3600 + 600;
/// One request at a time, whatever it is about.
pub fn busy(root: &Path) -> bool {
    let parts = report(root, "components.json");
    let alive = parts["changed"].as_i64().is_none_or(|since| auth::now() - since < LONGEST);
    waiting(root)
        || matches!(status(root)["state"].as_str(), Some("building" | "switching"))
        || alive && matches!(parts["state"].as_str(), Some("preparing" | "switching"))
}
/// Leaves a request where the host's service finds it. `record` is who asked, for what and about
/// what: it is written first, so nothing happens to this machine without a trace.
pub fn leave(root: &Path, database: &Path, record: Option<(&str, &str, &str)>, message: &Value) -> Result<()> {
    if let Some((actor, action, detail)) = record {
        db::open(database)?.execute(
            "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,'',?,?)",
            params![actor, action, detail, auth::now()],
        )?;
    }
    let fresh = root.join(DESK).join("inbox").join(format!("{}.new", uuid::Uuid::new_v4()));
    let mut file =
        OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&fresh)?;
    file.write_all(message.to_string().as_bytes())?;
    std::fs::rename(&fresh, root.join(REQUEST))?;
    Ok(())
}

/// `source_build` is set by compose.build.yaml: only an install built from source updates this way.
pub fn view(root: &Path, source_build: bool) -> Value {
    json!({"v": 1, "version": env!("CARGO_PKG_VERSION"), "supported": source_build, "installed": desk_ready(root),
        "waiting": waiting(root), "status": status(root)})
}

pub fn request(root: &Path, database: &Path, actor: &str, body: &Value, source_build: bool) -> Result<Value> {
    let fields = body.as_object().map_or(0, |fields| fields.len());
    let message = match (body["v"].as_i64(), body["action"].as_str(), body["revision"].as_str(), fields) {
        (Some(1), Some("check"), None, 2) => json!({"action": "check"}),
        (Some(1), Some("apply"), Some(revision), 3)
            if revision.len() == 40 && revision.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
        {
            json!({"action": "apply", "revision": revision})
        }
        _ => bail!("invalid-request"),
    };
    if !source_build || !desk_ready(root) {
        bail!("update-not-installed")
    }
    let now = status(root);
    if busy(root) {
        bail!("update-busy")
    }
    if message["action"] == "apply" {
        if now["latest"] != message["revision"] || now["count"].as_i64().unwrap_or(0) < 1 {
            bail!("update-plan-changed")
        }
    }
    let record = message["revision"].as_str().map(|revision| (actor, "system.update.requested", revision));
    leave(root, database, record, &message)?;
    Ok(view(root, source_build))
}

pub fn failure(error: &anyhow::Error) -> axum::response::Response {
    let code = error.to_string();
    let status = match code.as_str() {
        "invalid-request" => StatusCode::BAD_REQUEST,
        "update-not-installed" | "update-busy" | "update-plan-changed" => StatusCode::CONFLICT,
        _ => return auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    };
    auth::v2_error(&code, status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_offered_version_can_be_requested() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, database) = (tmp.path(), tmp.path().join(".shnas.db"));
        rusqlite::Connection::open(&database)
            .unwrap()
            .execute_batch("CREATE TABLE audit_log(actor_id,action,path,detail,created)")
            .unwrap();
        let ask = |body: Value| request(root, &database, "boss", &body, true).map_err(|error| error.to_string());
        let (seen, other) = ("a".repeat(40), "b".repeat(40));
        assert_eq!(ask(json!({"v":1,"action":"check"})).unwrap_err(), "update-not-installed");
        std::fs::create_dir_all(tmp.path().join(".updater/inbox")).unwrap();
        assert_eq!(
            request(root, &database, "boss", &json!({"v":1,"action":"check"}), false).unwrap_err().to_string(),
            "update-not-installed"
        );
        for body in [
            json!({"v":1,"action":"run"}),
            json!({"v":1,"action":"apply"}),
            json!({"v":1,"action":"apply","revision":"main"}),
            json!({"v":1,"action":"check","url":"x"}),
            json!([]),
        ] {
            assert_eq!(ask(body).unwrap_err(), "invalid-request");
        }
        assert_eq!(ask(json!({"v":1,"action":"apply","revision":seen})).unwrap_err(), "update-plan-changed");
        let tell = |value: Value| std::fs::write(tmp.path().join(".updater/status.json"), value.to_string()).unwrap();
        tell(json!({"v":1,"state":"idle","latest":seen,"count":2}));
        assert_eq!(ask(json!({"v":1,"action":"apply","revision":other})).unwrap_err(), "update-plan-changed");
        assert_eq!(ask(json!({"v":1,"action":"apply","revision":seen})).unwrap()["waiting"], true);
        let sent: Value = serde_json::from_slice(&std::fs::read(tmp.path().join(REQUEST)).unwrap()).unwrap();
        assert_eq!(sent, json!({"action":"apply","revision":seen}));
        assert_eq!(ask(json!({"v":1,"action":"check"})).unwrap_err(), "update-busy");
        std::fs::remove_file(tmp.path().join(REQUEST)).unwrap();
        tell(json!({"v":1,"state":"building","latest":seen,"count":2}));
        assert_eq!(ask(json!({"v":1,"action":"check"})).unwrap_err(), "update-busy");
        std::fs::remove_file(tmp.path().join(".updater/status.json")).unwrap();
        std::os::unix::fs::symlink(&database, tmp.path().join(".updater/status.json")).unwrap();
        assert_eq!(view(root, true)["status"], Value::Null);
    }
}
