//! Features a NAS can do without: network drives, document previews, Office and PDF editing, the
//! virus scanner. Each one is a service of its own, started only where someone chose it.
//!
//! `compose.components.yaml` puts the choice into `NAS_COMPONENTS`. Without that file, as in an
//! install from before it existed, everything of that time is there. This server cannot install anything: like
//! the update button it leaves a request, with a name from `components.json` and nothing else, for
//! the host's updater service (`scripts/components.py`).
use crate::{apps, auth, config::Config, system_update};
use anyhow::{Context, Result, bail};
use once_cell::sync::Lazy;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

const VARIABLE: &str = "NAS_COMPONENTS";
const STATUS: &str = "components.json";
/// Tells an app that is off because its service is not there from one an administrator turned off.
const LEFT_OUT: &str = "component-left-out";

#[derive(Deserialize)]
pub struct Component {
    pub name: String,
    pub service: String,
    /// The entry of the built-in catalogue that carries its address.
    app: Option<String>,
    variable: Option<String>,
    address: Option<String>,
    #[serde(default)]
    needs: Vec<String>,
    /// Came after there was a choice, so an install without one does not have it.
    #[serde(default)]
    later: bool,
    memory_mb: u32,
    disk_mb: u32,
}

/// Shared with `scripts/components.py`.
pub static ALL: Lazy<Vec<Component>> =
    Lazy::new(|| serde_json::from_str(include_str!("components.json")).expect("components.json"));

/// What was chosen; `None` in an install that has no choice and therefore everything but `later` ones.
pub fn chosen() -> Option<BTreeSet<String>> {
    std::env::var(VARIABLE).ok().map(|list| parse(&list))
}
fn parse(list: &str) -> BTreeSet<String> {
    list.split(',').map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned).collect()
}
pub fn has(name: &str) -> bool {
    chosen().unwrap_or_else(everything).contains(name)
}
fn everything() -> BTreeSet<String> {
    ALL.iter().filter(|part| !part.later).map(|part| part.name.clone()).collect()
}
/// Is this service missing on purpose?
pub fn left_out(service: &str) -> bool {
    ALL.iter().any(|part| part.service == service && !has(&part.name))
}

/// Our own container answers under the name of its service and under its container name.
fn ours(part: &Component, endpoint: &str) -> bool {
    let address = part.address.as_deref().and_then(apps::authority_of);
    address.is_some_and(|address| endpoint.strip_prefix("shnas-").unwrap_or(endpoint) == address)
}
/// Would this app lead to a service that was left out?
pub fn app_left_out(app: &str, endpoint: &str) -> bool {
    ALL.iter().any(|part| part.app.as_deref() == Some(app) && !has(&part.name) && ours(part, endpoint))
}

/// The address each chosen part answers at. An address someone set for a server of their own stays.
fn addresses(names: &BTreeSet<String>, set: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, Option<String>)> {
    ALL.iter()
        .filter_map(|part| Some((part, part.variable.as_deref()?, part.address.as_deref()?)))
        .filter_map(|(part, variable, address)| {
            let now = set(variable).filter(|value| !value.is_empty());
            match (names.contains(&part.name), now) {
                (true, None) => Some((variable, Some(address.to_owned()))),
                (false, Some(value)) if apps::authority_of(&value).is_some_and(|found| ours(part, &found)) => {
                    Some((variable, None))
                }
                _ => None,
            }
        })
        .collect()
}

/// Leaves out what was not chosen before anything reads the settings.
///
/// # Safety
/// Changes the environment, so no other thread may exist yet.
pub unsafe fn prepare_environment() {
    let Some(names) = chosen() else { return };
    for (variable, value) in addresses(&names, |name| std::env::var(name).ok()) {
        // SAFETY: the caller promises that this is the only thread.
        unsafe {
            match value {
                Some(value) => std::env::set_var(variable, value),
                None => std::env::remove_var(variable),
            }
        }
    }
}

const SEEN: &str = "components:seen";

