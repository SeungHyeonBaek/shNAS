use serde_json::{json, Value};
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
        if !chain.contains(name) { continue; }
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
        format!("{filesystem}-native")
    } else {
        format!("{filesystem}-single-block-volume")
    };
    json!({
        "profile":profile,
        "filesystem":filesystem,
        "source":source,
        "device_chain":data_chain,
        "raid":raid_name,
        "raid_level":raid_level,
        "capabilities":{
            "native_snapshot":native,
            "native_checksum":native,
            "native_scrub":native,
            "reflink":matches!(filesystem,"btrfs"|"xfs"|"bcachefs"),
            "send_receive":matches!(filesystem,"btrfs"|"zfs"),
            "self_healing":if native {"conditional"} else {"unavailable"},
            "smart":smart_capability,
        }
    })
}

fn device_matches(device: &str, chain: &BTreeSet<&str>) -> bool {
    let name = device.trim_start_matches("/dev/");
    chain.contains(name)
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
            reasons.extend(items.iter().cloned().filter(|v| v.get("severity").and_then(Value::as_str) != Some("notice")));
        }
    } else {
        reasons.push(json!({"code":"data-filesystem-unresolved","severity":"unknown"}));
    }
    let chain = data_chain.iter().map(String::as_str).collect::<BTreeSet<_>>();
    for array in raid {
        let name = array.get("name").and_then(Value::as_str).unwrap_or("");
        let members = array.get("members").and_then(Value::as_array).cloned().unwrap_or_default();
        let touches = chain.contains(name) || members.iter().filter_map(Value::as_str).any(|v| chain.contains(v));
        if !touches { continue; }
        if array.get("degraded").and_then(Value::as_bool) == Some(true) {
            reasons.push(json!({"code":"raid-degraded","severity":"critical","device":name}));
        } else if array.get("resync").is_some_and(|v| !v.is_null()) {
            reasons.push(json!({"code":"raid-resync","severity":"warning","device":name}));
        }
    }
    for alert in smart_alerts {
        let device = alert.get("device").and_then(Value::as_str).unwrap_or("");
        if !device_matches(device, &chain) { continue; }
        if let Some(items) = alert.get("reasons").and_then(Value::as_array) {
            for item in items {
                let mut reason = item.clone();
                if let Some(map) = reason.as_object_mut() {
                    map.entry("device".to_owned()).or_insert_with(|| json!(device));
                    if !map.contains_key("severity") { map.insert("severity".into(), json!("warning")); }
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
    if total == 0 { return None }
    let percent = used as f64 * 100.0 / total as f64;
    let inode = if inode_total > 0 { inode_used as f64 * 100.0 / inode_total as f64 } else { 0.0 };
    Some((percent, inode))
}

fn counter(entry: &Value, chain: &BTreeSet<&str>, name: &str) -> u64 {
    entry.get("devices").and_then(Value::as_array).into_iter().flatten()
        .filter(|v| v.get("name").and_then(Value::as_str).is_some_and(|n| chain.contains(n)))
        .filter_map(|v| v.get(name).and_then(Value::as_u64))
        .max().unwrap_or(0)
}

pub fn history_trend(history: &[Value], data_device: &str, data_chain: &[String]) -> Vec<Value> {
    if history.len() < 2 { return Vec::new() }
    let latest = history.last().unwrap();
    let latest_time = latest.get("observed").and_then(Value::as_i64).unwrap_or(0);
    let baseline = history.iter().find(|v| {
        latest_time - v.get("observed").and_then(Value::as_i64).unwrap_or(latest_time) <= 86400
    }).unwrap_or(&history[0]);
    let mut reasons = Vec::new();
    if let (Some((old, old_inode)), Some((new, new_inode))) = (fs_percent(baseline, data_device), fs_percent(latest, data_device)) {
        let delta = new - old;
        if new >= 80.0 && delta >= 5.0 {
            reasons.push(json!({"code":"storage-growth-rapid","severity":"warning","value":((delta*10.0).round()/10.0)}));
        }
        let inode_delta = new_inode - old_inode;
        if new_inode >= 80.0 && inode_delta >= 5.0 {
            reasons.push(json!({"code":"inode-growth-rapid","severity":"warning","value":((inode_delta*10.0).round()/10.0)}));
        }
    }
    let chain = data_chain.iter().map(String::as_str).collect::<BTreeSet<_>>();
    for (name, severity) in [("io_errors","critical"),("media_errors","critical"),("reallocated_sectors","critical"),("pending_sectors","critical"),("unsafe_shutdowns","warning")] {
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
        assert_eq!(btrfs["capabilities"]["native_scrub"], true);
        assert_eq!(ext4["capabilities"]["native_scrub"], false);
    }

    #[test]
    fn missing_physical_health_is_unknown_not_ok() {
        let fs = json!({"device":"/dev/sda1","status":"ok","reasons":[]});
        let v = overall_health(Some(&fs), &[], &[], &["sda1".into(),"sda".into()], "unavailable", Some(10), 1800, &[]);
        assert_eq!(v["status"], "unknown");
    }

    #[test]
    fn degraded_raid_is_critical() {
        let fs = json!({"device":"/dev/md0","status":"ok","reasons":[]});
        let raid = vec![json!({"name":"md0","members":["sda1","sdb1"],"degraded":true,"resync":null})];
        let v = overall_health(Some(&fs), &raid, &[], &["md0".into(),"sda1".into()], "available", Some(5), 1800, &[]);
        assert_eq!(v["status"], "critical");
    }

    #[test]
    fn healthy_known_device_is_ok() {
        let fs = json!({"device":"/dev/sda1","status":"ok","reasons":[]});
        let v = overall_health(Some(&fs), &[], &[], &["sda1".into(),"sda".into()], "available", Some(5), 1800, &[]);
        assert_eq!(v["status"], "ok");
    }

    #[test]
    fn history_detects_counter_regression() {
        let old = json!({"observed":10,"filesystems":[{"device":"/dev/sda1","total":1000,"used":700,"inode_total":1000,"inode_used":100}],"devices":[{"name":"sda","io_errors":0}]});
        let new = json!({"observed":20,"filesystems":[{"device":"/dev/sda1","total":1000,"used":850,"inode_total":1000,"inode_used":100}],"devices":[{"name":"sda","io_errors":2}]});
        let reasons = history_trend(&[old,new], "/dev/sda1", &["sda1".into(),"sda".into()]);
        assert!(reasons.iter().any(|v| v["code"] == "storage-growth-rapid"));
        assert!(reasons.iter().any(|v| v["code"] == "io_errors-increased"));
    }
}
