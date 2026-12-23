use serde_json::{Value, json};
use std::collections::BTreeSet;

fn severity_rank(value: &str) -> u8 {
    match value {
        "critical" => 4,
        "warning" => 3,
        "unknown" => 2,
        "ok" => 1,
        _ => 0,
    }
}

fn status_from_reasons(reasons: &[Value]) -> &'static str {
    let mut best = "ok";
    for reason in reasons {
        let severity = match reason.get("severity").and_then(Value::as_str).unwrap_or("ok") {
            "critical" => "critical",
            "warning" => "warning",
            "unknown" => "unknown",
            _ => "ok",
        };
        if severity_rank(severity) > severity_rank(best) {
            best = severity;
        }
    }
    best
}

pub fn filesystem_health(
    percent: f64,
    inode_percent: Option<f64>,
    read_only: bool,
    filesystem_errors: Option<i64>,
    notice: f64,
    warning: f64,
    critical: f64,
) -> Value {
    let mut reasons = Vec::new();
    if read_only {
        reasons.push(json!({"code":"filesystem-read-only","severity":"critical"}));
    }
    if filesystem_errors.is_some_and(|v| v > 0) {
        reasons.push(json!({"code":"filesystem-errors","severity":"critical","value":filesystem_errors}));
    }
    let usage_severity = if percent >= critical {
        Some("critical")
    } else if percent >= warning {
        Some("warning")
    } else if percent >= notice {
        Some("notice")
    } else {
        None
    };
    if let Some(level) = usage_severity {
        reasons.push(json!({"code":"storage-usage","severity":level,"value":percent}));
    }
    if let Some(inode) = inode_percent {
        let inode_severity = if inode >= critical {
            Some("critical")
        } else if inode >= warning {
            Some("warning")
        } else if inode >= notice {
            Some("notice")
        } else {
            None
        };
        if let Some(level) = inode_severity {
            reasons.push(json!({"code":"inode-usage","severity":level,"value":inode}));
        }
    }
    json!({"status":status_from_reasons(&reasons),"reasons":reasons})
}

pub fn smart_capability(host: Option<&Value>, data_chain: &[String]) -> String {
    let Some(host) = host else { return "unknown".into() };
    let devices = host.get("devices").and_then(Value::as_array).cloned().unwrap_or_default();
    let chain = data_chain.iter().map(String::as_str).collect::<BTreeSet<_>>();
    let mut states = Vec::new();
    for device in devices {
        let Some(name) = device.get("name").and_then(Value::as_str) else { continue };
        if !chain.contains(name) {
            continue;
        }
        if let Some(state) = device.get("smart_capability").and_then(Value::as_str) {
            states.push(state.to_owned());
        }
    }
    if states.iter().any(|v| v == "available") {
        "available".into()
    } else if states.iter().any(|v| v == "unavailable") {
        "unavailable".into()
    } else if states.iter().any(|v| v == "collector-unavailable") {
        "collector-unavailable".into()
    } else {
        "unknown".into()
    }
}

pub fn backend_profile(
    filesystem: &str,
    source: &str,
    data_chain: &[String],
    raid: &[Value],
    smart_capability: &str,
) -> Value {
    let source_name = source.trim_start_matches("/dev/");
    let chain = data_chain.iter().map(String::as_str).collect::<BTreeSet<_>>();
    let mut raid_name = None;
    let mut raid_level = None;
    for array in raid {
        let name = array.get("name").and_then(Value::as_str).unwrap_or("");
        let members = array.get("members").and_then(Value::as_array).cloned().unwrap_or_default();
        let touches = source_name == name || members.iter().filter_map(Value::as_str).any(|v| chain.contains(v));
        if touches {
            raid_name = Some(name.to_owned());
            raid_level = array.get("level").and_then(Value::as_str).map(ToOwned::to_owned);
            break;
        }
    }
    let native = matches!(filesystem, "btrfs" | "zfs");
    let profile = if let Some(level) = raid_level.as_deref() {
        format!("mdraid-{level}-{filesystem}")
    } else if source.contains("/mapper/") || source_name.starts_with("dm-") {
        format!("device-mapper-{filesystem}")
    } else if native {
        format!("{filesystem}-filesystem")
    } else {
        format!("{filesystem}-single-block-volume")
    };
    let mut capabilities = crate::storage_backend::profile_for_filesystem(filesystem);
    capabilities["capabilities"]["smart"] = json!(smart_capability);
    json!({
        "profile":profile,
        "filesystem":filesystem,
        "source":source,
        "device_chain":data_chain,
        "raid":raid_name,
        "raid_level":raid_level,
        "capabilities":capabilities["capabilities"],
        "potential":capabilities["potential"],
        "implemented":capabilities["implemented"],
        "features":capabilities["features"],
    })
}

