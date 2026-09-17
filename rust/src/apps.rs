//! App registry: optional capabilities installed on top of a lean core.
//!
//! The core keeps files, sharing, WebDAV and recovery. Everything optional is an
//! app: a document editor, a virus scanner, a viewer. Installing an app does not
//! load third-party code into this process. An app declares the capabilities it
//! provides, and the operator points it at an endpoint that a sidecar container
//! serves. shNAS then routes to that endpoint through code it already owns.
//!
//! That boundary is the whole point. A hostile or broken app can return bad data
//! to a feature the operator explicitly enabled, but it cannot read the database,
//! touch the filesystem, or widen its own permissions.
use crate::{auth::{self, SessionUser}, config::Config, db, perf};
use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// Capabilities an app may declare. Anything outside this list is refused at
/// install time, so a manifest cannot invent a permission the core does not
/// understand and then be treated as if it had been granted.
pub const CAPABILITIES: [&str; 7] = [
    "scan.files",
    "quarantine.write",
    "documents.preview",
    "documents.edit",
    "documents.convert",
    "search.enrich",
    "calendar.google.sync",
];

const KINDS: [&str; 4] = ["editor", "scanner", "viewer", "integration"];

fn valid_id(id: &str) -> bool {
    (2..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// An endpoint must be a bare host:port that resolves to a private destination.
///
/// Apps run as sidecars on the appliance network. Refusing public hosts keeps an
/// operator from turning an installed app into an outbound tunnel for file
/// contents, and refusing schemes keeps the value unambiguous for callers that
/// build a socket address from it.
fn valid_endpoint(endpoint: &str) -> bool {
    if endpoint.is_empty() || endpoint.len() > 512 || endpoint.contains("://") || endpoint.contains('/') { return false }
    let Some((host, port)) = endpoint.rsplit_once(':') else { return false };
    if host.is_empty() || port.is_empty() || port.parse::<u16>().map(|v| v == 0).unwrap_or(true) { return false }
    if host.eq_ignore_ascii_case("localhost") { return true }
    if let Ok(address) = host.parse::<std::net::IpAddr>() {
        return match address {
            std::net::IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
            std::net::IpAddr::V6(v6) => v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00,
        };
    }
    // Container DNS names such as `shnas-clamav` are single labels on the
    // appliance network; a dotted public name is not accepted.
    !host.contains('.') && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn declared_capabilities(raw: &str) -> Result<BTreeSet<String>> {
    let parsed: Value = serde_json::from_str(raw).context("invalid-app-capabilities")?;
    let list = parsed.as_array().context("invalid-app-capabilities")?;
    let mut set = BTreeSet::new();
    for item in list {
        let name = item.as_str().context("invalid-app-capabilities")?;
        if !CAPABILITIES.contains(&name) { bail!("unknown-app-capability:{name}") }
        set.insert(name.to_owned());
    }
    Ok(set)
}

/// Everything the store can offer, with install state folded in.
pub fn catalog(config: &Config) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let rows = {
    let mut statement = conn.prepare(
        "SELECT c.id,c.source,c.name,c.summary,c.version,c.kind,c.capabilities,c.manifest,
                i.state,i.version,i.endpoint,i.health,i.health_checked,i.last_error,i.granted
           FROM app_catalog c LEFT JOIN app_installs i ON i.app_id=c.id
          ORDER BY c.kind,c.id",
    )?;
    statement.query_map([], |r| {
        let manifest: Value = serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_else(|_| json!({}));
        let installed_state: Option<String> = r.get(8)?;
        Ok(json!({
            "id": r.get::<_, String>(0)?,
            "source": r.get::<_, String>(1)?,
            "name": r.get::<_, String>(2)?,
            "summary": r.get::<_, String>(3)?,
            "version": r.get::<_, String>(4)?,
            "kind": r.get::<_, String>(5)?,
            "capabilities": serde_json::from_str::<Value>(&r.get::<_, String>(6)?).unwrap_or_else(|_| json!([])),
            "runtime": manifest.get("runtime").and_then(Value::as_str).unwrap_or("sidecar"),
            "oauth": manifest.get("oauth").and_then(Value::as_bool).unwrap_or(false),
            "installed": installed_state.is_some(),
            "state": installed_state.unwrap_or_else(|| "available".into()),
            "installed_version": r.get::<_, Option<String>>(9)?,
            "endpoint": r.get::<_, Option<String>>(10)?.unwrap_or_default(),
            "health": r.get::<_, Option<String>>(11)?.unwrap_or_else(|| "unknown".into()),
            "health_checked": r.get::<_, Option<i64>>(12)?.unwrap_or(0),
            "last_error": r.get::<_, Option<String>>(13)?.unwrap_or_default(),
            "granted": serde_json::from_str::<Value>(&r.get::<_, Option<String>>(14)?.unwrap_or_else(|| "[]".into())).unwrap_or_else(|_| json!([])),
        }))
    })?.filter_map(Result::ok).collect::<Vec<_>>()
    };
    drop(conn);
    Ok(json!({"v": 1, "capabilities": CAPABILITIES, "apps": rows}))
}

/// Install or update an app.
///
/// `granted` is the set of capabilities the operator agrees to. It must be a
/// subset of what the app declares, so an install can narrow an app but never
/// widen it beyond its own manifest.
pub fn install(config: &Config, actor: &SessionUser, id: &str, endpoint: &str, granted: Option<&Value>, settings: Option<&Value>) -> Result<Value> {
    if actor.role != "admin" { bail!("forbidden") }
    if !valid_id(id) { bail!("invalid-app-id") }
    let conn = db::open(&config.db)?;
    let entry = conn.query_row(
        "SELECT version,capabilities,kind,manifest FROM app_catalog WHERE id=?",
        params![id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)),
    ).optional()?.context("app-not-found")?;
    let declared = declared_capabilities(&entry.1)?;
    if !KINDS.contains(&entry.2.as_str()) { bail!("invalid-app-kind") }
    let manifest: Value = serde_json::from_str(&entry.3).unwrap_or_else(|_| json!({}));
    let core = manifest.get("runtime").and_then(Value::as_str) == Some("core");
    if !core && !valid_endpoint(endpoint) { bail!("invalid-app-endpoint") }
    if core && !endpoint.trim().is_empty() { bail!("invalid-app-endpoint") }

    let requested: BTreeSet<String> = match granted {
        Some(value) => {
            let list = value.as_array().context("invalid-app-grant")?;
            let mut set = BTreeSet::new();
            for item in list {
                let name = item.as_str().context("invalid-app-grant")?;
                if !declared.contains(name) { bail!("capability-not-declared:{name}") }
                set.insert(name.to_owned());
            }
            set
        }
        None => declared.clone(),
    };
    if requested.is_empty() { bail!("app-grant-required") }

    let settings_text = match settings {
        Some(value) => {
            if !value.is_object() { bail!("invalid-app-settings") }
            let text = serde_json::to_string(value)?;
            if text.len() > 16384 { bail!("app-settings-too-large") }
            text
        }
        None => "{}".to_owned(),
    };
    let granted_text = serde_json::to_string(&requested.iter().collect::<Vec<_>>())?;
    let now = auth::now();
    conn.execute(
        "INSERT INTO app_installs(app_id,state,version,settings,granted,endpoint,health,health_checked,last_error,installed_by,installed,updated) VALUES(?,'installed',?,?,?,?,'unknown',0,'',?,?,?) ON CONFLICT(app_id) DO UPDATE SET state='installed',version=excluded.version,settings=excluded.settings,granted=excluded.granted,endpoint=excluded.endpoint,health='unknown',health_checked=0,last_error='',updated=excluded.updated",
        params![id, entry.0, settings_text, granted_text, endpoint, actor.id, now, now],
    )?;
    drop(conn);
    crate::mutations::audit_event(config, &actor.id, "app.installed", id, json!({"endpoint": endpoint, "granted": requested.iter().collect::<Vec<_>>()}))?;
    invalidate();
    perf::app_installed();
    Ok(json!({"v": 1, "id": id, "state": "installed", "granted": requested.iter().collect::<Vec<_>>()}))
}

/// Enable or disable an installed app without losing its configuration.
pub fn set_state(config: &Config, actor: &SessionUser, id: &str, enabled: bool) -> Result<Value> {
    if actor.role != "admin" { bail!("forbidden") }
    if !valid_id(id) { bail!("invalid-app-id") }
    let state = if enabled { "installed" } else { "disabled" };
    let conn = db::open(&config.db)?;
    let changed = conn.execute("UPDATE app_installs SET state=?,updated=? WHERE app_id=?", params![state, auth::now(), id])?;
    if changed == 0 { bail!("app-not-installed") }
    drop(conn);
    invalidate();
    crate::mutations::audit_event(config, &actor.id, if enabled { "app.enabled" } else { "app.disabled" }, id, json!({}))?;
    Ok(json!({"v": 1, "id": id, "state": state}))
}

/// Remove an install. The catalog entry stays so it can be reinstalled.
pub fn uninstall(config: &Config, actor: &SessionUser, id: &str) -> Result<Value> {
    if actor.role != "admin" { bail!("forbidden") }
    if !valid_id(id) { bail!("invalid-app-id") }
    if id == "google-calendar" { crate::google_calendar::purge_app_data(config)?; }
    let conn = db::open(&config.db)?;
    let changed = conn.execute("DELETE FROM app_installs WHERE app_id=?", params![id])?;
    if changed == 0 { bail!("app-not-installed") }
    drop(conn);
    invalidate();
    crate::mutations::audit_event(config, &actor.id, "app.uninstalled", id, json!({}))?;
    Ok(json!({"v": 1, "id": id, "state": "available"}))
}

/// Endpoint of the enabled app that provides `capability`, if any.
///
/// This is the only way core code reaches an app. A disabled install, a missing
/// grant, or an app that never declared the capability all return `None`, so a
/// caller cannot accidentally use an app for something it was not approved for.
pub fn active_endpoint(config: &Config, capability: &str) -> Result<Option<String>> {
    if !CAPABILITIES.contains(&capability) { bail!("unknown-app-capability") }
    let conn = db::open_readonly(&config.db)?;
    let mut statement = conn.prepare(
        "SELECT i.endpoint,i.granted FROM app_installs i JOIN app_catalog c ON c.id=i.app_id WHERE i.state='installed' AND i.endpoint<>'' ORDER BY i.app_id",
    )?;
    let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.filter_map(Result::ok).collect::<Vec<_>>();
    drop(statement);
    drop(conn);
    for (endpoint, granted) in rows {
        let parsed: Value = serde_json::from_str(&granted).unwrap_or_else(|_| json!([]));
        let has = parsed.as_array().map(|list| list.iter().any(|v| v.as_str() == Some(capability))).unwrap_or(false);
        if has && valid_endpoint(&endpoint) { return Ok(Some(endpoint)) }
    }
    Ok(None)
}

/// Register sidecars that were configured by environment before the app store.
///
/// An appliance upgraded from an earlier build already has ONLYOFFICE and the
/// document renderer wired through environment variables. Adopting them as
/// installs on first start means the store shows the true state of the machine,
/// and an operator can disable or replace them from the UI instead of editing
/// compose files. Adoption never overwrites a real install and never invents an
/// endpoint: a variable that is absent or not an internal address is skipped.
pub fn adopt_environment(config: &Config) -> Result<usize> {
    let candidates = [
        ("onlyoffice", std::env::var("NAS_OFFICE_INTERNAL_URL").unwrap_or_default()),
        ("rhwp", std::env::var("NAS_DOCRENDER_URL").unwrap_or_default()),
    ];
    let mut adopted = 0usize;
    for (id, raw) in candidates {
        let Some(endpoint) = authority_of(&raw) else { continue };
        if !valid_endpoint(&endpoint) { continue }
        let conn = db::open(&config.db)?;
        let already: i64 = conn.query_row("SELECT count(*) FROM app_installs WHERE app_id=?", params![id], |r| r.get(0))?;
        if already > 0 { continue }
        let entry = conn.query_row(
            "SELECT version,capabilities FROM app_catalog WHERE id=?",
            params![id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        ).optional()?;
        let Some((version, capabilities)) = entry else { continue };
        let now = auth::now();
        conn.execute(
            "INSERT INTO app_installs(app_id,state,version,settings,granted,endpoint,health,health_checked,last_error,installed_by,installed,updated) VALUES(?,'installed',?,'{}',?,?,'unknown',0,'',NULL,?,?)",
            params![id, version, capabilities, endpoint, now, now],
        )?;
        adopted += 1;
    }
    if adopted > 0 { invalidate() }
    Ok(adopted)
}

/// `host:port` from a URL, or from a bare authority that is already in that form.
fn authority_of(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() { return None }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        let host = parsed.host_str()?;
        let port = parsed.port_or_known_default()?;
        return Some(format!("{host}:{port}"));
    }
    if trimmed.contains(':') && !trimmed.contains('/') { return Some(trimmed.to_owned()) }
    None
}

/// Cached view of which capabilities are currently served, and by whom.
///
/// Preview and edit gates are consulted on ordinary file listings, so they must
/// not open the database. The snapshot is rebuilt at most every few seconds and
/// invalidated immediately on any install change, which keeps the lean file path
/// free of app bookkeeping while still reacting promptly to an operator action.
// Keyed by database path: one process can hold configs for different databases
// (notably the test binary, which runs many fixtures in parallel), and a
// snapshot taken for one must never answer for another.
type Snapshot = (i64, std::collections::BTreeMap<String, String>);
static RESOLVED: once_cell::sync::Lazy<std::sync::Mutex<std::collections::BTreeMap<std::path::PathBuf, Snapshot>>> =
    once_cell::sync::Lazy::new(|| std::sync::Mutex::new(std::collections::BTreeMap::new()));

static SNAPSHOT_TTL: once_cell::sync::Lazy<i64> = once_cell::sync::Lazy::new(|| {
    std::env::var("NAS_APP_CACHE_SECONDS").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(5).clamp(0, 300)
});

fn snapshot_ttl() -> i64 { *SNAPSHOT_TTL }

/// Drop the cached snapshot so the next lookup reflects a just-changed install.
pub fn invalidate() {
    if let Ok(mut guard) = RESOLVED.lock() { guard.clear() }
}

fn resolve_all(config: &Config) -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    let Ok(conn) = db::open_readonly(&config.db) else { return map };
    let Ok(mut statement) = conn.prepare(
        "SELECT endpoint,granted FROM app_installs WHERE state='installed' AND endpoint<>'' ORDER BY app_id",
    ) else { return map };
    let Ok(rows) = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) else { return map };
    for row in rows.filter_map(Result::ok) {
        if !valid_endpoint(&row.0) { continue }
        let parsed: Value = serde_json::from_str(&row.1).unwrap_or_else(|_| json!([]));
        for capability in parsed.as_array().map(Vec::as_slice).unwrap_or_default() {
            if let Some(name) = capability.as_str() {
                if CAPABILITIES.contains(&name) { map.entry(name.to_owned()).or_insert_with(|| row.0.clone()); }
            }
        }
    }
    map
}

