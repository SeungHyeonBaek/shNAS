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
//! touch the filesystem, or widen its own permissions through this registry.
//! Container mounts, network egress and host isolation must separately enforce
//! the deployment policy; an endpoint registry alone is not a container sandbox.
use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, perf,
};
use anyhow::{Context, Result, bail};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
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
    (2..=64).contains(&id.len())
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// An endpoint must be a bare host:port that resolves to a private destination.
///
/// Apps run as sidecars on the appliance network. Refusing public hosts keeps an
/// operator from turning an installed app into an outbound tunnel for file
/// contents, and refusing schemes keeps the value unambiguous for callers that
/// build a socket address from it.
fn valid_endpoint(endpoint: &str) -> bool {
    if endpoint.is_empty()
        || endpoint.len() > 512
        || endpoint.chars().any(|c| c.is_whitespace() || c.is_control() || "/@%?#\\".contains(c))
    {
        return false;
    }
    let Some((host, port)) = endpoint.rsplit_once(':') else { return false };
    if port.is_empty()
        || port.len() > 5
        || !port.bytes().all(|b| b.is_ascii_digit())
        || port.parse::<u16>().map(|v| v == 0).unwrap_or(true)
    {
        return false;
    }
    let private_v4 = |v: std::net::Ipv4Addr| v.is_loopback() || v.is_private();
    if let Some(raw) = host.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
        let Ok(v) = raw.parse::<std::net::Ipv6Addr>() else { return false };
        return v.is_loopback() || (v.segments()[0] & 0xfe00) == 0xfc00 || v.to_ipv4().is_some_and(private_v4);
    }
    if let Ok(v) = host.parse::<std::net::Ipv4Addr>() {
        return private_v4(v);
    }
    // Only local single-label service aliases, never numeric/hex IP aliases,
    // arbitrary public FQDNs, link-local metadata addresses or URL syntax.
    (1..=63).contains(&host.len())
        && host.as_bytes()[0].is_ascii_alphabetic()
        && host.as_bytes()[host.len() - 1].is_ascii_alphanumeric()
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn declared_capabilities(raw: &str) -> Result<BTreeSet<String>> {
    let parsed: Value = serde_json::from_str(raw).context("invalid-app-capabilities")?;
    let list = parsed.as_array().context("invalid-app-capabilities")?;
    let mut set = BTreeSet::new();
    for item in list {
        let name = item.as_str().context("invalid-app-capabilities")?;
        if !CAPABILITIES.contains(&name) {
            bail!("unknown-app-capability:{name}")
        }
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
fn mark_managed(conn: &rusqlite::Connection, id: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings(name,value) VALUES(?,'1') ON CONFLICT(name) DO UPDATE SET value='1'",
        [format!("apps:managed:{id}")],
    )?;
    Ok(())
}
fn app_audit(conn: &rusqlite::Connection, actor: &SessionUser, action: &str, id: &str, detail: Value) -> Result<()> {
    conn.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)",
        params![actor.id, action, id, detail.to_string(), auth::now()],
    )?;
    Ok(())
}
fn prepare_install(
    conn: &rusqlite::Connection,
    actor: &SessionUser,
    id: &str,
    endpoint: &str,
    granted: Option<&Value>,
    settings: Option<&Value>,
) -> Result<(Value, String)> {
    if actor.role != "admin" {
        bail!("forbidden")
    }
    if !valid_id(id) {
        bail!("invalid-app-id")
    }
    let entry = conn
        .query_row("SELECT version,capabilities,kind,manifest FROM app_catalog WHERE id=?", [id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
        })
        .optional()?
        .context("app-not-found")?;
    let declared = declared_capabilities(&entry.1)?;
    if !KINDS.contains(&entry.2.as_str()) {
        bail!("invalid-app-kind")
    }
    let manifest: Value = serde_json::from_str(&entry.3).context("invalid-app-manifest")?;
    if !manifest.is_object() {
        bail!("invalid-app-manifest")
    }
    let runtime = manifest.get("runtime").and_then(Value::as_str).unwrap_or("sidecar");
    if !matches!(runtime, "core" | "sidecar") {
        bail!("invalid-app-runtime")
    }
    if (runtime == "core" && !endpoint.is_empty()) || (runtime == "sidecar" && !valid_endpoint(endpoint)) {
        bail!("invalid-app-endpoint")
    }
    let previous = conn
        .query_row("SELECT version,granted,settings,state,endpoint FROM app_installs WHERE app_id=?", [id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .optional()?;
    let old_grants = match &previous {
        Some(v) => declared_capabilities(&v.1)?,
        None => BTreeSet::new(),
    };
    let requested: BTreeSet<String> = match granted {
        Some(value) => {
            declared_capabilities(&serde_json::to_string(value)?).map_err(|_| anyhow::anyhow!("invalid-app-grant"))?
        }
        None if previous.is_some() => old_grants.intersection(&declared).cloned().collect(),
        None => declared.clone(),
    };
    if requested.is_empty() {
        bail!("app-grant-required")
    }
    if !requested.is_subset(&declared) {
        bail!("capability-not-declared")
    }
    let settings_text = match settings {
        Some(v) => {
            if !v.is_object() {
                bail!("invalid-app-settings")
            };
            serde_json::to_string(v)?
        }
        None => previous.as_ref().map(|v| v.2.clone()).unwrap_or_else(|| "{}".into()),
    };
    if settings_text.len() > 16384 {
        bail!("app-settings-too-large")
    }
    let settings_value: Value = serde_json::from_str(&settings_text).context("invalid-app-settings")?;
    if !settings_value.is_object() {
        bail!("invalid-app-settings")
    }
    use sha2::{Digest, Sha256};
    let mut plan = json!({"v":1,"dry_run":true,"id":id,"version":entry.0,"runtime":runtime,"endpoint":endpoint,
        "action":if previous.is_some(){"update"}else{"install"},"granted":requested,
        "added":requested.difference(&old_grants).collect::<Vec<_>>(),"removed":old_grants.difference(&requested).collect::<Vec<_>>(),
        "declared":declared,"previous_version":previous.as_ref().map(|v|&v.0),
        "previous_state":previous.as_ref().map(|v|&v.3),"previous_endpoint":previous.as_ref().map(|v|&v.4),
        "previous_grants":old_grants,"settings_sha256":hex::encode(Sha256::digest(settings_text.as_bytes())),
        "previous_settings_sha256":previous.as_ref().map(|v|hex::encode(Sha256::digest(v.2.as_bytes()))) });
    plan["plan_id"] = json!(hex::encode(Sha256::digest(serde_json::to_vec(&plan)?)));
    Ok((plan, settings_text))
}
/// Read-only change preview. The plan hash is an optimistic-concurrency token,
/// not a signature or an authorization credential; admin/CSRF checks still apply.
pub fn plan_install(
    config: &Config,
    actor: &SessionUser,
    id: &str,
    endpoint: &str,
    granted: Option<&Value>,
    settings: Option<&Value>,
) -> Result<Value> {
    if actor.role != "admin" {
        bail!("forbidden")
    }
    let conn = db::open_readonly(&config.db)?;
    Ok(prepare_install(&conn, actor, id, endpoint, granted, settings)?.0)
}
#[cfg(test)]
pub fn install(
    config: &Config,
    actor: &SessionUser,
    id: &str,
    endpoint: &str,
    granted: Option<&Value>,
    settings: Option<&Value>,
) -> Result<Value> {
    install_reviewed(config, actor, id, endpoint, granted, settings, None)
}
pub fn install_reviewed(
    config: &Config,
    actor: &SessionUser,
    id: &str,
    endpoint: &str,
    granted: Option<&Value>,
    settings: Option<&Value>,
    expected_plan: Option<&str>,
) -> Result<Value> {
    if actor.role != "admin" {
        bail!("forbidden")
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let (plan, settings_text) = prepare_install(&tx, actor, id, endpoint, granted, settings)?;
    if expected_plan.is_some_and(|v| plan["plan_id"].as_str() != Some(v)) {
        bail!("app-plan-changed")
    }
    let version = plan["version"].as_str().context("invalid-app-version")?;
    let grants = plan["granted"].to_string();
    let now = auth::now();
    tx.execute("INSERT INTO app_installs(app_id,state,version,settings,granted,endpoint,health,health_checked,last_error,installed_by,installed,updated) VALUES(?,'installed',?,?,?,?,'unknown',0,'',?,?,?) ON CONFLICT(app_id) DO UPDATE SET state='installed',version=excluded.version,settings=excluded.settings,granted=excluded.granted,endpoint=excluded.endpoint,health='unknown',health_checked=0,last_error='',updated=excluded.updated",params![id,version,settings_text,grants,endpoint,actor.id,now,now])?;
    mark_managed(&tx, id)?;
    app_audit(
        &tx,
        actor,
        "app.installed",
        id,
        json!({"endpoint":endpoint,"granted":plan["granted"],"plan_id":plan["plan_id"]}),
    )?;
    tx.commit()?;
    invalidate();
    perf::app_installed();
    Ok(json!({"v":1,"id":id,"state":"installed","granted":plan["granted"]}))
}

/// Enable or disable an installed app without losing its configuration.
pub fn set_state(config: &Config, actor: &SessionUser, id: &str, enabled: bool) -> Result<Value> {
    if actor.role != "admin" {
        bail!("forbidden")
    }
    if !valid_id(id) {
        bail!("invalid-app-id")
    }
    let state = if enabled { "installed" } else { "disabled" };
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let endpoint: Option<String> =
        tx.query_row("SELECT endpoint FROM app_installs WHERE app_id=?", [id], |row| row.get(0)).optional()?;
    if enabled && endpoint.is_some_and(|endpoint| crate::components::app_left_out(id, &endpoint)) {
        bail!("component-not-installed")
    }
    let changed = tx.execute(
        "UPDATE app_installs SET state=?,last_error='',updated=? WHERE app_id=?",
        params![state, auth::now(), id],
    )?;
    if changed == 0 {
        bail!("app-not-installed")
    }
    mark_managed(&tx, id)?;
    app_audit(&tx, actor, if enabled { "app.enabled" } else { "app.disabled" }, id, json!({}))?;
    tx.commit()?;
    invalidate();
    Ok(json!({"v":1,"id":id,"state":state}))
}

/// Remove an install. The catalog entry stays so it can be reinstalled.
pub fn uninstall(config: &Config, actor: &SessionUser, id: &str) -> Result<Value> {
    if actor.role != "admin" {
        bail!("forbidden")
    }
    if !valid_id(id) {
        bail!("invalid-app-id")
    }
    // The integration retains its existing explicit account purge semantics.
    if id == "google-calendar" {
        crate::google_calendar::purge_app_data(config)?;
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if tx.execute("DELETE FROM app_installs WHERE app_id=?", [id])? == 0 {
        bail!("app-not-installed")
    }
    mark_managed(&tx, id)?;
    app_audit(&tx, actor, "app.uninstalled", id, json!({}))?;
    tx.commit()?;
    invalidate();
    Ok(json!({"v":1,"id":id,"state":"available"}))
}

/// Endpoint of the enabled app that provides `capability`, if any.
///
/// This is the only way core code reaches an app. A disabled install, a missing
/// grant, or an app that never declared the capability all return `None`, so a
/// caller cannot accidentally use an app for something it was not approved for.
fn active_on(conn: &rusqlite::Connection, capability: &str) -> Result<Option<String>> {
    if !CAPABILITIES.contains(&capability) {
        bail!("unknown-app-capability")
    }
    let mut stmt=conn.prepare_cached("SELECT i.endpoint,i.granted,c.capabilities FROM app_installs i JOIN app_catalog c ON c.id=i.app_id WHERE i.state='installed' AND i.endpoint<>'' AND i.version=c.version ORDER BY i.app_id")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
    for row in rows {
        let (endpoint, granted, declared) = row?;
        let grants = declared_capabilities(&granted)?;
        let declares = declared_capabilities(&declared)?;
        if grants.contains(capability) && declares.contains(capability) && valid_endpoint(&endpoint) {
            return Ok(Some(endpoint));
        }
    }
    Ok(None)
}
pub fn active_endpoint(config: &Config, capability: &str) -> Result<Option<String>> {
    let conn = db::open_readonly(&config.db)?;
    active_on(&conn, capability)
}
/// A deliberate administrator decision overrides legacy environment wiring.
/// Every call reads committed permissions on pooled, prepared SQLite connections;
/// no authorization result is reused for a time-to-live interval.
pub fn service_url(config: Option<&Config>, capability: &str, legacy_id: &str, raw: &str) -> Option<String> {
    if !CAPABILITIES.contains(&capability) || !valid_id(legacy_id) {
        return None;
    }
    if let Some(config) = config {
        let conn = db::open_readonly(&config.db).ok()?;
        if let Some(endpoint) = active_on(&conn, capability).ok()? {
            return Some(format!("http://{endpoint}"));
        }
        let managed:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM app_installs WHERE app_id=?) OR EXISTS(SELECT 1 FROM settings WHERE name=?)",params![legacy_id,format!("apps:managed:{legacy_id}")],|r|r.get(0)).ok()?;
        if managed {
            return None;
        }
    }
    authority_of(raw).map(|endpoint| format!("http://{endpoint}"))
}
/// Ordinary users do not receive internal service addresses or diagnostic text.
pub fn catalog_for(config: &Config, actor: &SessionUser) -> Result<Value> {
    let mut value = catalog(config)?;
    if actor.role != "admin" {
        if let Some(rows) = value["apps"].as_array_mut() {
            for row in rows {
                if let Some(object) = row.as_object_mut() {
                    object.remove("endpoint");
                    object.remove("last_error");
                }
            }
        }
    }
    Ok(value)
}

/// Register sidecars that were configured by environment before the app store.
///
/// An appliance upgraded from an earlier build already has ONLYOFFICE and the
/// document renderer wired through environment variables. Adopting them as
/// installs on first start means the store shows the true state of the machine,
/// and an operator can disable or replace them from the UI instead of editing
/// compose files. Adoption never overwrites a real install and never invents an
/// endpoint: a variable that is absent or not an internal address is skipped.
fn adopt_one(conn: &mut rusqlite::Connection, id: &str, raw: &str) -> Result<bool> {
    let Some(endpoint) = authority_of(raw) else { return Ok(false) };
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let managed: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_installs WHERE app_id=?) OR EXISTS(SELECT 1 FROM settings WHERE name=?)",
        params![id, format!("apps:managed:{id}")],
        |r| r.get(0),
    )?;
    if managed {
        return Ok(false);
    }
    let entry = tx
        .query_row("SELECT version,capabilities FROM app_catalog WHERE id=?", [id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .optional()?;
    let Some((version, caps)) = entry else { return Ok(false) };
    declared_capabilities(&caps)?;
    let now = auth::now();
    tx.execute("INSERT INTO app_installs(app_id,state,version,settings,granted,endpoint,health,health_checked,last_error,installed_by,installed,updated) VALUES(?,'installed',?,'{}',?,?,'unknown',0,'',NULL,?,?)",params![id,version,caps,endpoint,now,now])?;
    mark_managed(&tx, id)?;
    tx.commit()?;
    invalidate();
    Ok(true)
}
pub fn adopt_environment(config: &Config) -> Result<usize> {
    adopt_with(config, crate::components::chosen().as_ref())
}
/// `chosen` are the features of this NAS, or `None` where all of them are installed.
pub fn adopt_with(config: &Config, chosen: Option<&BTreeSet<String>>) -> Result<usize> {
    let mut conn = db::open(&config.db)?;
    crate::components::welcome_back(&mut conn, chosen)?;
    let mut adopted = 0;
    for (id, key) in
        [("onlyoffice", "NAS_OFFICE_INTERNAL_URL"), ("rhwp", "NAS_DOCRENDER_URL"), ("clamav", "NAS_ANTIVIRUS_URL")]
    {
        if adopt_one(&mut conn, id, &std::env::var(key).unwrap_or_default())? {
            adopted += 1
        }
    }
    crate::components::follow(&mut conn, chosen)?;
    invalidate();
    Ok(adopted)
}

/// `host:port` from a URL, or from a bare authority that is already in that form.
pub fn authority_of(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > 512
        || raw.chars().any(|c| c.is_whitespace() || c.is_control() || "@%?#\\".contains(c))
    {
        return None;
    }
    let mut authority = raw.to_owned();
    if let Some(rest) = raw.strip_prefix("http://") {
        authority = rest.strip_suffix('/').unwrap_or(rest).to_owned();
        // The shipped settings say "http://office". Refusing that left every new NAS without an editor.
        if !authority.rsplit(']').next().unwrap_or_default().contains(':') {
            authority.push_str(":80");
        }
    }
    valid_endpoint(&authority).then_some(authority)
}
/// Compatibility hook. Connection/statement pooling remains in db.rs; unlike a
/// TTL cache it cannot keep a revoked app permission alive in another process.
pub fn invalidate() {}
pub fn endpoint_for(config: &Config, capability: &str) -> Option<String> {
    active_endpoint(config, capability).ok().flatten()
}

/// Record the result of a health probe for an installed app.
#[cfg(test)]
pub fn record_health(config: &Config, id: &str, health: &str, error: &str) -> Result<()> {
    if !matches!(health, "unknown" | "ok" | "degraded" | "down") {
        bail!("invalid-app-health")
    }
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
    let capabilities: String =
        conn.query_row("SELECT capabilities FROM app_catalog WHERE id=?", params![id], |r| r.get(0))?;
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
            id: id.into(),
            username: id.into(),
            role: role.into(),
            state: "active".into(),
            quota_bytes: 0,
            must_change_password: false,
            session_epoch: 0,
            guest: false,
            created: 1,
            password_changed: 1,
            privacy_mode: false,
            display_name: String::new(),
            email: String::new(),
            timezone: String::new(),
            locale: String::new(),
            csrf: String::new(),
            sid: String::new(),
            restricted: false,
            device_id: String::new(),
        }
    }

    fn adopt_one(config: &Config, id: &str, raw: &str) -> Result<bool> {
        let mut conn = db::open(&config.db)?;
        super::adopt_one(&mut conn, id, raw)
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
        let ids =
            listed["apps"].as_array().unwrap().iter().map(|v| v["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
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
        for bad in [
            "evil.example.com:3310",
            "http://127.0.0.1:3310",
            "8.8.8.8:53",
            "127.0.0.1",
            "127.0.0.1:0",
            "127.0.0.1:3310/path",
        ] {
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
        assert!(
            uninstall(&config, &admin, "onlyoffice").is_err(),
            "a second uninstall is an error, not a silent no-op"
        );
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

    #[test]
    fn qa10_omitted_update_grants_preserve_restriction() {
        let (_d, c, a, _) = fixture();
        install(&c, &a, "rhwp", "renderer:8090", Some(&json!(["documents.preview"])), None).unwrap();
        install(&c, &a, "rhwp", "renderer:8090", None, None).unwrap();
        assert_eq!(active_endpoint(&c, "documents.convert").unwrap(), None);
    }
    #[test]
    fn qa10_current_catalog_declaration_is_enforced() {
        let (_d, c, a, _) = fixture();
        install(&c, &a, "rhwp", "renderer:8090", None, None).unwrap();
        db::open(&c.db)
            .unwrap()
            .execute("UPDATE app_catalog SET capabilities='[\"scan.files\"]' WHERE id='rhwp'", [])
            .unwrap();
        assert_eq!(active_endpoint(&c, "documents.preview").unwrap(), None);
    }
    #[test]
    fn qa10_cross_connection_disable_is_visible_without_ttl() {
        let (_d, c, a, _) = fixture();
        install(&c, &a, "rhwp", "renderer:8090", None, None).unwrap();
        assert!(endpoint_for(&c, "documents.preview").is_some());
        db::open(&c.db).unwrap().execute("UPDATE app_installs SET state='disabled' WHERE app_id='rhwp'", []).unwrap();
        assert_eq!(endpoint_for(&c, "documents.preview"), None);
    }
    #[test]
    fn qa10_metadata_and_numeric_alias_endpoints_are_rejected() {
        for endpoint in ["169.254.169.254:80", "2130706433:80", "0x7f000001:80", "127.1:80", "localhost:+80", "-bad:80"]
        {
            assert!(!valid_endpoint(endpoint), "{endpoint}");
        }
    }
    #[test]
    fn qa10_version_drift_does_not_route_unreviewed_app() {
        let (_d, c, a, _) = fixture();
        install(&c, &a, "rhwp", "renderer:8090", None, None).unwrap();
        db::open(&c.db).unwrap().execute("UPDATE app_catalog SET version='9.0.0' WHERE id='rhwp'", []).unwrap();
        assert_eq!(active_endpoint(&c, "documents.preview").unwrap(), None);
    }
    #[test]
    fn qa10_invalid_manifest_does_not_silently_become_sidecar() {
        let (_d, c, a, _) = fixture();
        db::open(&c.db).unwrap().execute("UPDATE app_catalog SET manifest='not-json' WHERE id='rhwp'", []).unwrap();
        assert!(install(&c, &a, "rhwp", "renderer:8090", None, None).is_err());
    }
    #[test]
    fn qa10_install_and_audit_are_atomic() {
        let (_d, c, a, _) = fixture();
        let conn = db::open(&c.db).unwrap();
        conn.execute_batch("CREATE TRIGGER reject_app_audit BEFORE INSERT ON audit_log WHEN NEW.action='app.installed' BEGIN SELECT RAISE(ABORT,'fixture-audit-unavailable'); END;").unwrap();
        assert!(install(&c, &a, "rhwp", "renderer:8090", None, None).is_err());
        let n: i64 = conn.query_row("SELECT count(*) FROM app_installs WHERE app_id='rhwp'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }
    #[test]
    fn qa10_uninstall_records_legacy_opt_out() {
        let (_d, c, a, _) = fixture();
        install(&c, &a, "rhwp", "renderer:8090", None, None).unwrap();
        uninstall(&c, &a, "rhwp").unwrap();
        let n: i64 = db::open(&c.db)
            .unwrap()
            .query_row("SELECT count(*) FROM settings WHERE name='apps:managed:rhwp'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn qa10_disable_and_uninstall_never_reenable_legacy() {
        let (_d, c, a, _) = fixture();
        let old = "http://renderer:8090";
        assert_eq!(service_url(Some(&c), "documents.preview", "rhwp", old).as_deref(), Some(old));
        assert!(adopt_one(&c, "rhwp", old).unwrap());
        set_state(&c, &a, "rhwp", false).unwrap();
        assert_eq!(service_url(Some(&c), "documents.preview", "rhwp", old), None);
        uninstall(&c, &a, "rhwp").unwrap();
        assert!(!adopt_one(&c, "rhwp", old).unwrap());
        assert_eq!(service_url(Some(&c), "documents.preview", "rhwp", old), None);
        install(&c, &a, "rhwp", "renderer:8090", None, None).unwrap();
        assert_eq!(service_url(Some(&c), "documents.preview", "rhwp", old).as_deref(), Some(old));
    }
    #[test]
    fn qa10_plan_is_readonly_and_stale_plan_is_rejected() {
        let (_d, c, a, _) = fixture();
        let grant = json!(["documents.preview"]);
        let plan = plan_install(&c, &a, "rhwp", "renderer:8090", Some(&grant), None).unwrap();
        let conn = db::open(&c.db).unwrap();
        let count: i64 = conn.query_row("SELECT count(*) FROM app_installs", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 0);
        install_reviewed(&c, &a, "rhwp", "renderer:8090", Some(&grant), None, plan["plan_id"].as_str()).unwrap();
        let next = plan_install(&c, &a, "rhwp", "renderer:8090", Some(&grant), None).unwrap();
        set_state(&c, &a, "rhwp", false).unwrap();
        assert!(
            install_reviewed(&c, &a, "rhwp", "renderer:8090", Some(&grant), None, next["plan_id"].as_str()).is_err()
        );
        assert_eq!(active_endpoint(&c, "documents.preview").unwrap(), None);
    }
    #[test]
    fn qa10_plan_and_settings_require_admin_and_do_not_expose_secrets() {
        let (_d, c, a, u) = fixture();
        let settings = json!({"fixture_secret":"not-for-plan-output"});
        assert!(plan_install(&c, &u, "rhwp", "renderer:8090", None, None).is_err());
        let plan = plan_install(&c, &a, "rhwp", "renderer:8090", None, Some(&settings)).unwrap();
        assert!(!plan.to_string().contains("not-for-plan-output"));
        install(&c, &a, "rhwp", "renderer:8090", None, Some(&settings)).unwrap();
        install(&c, &a, "rhwp", "renderer:8091", None, None).unwrap();
        let stored: String = db::open(&c.db)
            .unwrap()
            .query_row("SELECT settings FROM app_installs WHERE app_id='rhwp'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(&stored).unwrap(), settings);
    }
    #[test]
    fn qa10_user_catalog_redacts_internal_endpoints() {
        let (_d, c, a, u) = fixture();
        install(&c, &a, "rhwp", "renderer:8090", None, None).unwrap();
        record_health(&c, "rhwp", "down", "internal diagnostic").unwrap();
        let view = catalog_for(&c, &u).unwrap();
        assert!(!view.to_string().contains("renderer:8090"));
        assert!(!view.to_string().contains("internal diagnostic"));
        assert!(catalog_for(&c, &a).unwrap().to_string().contains("renderer:8090"));
    }
    #[test]
    fn a_new_nas_has_the_editor_the_shipped_settings_name() {
        let (_d, c, _a, _u) = fixture();
        assert!(adopt_one(&c, "onlyoffice", "http://office").unwrap());
        assert_eq!(active_endpoint(&c, "documents.edit").unwrap().as_deref(), Some("office:80"));
        assert_eq!(authority_of("http://[fd00::1]/").as_deref(), Some("[fd00::1]:80"));
        assert_eq!(authority_of("office"), None);
        // Without the scanner nothing can be shared, so setup turns it on.
        assert!(adopt_one(&c, "clamav", "http://clamav:3310").unwrap());
        assert!(crate::antivirus::enabled(&c));
        assert!(!adopt_one(&c, "clamav", "").unwrap());
    }
    #[test]
    fn qa10_authority_parser_never_downgrades_or_discards_url_parts() {
        for bad in [
            "https://renderer:8090",
            "http://user@renderer:8090",
            "http://renderer:8090/path",
            "http://renderer:8090?query",
            "http://renderer:8090#fragment",
            "http://127.1:80",
            "http://[fe80::1]:80",
            "http://[::ffff:169.254.169.254]:80",
        ] {
            assert_eq!(authority_of(bad), None, "{bad}")
        }
        for good in ["renderer:8090", "http://renderer:8090/", "http://[fd00::1]:8090", "http://[::1]:8090"] {
            assert!(authority_of(good).is_some(), "{good}")
        }
    }
    #[test]
    fn qa10_failed_disable_audit_leaves_install_unchanged() {
        let (_d, c, a, _) = fixture();
        install(&c, &a, "rhwp", "renderer:8090", None, None).unwrap();
        db::open(&c.db).unwrap().execute_batch("CREATE TRIGGER reject_disable BEFORE INSERT ON audit_log WHEN NEW.action='app.disabled' BEGIN SELECT RAISE(ABORT,'fixture-audit-unavailable'); END;").unwrap();
        assert!(set_state(&c, &a, "rhwp", false).is_err());
        assert!(active_endpoint(&c, "documents.preview").unwrap().is_some());
    }
    #[test]
    fn qa10_registry_failure_cannot_fall_back_to_legacy() {
        let d = tempfile::tempdir().unwrap();
        let c = Config::test(d.path());
        assert_eq!(service_url(Some(&c), "documents.preview", "rhwp", "http://renderer:8090"), None);
    }

    #[test]
    fn the_catalogue_follows_the_choice_and_keeps_other_decisions() {
        let (_dir, config, admin, _) = fixture();
        let names = |list: &str| list.split(',').map(str::to_owned).collect::<BTreeSet<_>>();
        let state = |app: &str| -> String {
            db::open_readonly(&config.db)
                .unwrap()
                .query_row("SELECT state FROM app_installs WHERE app_id=?", [app], |row| row.get(0))
                .unwrap()
        };
        install_for_test(&config, "clamav", "clamav:3310").unwrap();
        install_for_test(&config, "onlyoffice", "shnas-office:80").unwrap();
        install_for_test(&config, "rhwp", "192.168.0.9:8090").unwrap();
        adopt_with(&config, Some(&names("smb"))).unwrap();
        assert_eq!([state("clamav"), state("onlyoffice"), state("rhwp")], ["disabled", "disabled", "installed"]);
        assert!(!crate::antivirus::enabled(&config));
        adopt_with(&config, Some(&names("antivirus"))).unwrap();
        assert_eq!([state("clamav"), state("onlyoffice")], ["installed", "disabled"]);
        assert!(crate::antivirus::enabled(&config));
        // Turned off on purpose: choosing it again does not turn it on.
        set_state(&config, &admin, "clamav", false).unwrap();
        adopt_with(&config, Some(&names("antivirus"))).unwrap();
        assert_eq!(state("clamav"), "disabled");

        // Back to an install without a choice, as after a change that was undone: everything is there.
        adopt_with(&config, None).unwrap();
        assert_eq!([state("clamav"), state("onlyoffice")], ["disabled", "installed"]);
        // Removed from the catalogue it stays away, until its feature is chosen anew.
        uninstall(&config, &admin, "onlyoffice").unwrap();
        let managed = || -> bool {
            db::open_readonly(&config.db)
                .unwrap()
                .query_row("SELECT EXISTS(SELECT 1 FROM settings WHERE name='apps:managed:onlyoffice')", [], |r| {
                    r.get(0)
                })
                .unwrap()
        };
        adopt_with(&config, None).unwrap();
        assert!(managed());
        adopt_with(&config, Some(&names("antivirus"))).unwrap();
        assert!(managed());
        adopt_with(&config, Some(&names("antivirus,office"))).unwrap();
        assert!(!managed());
    }
}