fn device_matches(device: &str, chain: &BTreeSet<&str>) -> bool {
    let name = device.trim_start_matches("/dev/");
    chain.contains(name)
}

/// A pool-health alert the operator should receive, and the key that makes it
/// send exactly once per distinct situation.
///
/// The delivery key carries the health value, so a pool that stays degraded for
/// a week produces one alert rather than one per polling cycle, while a pool
/// that recovers and degrades again produces a second one. That relies on the
/// UNIQUE constraint on notification_events.delivery_key doing the suppression,
/// rather than on tracking state separately and getting it wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolAlert {
    pub pool_id: String,
    pub pool_name: String,
    pub health: String,
    pub delivery_key: String,
    /// Operator-facing text. Says what happened and what to do, because an
    /// alert that only says "degraded" makes someone go look it up.
    pub text: String,
}

/// Decide which pools deserve an alert right now.
///
/// Only situations that need a person are reported. A pool rebuilding onto its
/// own hot spare is deliberately silent: it heals unattended, and paging someone
/// for it is how alerts get muted.
pub fn pool_alerts(pools: &[Value]) -> Vec<PoolAlert> {
    let mut out = Vec::new();
    for pool in pools {
        let Some(id) = pool.get("id").and_then(Value::as_str) else { continue };
        let name = pool.get("name").and_then(Value::as_str).unwrap_or(id);
        let health = pool.get("health").and_then(Value::as_str).unwrap_or("healthy");
        if !pool.get("needs_operator").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let failed = pool.get("failed_members").and_then(Value::as_u64).unwrap_or(0);
        let spares = pool.get("spare_members").and_then(Value::as_u64).unwrap_or(0);
        let text = match health {
            "lost" => format!(
                "Storage pool {name} is not responding. Its array is gone, so restore from backup rather than waiting for a rebuild."
            ),
            _ if failed > 0 && spares == 0 => format!(
                "Storage pool {name} has {failed} failed disk(s) and no spare. Redundancy is reduced until a replacement disk is installed."
            ),
            _ => format!("Storage pool {name} needs attention: {health}."),
        };
        out.push(PoolAlert {
            pool_id: id.to_owned(),
            pool_name: name.to_owned(),
            health: health.to_owned(),
            // Include the failed count: losing a second disk while already
            // degraded is a materially worse situation and must not be
            // suppressed as a duplicate of the first.
            delivery_key: format!("storage-pool.health:{id}:{health}:{failed}"),
            text,
        });
    }
    out
}
pub fn overall_health(
    data_fs: Option<&Value>,
    raid: &[Value],
    smart_alerts: &[Value],
    data_chain: &[String],
    smart_capability: &str,
    host_age: Option<i64>,
    collector_stale_seconds: i64,
    trend_reasons: &[Value],
) -> Value {
    let mut reasons = Vec::new();
    if let Some(fs) = data_fs {
        if let Some(items) = fs.get("reasons").and_then(Value::as_array) {
            reasons
                .extend(items.iter().cloned().filter(|v| v.get("severity").and_then(Value::as_str) != Some("notice")));
        }
    } else {
        reasons.push(json!({"code":"data-filesystem-unresolved","severity":"unknown"}));
    }
    let chain = data_chain.iter().map(String::as_str).collect::<BTreeSet<_>>();
    for array in raid {
        let name = array.get("name").and_then(Value::as_str).unwrap_or("");
        let members = array.get("members").and_then(Value::as_array).cloned().unwrap_or_default();
        let touches = chain.contains(name) || members.iter().filter_map(Value::as_str).any(|v| chain.contains(v));
        if !touches {
            continue;
        }
        if array.get("degraded").and_then(Value::as_bool) == Some(true) {
            reasons.push(json!({"code":"raid-degraded","severity":"critical","device":name}));
        } else if array.get("resync").is_some_and(|v| !v.is_null()) {
            reasons.push(json!({"code":"raid-resync","severity":"warning","device":name}));
        }
    }
    for alert in smart_alerts {
        let device = alert.get("device").and_then(Value::as_str).unwrap_or("");
        if !device_matches(device, &chain) {
            continue;
        }
        if let Some(items) = alert.get("reasons").and_then(Value::as_array) {
            for item in items {
                let mut reason = item.clone();
                if let Some(map) = reason.as_object_mut() {
                    map.entry("device".to_owned()).or_insert_with(|| json!(device));
                    if !map.contains_key("severity") {
                        map.insert("severity".into(), json!("warning"));
                    }
                }
                reasons.push(reason);
            }
        }
    }
    reasons.extend(trend_reasons.iter().cloned());
    if let Some(age) = host_age {
        if age > collector_stale_seconds {
            reasons.push(json!({"code":"storage-collector-stale","severity":"unknown","value":age}));
        }
    } else {
        reasons.push(json!({"code":"storage-collector-missing","severity":"unknown"}));
    }
    if smart_capability != "available" {
        reasons.push(json!({"code":"physical-health-unavailable","severity":"unknown","value":smart_capability}));
    }
    json!({"status":status_from_reasons(&reasons),"reasons":reasons})
}