/// Endpoint for `capability`, served from the cached snapshot.
///
/// Returns `None` when no enabled install was granted that capability. Callers
/// treat `None` as "this optional feature is not installed" rather than an error,
/// which is what keeps a bare appliance working with no apps at all.
pub fn endpoint_for(config: &Config, capability: &str) -> Option<String> {
    if !CAPABILITIES.contains(&capability) { return None }
    let now = auth::now();
    let ttl = snapshot_ttl();
    // A separate process (worker, WebDAV) keeps its own snapshot, so the TTL is
    // what bounds how long it can miss an install made through the web API.
    if ttl > 0 {
        if let Ok(guard) = RESOLVED.lock() {
            if let Some((taken, map)) = guard.get(&config.db) {
                if *taken != 0 && now.saturating_sub(*taken) < ttl { return map.get(capability).cloned() }
            }
        }
    }
    let fresh = resolve_all(config);
    let found = fresh.get(capability).cloned();
    if let Ok(mut guard) = RESOLVED.lock() { guard.insert(config.db.clone(), (now, fresh)); }
    found
}

/// True when some enabled app provides `capability`.
pub fn provides(config: &Config, capability: &str) -> bool {
    endpoint_for(config, capability).is_some()
}

/// Record the result of a health probe for an installed app.
pub fn record_health(config: &Config, id: &str, health: &str, error: &str) -> Result<()> {
    if !matches!(health, "unknown" | "ok" | "degraded" | "down") { bail!("invalid-app-health") }
    let conn = db::open(&config.db)?;
    conn.execute(
        "UPDATE app_installs SET health=?,health_checked=?,last_error=? WHERE app_id=?",
        params![health, auth::now(), error.chars().take(500).collect::<String>(), id],
    )?;
    Ok(())
}