/// An app someone removed from the catalogue stays away. But choosing its feature again is asking
/// for it, so this forgets the removal. `names` is `None` where there is no choice.
pub fn welcome_back(conn: &mut Connection, names: Option<&BTreeSet<String>>) -> Result<()> {
    let names = names.cloned().unwrap_or_else(everything);
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let known: Option<String> =
        tx.query_row("SELECT value FROM settings WHERE name=?", [SEEN], |row| row.get(0)).optional()?;
    let list = names.iter().cloned().collect::<Vec<_>>().join(",");
    let before = known.as_deref().map_or_else(|| names.clone(), parse);
    for part in ALL.iter().filter(|part| names.contains(&part.name) && !before.contains(&part.name)) {
        let Some(app) = &part.app else { continue };
        tx.execute(
            "DELETE FROM settings WHERE name=?1 AND NOT EXISTS(SELECT 1 FROM app_installs WHERE app_id=?2)",
            params![format!("apps:managed:{app}"), app],
        )?;
    }
    if known.as_deref() != Some(&list) {
        tx.execute(
            "INSERT INTO settings(name,value) VALUES(?,?) ON CONFLICT(name) DO UPDATE SET value=excluded.value",
            params![SEEN, list],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// The catalogue remembers the address of an installed app. Follow the choice, but leave alone what
/// an administrator turned off or pointed at a server of their own. Without a choice everything is
/// there again, also what an earlier choice had left out.
pub fn follow(conn: &mut Connection, names: Option<&BTreeSet<String>>) -> Result<()> {
    let names = names.cloned().unwrap_or_else(everything);
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    for part in ALL.iter() {
        let (Some(app), Some(address)) = (&part.app, &part.address) else { continue };
        let endpoint = apps::authority_of(address).context("invalid-component-address")?;
        let change = if names.contains(&part.name) {
            "UPDATE app_installs SET state='installed',last_error='',updated=?1
              WHERE app_id=?2 AND endpoint IN(?3,'shnas-'||?3) AND state='disabled' AND last_error=?4"
        } else {
            "UPDATE app_installs SET state='disabled',last_error=?4,updated=?1
              WHERE app_id=?2 AND endpoint IN(?3,'shnas-'||?3) AND state='installed'"
        };
        tx.execute(change, params![auth::now(), app, endpoint, LEFT_OUT])?;
    }
    if !names.contains("tv") {
        // Installed again, it would show the same folders to everybody at home without a question.
        tx.execute("UPDATE feature_flags SET enabled=0 WHERE name=?", params![crate::dlna::FEATURE])?;
    }
    tx.commit()?;
    Ok(())
}

/// Before there was a choice, everything came along but the scanner.
fn installed(config: &Config, name: &str) -> bool {
    has(name) && (name != "antivirus" || chosen().is_some() || crate::antivirus::enabled(config))
}

pub fn view(config: &Config, source_build: bool) -> Value {
    let root = config.root.as_path();
    let parts = ALL
        .iter()
        .map(|part| {
            json!({"name": part.name, "installed": installed(config, &part.name), "needs": part.needs,
                "memory_mb": part.memory_mb, "disk_mb": part.disk_mb})
        })
        .collect::<Vec<_>>();
    json!({"v": 1, "parts": parts, "supported": source_build, "installer": system_update::desk_ready(root),
        "waiting": system_update::waiting(root), "status": system_update::report(root, STATUS)})
}

pub fn request(config: &Config, actor: &str, body: &Value, source_build: bool) -> Result<Value> {
    let root: &Path = &config.root;
    let fields = body.as_object().map_or(0, |fields| fields.len());
    let (Some(1), Some(name), Some(on), 3) =
        (body["v"].as_i64(), body["name"].as_str(), body["installed"].as_bool(), fields)
    else {
        bail!("invalid-request")
    };
    let Some(part) = ALL.iter().find(|part| part.name == name) else { bail!("invalid-request") };
    if !source_build || !system_update::desk_ready(root) {
        bail!("update-not-installed")
    }
    if system_update::busy(root) {
        bail!("update-busy")
    }
    // What comes of it is up to the host, so this records who asked for what.
    let (action, about) = if on {
        ("component.add.requested", [&[part.name.clone()], &part.needs[..]].concat().join(", "))
    } else {
        ("component.remove.requested", part.name.clone())
    };
    let message = json!({"action": "component", "name": name, "installed": on});
    system_update::leave(root, &config.db, Some((actor, action, &about)), &message)?;
    Ok(view(config, source_build))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_chosen_parts_have_an_address() {
        let set = |name: &str| match name {
            "NAS_OFFICE_INTERNAL_URL" => Some("http://office".to_owned()),
            "NAS_DOCRENDER_URL" => Some("http://shnas-docrender:8090/".to_owned()),
            "NAS_PDF_ENGINE_URL" => Some("http://192.168.0.9:8080".to_owned()),
            "NAS_ANTIVIRUS_URL" => Some(String::new()),
            _ => None,
        };
        let found = addresses(&parse("antivirus, office,"), set);
        assert_eq!(found, [("NAS_ANTIVIRUS_URL", Some("http://clamav:3310".to_owned())), ("NAS_DOCRENDER_URL", None)]);
        assert_eq!(parse(""), BTreeSet::new());
    }

    #[test]
    fn a_request_names_a_known_part_and_nothing_else() {
        let tmp = tempfile::tempdir().unwrap();
        let config = Config::test(tmp.path());
        crate::db::initialize(&config).unwrap();
        let root = config.root.as_path();
        let ask = |body: Value| request(&config, "boss", &body, true).map_err(|error| error.to_string());
        let good = json!({"v":1,"name":"office","installed":true});
        assert_eq!(ask(good.clone()).unwrap_err(), "update-not-installed");
        std::fs::create_dir_all(root.join(".updater/inbox")).unwrap();
        for body in [
            json!({"v":1,"name":"web","installed":false}),
            json!({"v":1,"name":"office"}),
            json!({"v":1,"name":"office","installed":true,"image":"x"}),
            json!({"v":1,"name":"../office","installed":true}),
        ] {
            assert_eq!(ask(body).unwrap_err(), "invalid-request");
        }
        assert_eq!(request(&config, "boss", &good, false).unwrap_err().to_string(), "update-not-installed");
        assert_eq!(ask(good.clone()).unwrap()["waiting"], true);
        let sent: Value =
            serde_json::from_slice(&std::fs::read(root.join(".updater/inbox/request.json")).unwrap()).unwrap();
        assert_eq!(sent, json!({"action":"component","name":"office","installed":true}));
        assert_eq!(ask(good.clone()).unwrap_err(), "update-busy");
        std::fs::remove_file(root.join(".updater/inbox/request.json")).unwrap();
        std::fs::write(root.join(".updater/components.json"), r#"{"v":1,"state":"preparing"}"#).unwrap();
        assert_eq!(ask(good.clone()).unwrap_err(), "update-busy");
        // The host gives up after three hours, so nobody works on this any more.
        let long_ago = json!({"v":1,"state":"preparing","changed":auth::now() - 4 * 3600});
        std::fs::write(root.join(".updater/components.json"), long_ago.to_string()).unwrap();
        ask(good).unwrap();
        let conn = crate::db::open_readonly(&config.db).unwrap();
        let asked: String = conn
            .query_row("SELECT detail FROM audit_log WHERE action='component.add.requested' LIMIT 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(asked, "office, antivirus");
        // Without a choice everything is there, but a scanner only where one is connected, and what
        // came later only where it was added.
        let parts = view(&config, true)["parts"].as_array().unwrap().clone();
        let missing =
            parts.iter().filter(|part| part["installed"] == false).map(|part| &part["name"]).collect::<Vec<_>>();
        assert_eq!(missing, ["sftp", "antivirus"]);
    }

    #[test]
    fn needs_and_services_are_known() {
        let compose = include_str!("../../compose.components.yaml");
        for part in ALL.iter() {
            assert!(part.needs.iter().all(|name| ALL.iter().any(|other| &other.name == name)), "{}", part.name);
            assert!(
                compose.contains(&format!("\n  {}:\n    profiles: [{}]\n", part.service, part.name)),
                "{}",
                part.name
            );
        }
    }
}