fn fs_percent(entry: &Value, device: &str) -> Option<(f64, f64)> {
    let rows = entry.get("filesystems")?.as_array()?;
    let row = rows.iter().find(|v| v.get("device").and_then(Value::as_str) == Some(device))?;
    let total = row.get("total")?.as_u64()?;
    let used = row.get("used")?.as_u64()?;
    let inode_total = row.get("inode_total").and_then(Value::as_u64).unwrap_or(0);
    let inode_used = row.get("inode_used").and_then(Value::as_u64).unwrap_or(0);
    if total == 0 {
        return None;
    }
    let percent = used as f64 * 100.0 / total as f64;
    let inode = if inode_total > 0 { inode_used as f64 * 100.0 / inode_total as f64 } else { 0.0 };
    Some((percent, inode))
}

fn counter(entry: &Value, chain: &BTreeSet<&str>, name: &str) -> u64 {
    entry
        .get("devices")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|v| v.get("name").and_then(Value::as_str).is_some_and(|n| chain.contains(n)))
        .filter_map(|v| v.get(name).and_then(Value::as_u64))
        .max()
        .unwrap_or(0)
}

pub fn history_trend(history: &[Value], data_device: &str, data_chain: &[String]) -> Vec<Value> {
    if history.len() < 2 {
        return Vec::new();
    }
    let latest = history.last().unwrap();
    let latest_time = latest.get("observed").and_then(Value::as_i64).unwrap_or(0);
    let baseline = history
        .iter()
        .find(|v| latest_time - v.get("observed").and_then(Value::as_i64).unwrap_or(latest_time) <= 86400)
        .unwrap_or(&history[0]);
    let mut reasons = Vec::new();
    if let (Some((old, old_inode)), Some((new, new_inode))) =
        (fs_percent(baseline, data_device), fs_percent(latest, data_device))
    {
        let delta = new - old;
        if new >= 80.0 && delta >= 5.0 {
            reasons
                .push(json!({"code":"storage-growth-rapid","severity":"warning","value":((delta*10.0).round()/10.0)}));
        }
        let inode_delta = new_inode - old_inode;
        if new_inode >= 80.0 && inode_delta >= 5.0 {
            reasons.push(
                json!({"code":"inode-growth-rapid","severity":"warning","value":((inode_delta*10.0).round()/10.0)}),
            );
        }
    }
    let chain = data_chain.iter().map(String::as_str).collect::<BTreeSet<_>>();
    for (name, severity) in [
        ("io_errors", "critical"),
        ("media_errors", "critical"),
        ("reallocated_sectors", "critical"),
        ("pending_sectors", "critical"),
        ("unsafe_shutdowns", "warning"),
    ] {
        let old = counter(baseline, &chain, name);
        let new = counter(latest, &chain, name);
        if new > old {
            reasons.push(json!({"code":format!("{name}-increased"),"severity":severity,"value":new-old}));
        }
    }
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filesystem_read_only_is_critical() {
        let v = filesystem_health(20.0, Some(10.0), true, Some(0), 80.0, 90.0, 95.0);
        assert_eq!(v["status"], "critical");
    }

    #[test]
    fn inode_pressure_is_classified() {
        let v = filesystem_health(30.0, Some(96.0), false, Some(0), 80.0, 90.0, 95.0);
        assert_eq!(v["status"], "critical");
    }

    #[test]
    fn filesystem_errors_are_critical() {
        let v = filesystem_health(30.0, Some(10.0), false, Some(2), 80.0, 90.0, 95.0);
        assert_eq!(v["status"], "critical");
        assert!(v["reasons"].as_array().unwrap().iter().any(|r| r["code"] == "filesystem-errors"));
    }

    #[test]
    fn backend_profile_exposes_native_scrub_capability() {
        let btrfs = backend_profile("btrfs", "/dev/sda1", &["sda1".into(), "sda".into()], &[], "available");
        let ext4 = backend_profile("ext4", "/dev/sda1", &["sda1".into(), "sda".into()], &[], "available");
        assert_eq!(btrfs["potential"]["native_scrub"], true);
        assert_eq!(btrfs["capabilities"]["native_scrub"], false);
        assert_eq!(btrfs["features"]["native_scrub"]["reason"], "namespace-not-configured");
        assert_eq!(ext4["capabilities"]["native_scrub"], false);
    }

    #[test]
    fn missing_physical_health_is_unknown_not_ok() {
        let fs = json!({"device":"/dev/sda1","status":"ok","reasons":[]});
        let v = overall_health(Some(&fs), &[], &[], &["sda1".into(), "sda".into()], "unavailable", Some(10), 1800, &[]);
        assert_eq!(v["status"], "unknown");
    }

    #[test]
    fn degraded_raid_is_critical() {
        let fs = json!({"device":"/dev/md0","status":"ok","reasons":[]});
        let raid = vec![json!({"name":"md0","members":["sda1","sdb1"],"degraded":true,"resync":null})];
        let v = overall_health(Some(&fs), &raid, &[], &["md0".into(), "sda1".into()], "available", Some(5), 1800, &[]);
        assert_eq!(v["status"], "critical");
    }

    #[test]
    fn healthy_known_device_is_ok() {
        let fs = json!({"device":"/dev/sda1","status":"ok","reasons":[]});
        let v = overall_health(Some(&fs), &[], &[], &["sda1".into(), "sda".into()], "available", Some(5), 1800, &[]);
        assert_eq!(v["status"], "ok");
    }

    #[test]
    fn history_detects_counter_regression() {
        let old = json!({"observed":10,"filesystems":[{"device":"/dev/sda1","total":1000,"used":700,"inode_total":1000,"inode_used":100}],"devices":[{"name":"sda","io_errors":0}]});
        let new = json!({"observed":20,"filesystems":[{"device":"/dev/sda1","total":1000,"used":850,"inode_total":1000,"inode_used":100}],"devices":[{"name":"sda","io_errors":2}]});
        let reasons = history_trend(&[old, new], "/dev/sda1", &["sda1".into(), "sda".into()]);
        assert!(reasons.iter().any(|v| v["code"] == "storage-growth-rapid"));
        assert!(reasons.iter().any(|v| v["code"] == "io_errors-increased"));
    }
    fn pool(id: &str, name: &str, health: &str, needs: bool, failed: u64, spares: u64) -> Value {
        json!({"id":id,"name":name,"health":health,"needs_operator":needs,
               "failed_members":failed,"spare_members":spares})
    }

    #[test]
    fn a_resyncing_new_array_does_not_need_an_operator() {
        use crate::storage_pools::{Health, needs_operator_now};
        // Production evidence: creating a 3-disk raid5 left the pool in state
        // degraded for roughly a minute while mdadm ran the initial resync, and
        // that queued a needs-disk alert on a pool whose three disks were all
        // healthy. A rebuild in flight is work in progress, not a disk to swap.
        assert!(!needs_operator_now(Health::NeedsDisk, Some("resync")), "an initial resync must not ask for a disk");
        assert!(
            !needs_operator_now(Health::NeedsDisk, Some("recovery")),
            "an in-flight rebuild must not ask for a disk"
        );
        assert!(
            !needs_operator_now(Health::NeedsDisk, Some("reshape")),
            "a reshape during a grow must not ask for a disk"
        );
        // ...but once nothing is running, the request must come through.
        assert!(needs_operator_now(Health::NeedsDisk, None), "an idle degraded pool must still ask for a disk");
        assert!(needs_operator_now(Health::Lost, None));
        // A lost array is not saved by a rebuild that cannot finish, but the
        // kernel does not report a rebuild for a missing array either, so this
        // documents the deliberate choice rather than an accident.
        assert!(
            !needs_operator_now(Health::Lost, Some("recovery")),
            "suppression is by design while the kernel reports progress"
        );
        assert!(!needs_operator_now(Health::Healthy, None));
        assert!(!needs_operator_now(Health::RebuildableFromSpare, None));
    }
    #[test]
    fn a_pool_rebuilding_onto_its_own_spare_raises_no_alert() {
        // Paging someone for a self-healing rebuild is how alerting gets muted,
        // and a muted channel is worse than none.
        let alerts = pool_alerts(&[pool("p1", "tank", "rebuildable", false, 1, 1)]);
        assert!(alerts.is_empty(), "a spare-backed rebuild must stay silent");
    }

    #[test]
    fn a_degraded_pool_with_no_spare_raises_an_alert() {
        let alerts = pool_alerts(&[pool("p1", "tank", "needs-disk", true, 1, 0)]);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].pool_id, "p1");
        // The text has to name the pool and the action, not just a state word.
        assert!(alerts[0].text.contains("tank"), "alert must name the pool: {}", alerts[0].text);
        assert!(alerts[0].text.contains("replacement disk"), "alert must say what to do: {}", alerts[0].text);
    }

    #[test]
    fn a_lost_pool_points_at_backup_rather_than_rebuild() {
        let alerts = pool_alerts(&[pool("p1", "tank", "lost", true, 2, 0)]);
        assert_eq!(alerts.len(), 1);
        assert!(
            alerts[0].text.contains("restore from backup"),
            "a lost array cannot be rebuilt, so the alert must not imply it can: {}",
            alerts[0].text
        );
    }

    #[test]
    fn the_delivery_key_suppresses_repeats_but_not_escalation() {
        // Same situation twice: one alert. This is what stops a pool that stays
        // degraded for a week from sending an alert every polling cycle.
        let first = pool_alerts(&[pool("p1", "tank", "needs-disk", true, 1, 0)]);
        let again = pool_alerts(&[pool("p1", "tank", "needs-disk", true, 1, 0)]);
        assert_eq!(first[0].delivery_key, again[0].delivery_key, "an unchanged situation must not re-alert");
        // A second disk dying is materially worse and must not be suppressed.
        let worse = pool_alerts(&[pool("p1", "tank", "needs-disk", true, 2, 0)]);
        assert_ne!(first[0].delivery_key, worse[0].delivery_key, "losing another disk must raise a new alert");
        // So must going from degraded to lost.
        let lost = pool_alerts(&[pool("p1", "tank", "lost", true, 2, 0)]);
        assert_ne!(worse[0].delivery_key, lost[0].delivery_key, "escalation to lost must raise a new alert");
    }

    #[test]
    fn health_classification_separates_self_healing_from_needing_a_person() {
        use crate::storage_pools::{Health, classify_health};
        assert_eq!(classify_health("active", 0, 0), Health::Healthy);
        assert_eq!(classify_health("active", 0, 1), Health::Healthy, "an idle spare is not a problem");
        // mdadm reports the array active once the spare has taken over, but the
        // dead disk is still installed and someone has to pull it.
        assert_eq!(classify_health("active", 1, 0), Health::NeedsDisk);
        assert_eq!(classify_health("degraded", 1, 1), Health::RebuildableFromSpare);
        assert_eq!(classify_health("degraded", 1, 0), Health::NeedsDisk);
        assert_eq!(classify_health("failed", 1, 1), Health::Lost, "a lost array cannot be saved by a spare");
        assert!(!Health::Healthy.needs_operator());
        assert!(!Health::RebuildableFromSpare.needs_operator());
        assert!(Health::NeedsDisk.needs_operator());
        assert!(Health::Lost.needs_operator());
    }
}