/// Test-only shortcut that installs a built-in app at `endpoint`.
#[cfg(test)]
pub fn install_for_test(config: &Config, id: &str, endpoint: &str) -> Result<()> {
    let conn = db::open(&config.db)?;
    let capabilities: String = conn.query_row("SELECT capabilities FROM app_catalog WHERE id=?", params![id], |r| r.get(0))?;
    let version: String = conn.query_row("SELECT version FROM app_catalog WHERE id=?", params![id], |r| r.get(0))?;
    let now = auth::now();
    conn.execute(
        "INSERT INTO app_installs(app_id,state,version,settings,granted,endpoint,health,health_checked,last_error,installed_by,installed,updated) VALUES(?,'installed',?,'{}',?,?,'ok',?,'',NULL,?,?)",
        params![id, version, capabilities, endpoint, now, now, now],
    )?;
    invalidate();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, role: &str) -> SessionUser {
        SessionUser {
            id: id.into(), username: id.into(), role: role.into(), state: "active".into(),
            quota_bytes: 0, must_change_password: false, session_epoch: 0, guest: false,
            created: 1, password_changed: 1, privacy_mode: false, display_name: String::new(),
            email: String::new(), timezone: String::new(), locale: String::new(),
            csrf: String::new(), sid: String::new(), restricted: false, device_id: String::new(),
        }
    }

    fn fixture() -> (tempfile::TempDir, Config, SessionUser, SessionUser) {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        for (id, role) in [("a1", "admin"), ("u1", "user")] {
            conn.execute(
                "INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,'x',0,'active',1)",
                params![id, id, role],
            ).unwrap();
        }
        drop(conn);
        (dir, config, session("a1", "admin"), session("u1", "user"))
    }

    #[test]
    fn builtin_catalog_ships_the_optional_integrations() {
        let (_dir, config, _admin, _user) = fixture();
        let listed = catalog(&config).unwrap();
        let ids = listed["apps"].as_array().unwrap().iter().map(|v| v["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        for expected in ["clamav", "onlyoffice", "rhwp"] {
            assert!(ids.contains(&expected.to_owned()), "{expected} must be offered");
        }
        // Nothing is installed by default: the core stays lean until an operator
        // opts in.
        assert!(listed["apps"].as_array().unwrap().iter().all(|v| v["state"] == "available"));
    }

    #[test]
    fn builtin_google_calendar_is_a_core_app_and_needs_no_sidecar_endpoint() {
        let (_dir, config, admin, _user) = fixture();
        let listed = catalog(&config).unwrap();
        let entry = listed["apps"].as_array().unwrap().iter().find(|v| v["id"] == "google-calendar").unwrap();
        assert_eq!(entry["runtime"], "core");
        assert_eq!(entry["oauth"], true);
        assert!(install(&config, &admin, "google-calendar", "", None, None).is_ok());
        assert!(install(&config, &admin, "google-calendar", "127.0.0.1:8080", None, None).is_err());
    }

    #[test]
    fn only_admins_can_change_the_installed_set() {
        let (_dir, config, _admin, user) = fixture();
        assert!(install(&config, &user, "clamav", "127.0.0.1:3310", None, None).is_err());
        assert!(set_state(&config, &user, "clamav", false).is_err());
        assert!(uninstall(&config, &user, "clamav").is_err());
    }

    #[test]
    fn endpoints_outside_the_appliance_network_are_refused() {
        let (_dir, config, admin, _user) = fixture();
        for bad in ["evil.example.com:3310", "http://127.0.0.1:3310", "8.8.8.8:53", "127.0.0.1", "127.0.0.1:0", "127.0.0.1:3310/path"] {
            assert!(install(&config, &admin, "clamav", bad, None, None).is_err(), "{bad} must be refused");
        }
        for good in ["127.0.0.1:3310", "shnas-clamav:3310", "10.1.2.3:3310", "172.19.0.4:3310", "localhost:3310"] {
            assert!(install(&config, &admin, "clamav", good, None, None).is_ok(), "{good} must be accepted");
        }
    }

    #[test]
    fn an_install_cannot_grant_more_than_the_app_declares() {
        let (_dir, config, admin, _user) = fixture();
        // rhwp declares preview and convert, not editing.
        assert!(install(&config, &admin, "rhwp", "shnas-rhwp:8080", Some(&json!(["documents.edit"])), None).is_err());
        assert!(install(&config, &admin, "rhwp", "shnas-rhwp:8080", Some(&json!(["documents.preview"])), None).is_ok());
        // A narrowed install must not answer for the capability it dropped.
        assert_eq!(active_endpoint(&config, "documents.convert").unwrap(), None);
        assert_eq!(active_endpoint(&config, "documents.preview").unwrap().as_deref(), Some("shnas-rhwp:8080"));
    }

    #[test]
    fn unknown_capabilities_are_rejected_rather_than_ignored() {
        let (_dir, config, admin, _user) = fixture();
        assert!(install(&config, &admin, "clamav", "127.0.0.1:3310", Some(&json!(["filesystem.root"])), None).is_err());
        assert!(active_endpoint(&config, "filesystem.root").is_err());
    }

    #[test]
    fn disabling_an_app_withdraws_its_capability_but_keeps_config() {
        let (_dir, config, admin, _user) = fixture();
        install(&config, &admin, "clamav", "shnas-clamav:3310", None, Some(&json!({"quarantine": true}))).unwrap();
        assert!(active_endpoint(&config, "scan.files").unwrap().is_some());
        set_state(&config, &admin, "clamav", false).unwrap();
        assert_eq!(active_endpoint(&config, "scan.files").unwrap(), None, "a disabled app must not serve traffic");
        set_state(&config, &admin, "clamav", true).unwrap();
        assert!(active_endpoint(&config, "scan.files").unwrap().is_some(), "re-enabling restores the endpoint");
        let listed = catalog(&config).unwrap();
        let entry = listed["apps"].as_array().unwrap().iter().find(|v| v["id"] == "clamav").unwrap().clone();
        assert_eq!(entry["endpoint"], "shnas-clamav:3310", "configuration survives a disable cycle");
    }

    #[test]
    fn uninstalling_leaves_the_app_available_again() {
        let (_dir, config, admin, _user) = fixture();
        install(&config, &admin, "onlyoffice", "shnas-office:8080", None, None).unwrap();
        uninstall(&config, &admin, "onlyoffice").unwrap();
        assert_eq!(active_endpoint(&config, "documents.edit").unwrap(), None);
        let listed = catalog(&config).unwrap();
        let entry = listed["apps"].as_array().unwrap().iter().find(|v| v["id"] == "onlyoffice").unwrap().clone();
        assert_eq!(entry["state"], "available");
        assert!(uninstall(&config, &admin, "onlyoffice").is_err(), "a second uninstall is an error, not a silent no-op");
    }

    #[test]
    fn health_is_recorded_per_install_and_validated() {
        let (_dir, config, admin, _user) = fixture();
        install(&config, &admin, "clamav", "127.0.0.1:3310", None, None).unwrap();
        record_health(&config, "clamav", "degraded", "slow probe").unwrap();
        let listed = catalog(&config).unwrap();
        let entry = listed["apps"].as_array().unwrap().iter().find(|v| v["id"] == "clamav").unwrap().clone();
        assert_eq!(entry["health"], "degraded");
        assert_eq!(entry["last_error"], "slow probe");
        assert!(record_health(&config, "clamav", "exploded", "").is_err());
    }

    #[test]
    fn installing_an_unknown_app_is_refused() {
        let (_dir, config, admin, _user) = fixture();
        assert!(install(&config, &admin, "not-a-real-app", "127.0.0.1:9000", None, None).is_err());
        assert!(install(&config, &admin, "BAD ID", "127.0.0.1:9000", None, None).is_err());
    }
}

