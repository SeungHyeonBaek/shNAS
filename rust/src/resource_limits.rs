use crate::config::Config;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const PDF: &str = "pdf";
pub const OFFICE: &str = "office";
const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}
fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}
fn base_bytes(service: &str) -> u64 {
    match service {
        PDF => env_u64("NAS_RESOURCE_PDF_BASE_BYTES", 1280 * MIB),
        OFFICE => env_u64("NAS_RESOURCE_OFFICE_BASE_BYTES", 768 * MIB),
        _ => 0,
    }
}
fn medium_bytes(service: &str) -> u64 {
    match service {
        PDF => env_u64("NAS_RESOURCE_PDF_MEDIUM_BYTES", 2 * GIB),
        OFFICE => env_u64("NAS_RESOURCE_OFFICE_MEDIUM_BYTES", 2 * GIB),
        _ => 0,
    }
}
fn max_bytes(service: &str) -> u64 {
    match service {
        PDF => env_u64("NAS_RESOURCE_PDF_MAX_BYTES", 16 * GIB),
        OFFICE => env_u64("NAS_RESOURCE_OFFICE_MAX_BYTES", 12 * GIB),
        _ => 0,
    }
}
fn container(service: &str) -> Result<String> {
    let (name, default) = match service {
        PDF => ("NAS_RESOURCE_PDF_CONTAINER", "shnas-pdf-engine"),
        OFFICE => ("NAS_RESOURCE_OFFICE_CONTAINER", "shnas-office"),
        _ => bail!("resource-limit-invalid-service"),
    };
    Ok(std::env::var(name).unwrap_or_else(|_| default.into()))
}
fn root(config: &Config) -> PathBuf {
    std::env::var("NAS_RESOURCE_LIMIT_DIR").map(PathBuf::from).unwrap_or_else(|_| config.root.join(".resource-limits"))
}
fn ensure_root(config: &Config) -> Result<PathBuf> {
    let dir = root(config);
    fs::create_dir_all(&dir)?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o1777))?;
    Ok(dir)
}
fn atomic_json(path: &Path, value: &Value) -> Result<()> {
    let parent = path.parent().context("resource-limit-path")?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".resource-{}.tmp", uuid::Uuid::new_v4().simple()));
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o666).open(&tmp)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    file.sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(())
}
fn lease_path(config: &Config, prefix: &str, service: &str, key: &str) -> Result<PathBuf> {
    if !matches!(service, PDF | OFFICE) { bail!("resource-limit-invalid-service") }
    let dir = ensure_root(config)?;
    Ok(dir.join(format!("{prefix}-{service}-{key}.json")))
}
fn state_path(config: &Config, service: &str) -> Result<PathBuf> {
    if !matches!(service, PDF | OFFICE) { bail!("resource-limit-invalid-service") }
    Ok(ensure_root(config)?.join(format!("state-{service}.json")))
}
pub fn stable_key(raw: &str) -> String {
    hex::encode(crate::security::sha256(raw.as_bytes()))[..32].to_owned()
}
fn clamp(service: &str, bytes: u64) -> u64 {
    bytes.max(base_bytes(service)).min(max_bytes(service))
}

pub struct Lease { path: PathBuf }
impl Drop for Lease {
    fn drop(&mut self) { let _ = fs::remove_file(&self.path); }
}

pub async fn acquire(config: &Config, service: &str, bytes: u64, ttl_seconds: i64) -> Result<Lease> {
    let bytes = clamp(service, bytes);
    let key = uuid::Uuid::new_v4().simple().to_string();
    let path = lease_path(config, "lease", service, &key)?;
    atomic_json(&path, &json!({"v":1,"service":service,"bytes":bytes,"expires":now()+ttl_seconds.max(30)}))?;
    let wait_ms = env_u64("NAS_RESOURCE_APPLY_WAIT_MS", 4500).clamp(0, 5000);
    if wait_ms > 0 {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let required=lease_requests(config,service,now()).ok().map(|requests|aggregate_requests(service,&requests)).unwrap_or(bytes).max(bytes);
            if applied_limit(config, service).is_some_and(|limit| limit == 0 || limit >= required) { break }
            if tokio::time::Instant::now() >= deadline { break }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
    }
    Ok(Lease { path })
}

pub fn hold(config: &Config, service: &str, key: &str, bytes: u64, ttl_seconds: i64) -> Result<()> {
    let path = lease_path(config, "hold", service, &stable_key(key))?;
    atomic_json(&path, &json!({"v":1,"service":service,"bytes":clamp(service,bytes),"expires":now()+ttl_seconds.max(30)}))
}
pub fn renew_hold(config: &Config, service: &str, key: &str, ttl_seconds: i64) -> Result<()> {
    let path = lease_path(config, "hold", service, &stable_key(key))?;
    let raw = fs::read(&path)?;
    let mut value: Value = serde_json::from_slice(&raw)?;
    value["expires"] = json!(now()+ttl_seconds.max(30));
    atomic_json(&path, &value)
}
pub fn release_hold(config: &Config, service: &str, key: &str) {
    if let Ok(path) = lease_path(config, "hold", service, &stable_key(key)) { let _ = fs::remove_file(path); }
}

pub fn pdf_request_bytes(total: u64, operation: &str) -> u64 {
    let heavy = matches!(operation,
        "ocr" | "compress" | "remove_blanks" | "redact_text" | "file_to_pdf" |
        "pdf_to_images" | "pdf_to_word" | "pdf_to_presentation" | "pdf_to_excel" |
        "pdf_to_markdown" | "pdf_to_pdfa" | "extract_images");
    let multiplier = if heavy { 4 } else { 2 };
    let overhead = if heavy { 768 * MIB } else { 384 * MIB };
    let floor = if heavy { medium_bytes(PDF) } else { base_bytes(PDF) };
    clamp(PDF, total.saturating_mul(multiplier).saturating_add(overhead).max(floor))
}
pub fn office_request_bytes(size: u64, conversion: bool) -> u64 {
    let multiplier = if conversion { 4 } else { 3 };
    let overhead = if conversion { 768 * MIB } else { 512 * MIB };
    let floor = if conversion { medium_bytes(OFFICE) } else { base_bytes(OFFICE) };
    clamp(OFFICE, size.saturating_mul(multiplier).saturating_add(overhead).max(floor))
}

fn read_json(path: &Path) -> Option<Value> {
    fs::read(path).ok().and_then(|raw| serde_json::from_slice(&raw).ok())
}
fn applied_limit(config: &Config, service: &str) -> Option<u64> {
    read_json(&state_path(config, service).ok()?)?.get("limit")?.as_u64()
}
fn lease_requests(config: &Config, service: &str, current: i64) -> Result<Vec<u64>> {
    let dir = ensure_root(config)?;
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        if !(name.starts_with(&format!("lease-{service}-")) || name.starts_with(&format!("hold-{service}-"))) || !name.ends_with(".json") { continue }
        let Some(value) = read_json(&entry.path()) else { let _=fs::remove_file(entry.path()); continue };
        let expires = value.get("expires").and_then(Value::as_i64).unwrap_or(0);
        let bytes = value.get("bytes").and_then(Value::as_u64).unwrap_or(0);
        if value.get("v").and_then(Value::as_i64) != Some(1) || value.get("service").and_then(Value::as_str) != Some(service) || expires <= current || bytes == 0 {
            let _ = fs::remove_file(entry.path());
            continue;
        }
        out.push(clamp(service, bytes));
    }
    Ok(out)
}
fn inspect_limit(name: &str) -> Result<u64> {
    let output = Command::new("docker").args(["inspect","--format","{{.HostConfig.Memory}}",name]).output()?;
    if !output.status.success() { bail!("resource-limit-inspect-failed") }
    String::from_utf8_lossy(&output.stdout).trim().parse().map_err(Into::into)
}
fn parse_size(raw: &str) -> Option<u64> {
    let raw=raw.trim();
    let split=raw.find(|c:char|!c.is_ascii_digit()&&c!='.')?;
    let value=raw[..split].parse::<f64>().ok()?;
    let unit=raw[split..].trim();
    let factor=match unit {"B"=>1.0,"kB"|"KB"=>1000.0,"KiB"=>1024.0,"MB"=>1_000_000.0,"MiB"=>1048576.0,"GB"=>1_000_000_000.0,"GiB"=>1073741824.0,_=>return None};
    Some((value*factor) as u64)
}
fn current_usage(name: &str) -> Result<u64> {
    let output=Command::new("docker").args(["stats","--no-stream","--format","{{.MemUsage}}",name]).output()?;
    if !output.status.success(){bail!("resource-limit-stats-failed")}
    let text=String::from_utf8_lossy(&output.stdout);
    let left=text.split('/').next().unwrap_or("").trim();
    parse_size(left).context("resource-limit-stats-invalid")
}
fn update_limit(name: &str, bytes: u64) -> Result<()> {
    let swap=bytes.saturating_mul(2);
    let output=Command::new("docker").args(["update","--memory",&bytes.to_string(),"--memory-swap",&swap.to_string(),name]).output()?;
    if !output.status.success(){bail!("resource-limit-update-failed:{}",String::from_utf8_lossy(&output.stderr).trim())}
    Ok(())
}
fn host_safe_ceiling(service: &str, service_usage: u64) -> u64 {
    let text=fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mut total=0u64;let mut available=0u64;
    for line in text.lines(){
        let mut parts=line.split_whitespace();
        let key=parts.next().unwrap_or("").trim_end_matches(':');
        let value=parts.next().and_then(|v|v.parse::<u64>().ok()).unwrap_or(0).saturating_mul(1024);
        match key{"MemTotal"=>total=value,"MemAvailable"=>available=value,_=>{}}
    }
    if total==0{return max_bytes(service)}
    let reserve_default=(total/4).max(1536*MIB);
    let configured_reserve=env_u64("NAS_RESOURCE_HOST_RESERVE_BYTES",0);
    let reserve=if configured_reserve==0{reserve_default}else{configured_reserve}.min(total.saturating_sub(base_bytes(service)));
    let total_ceiling=total.saturating_sub(reserve);
    let free_headroom=available.saturating_sub((reserve/2).min(available));
    let availability_ceiling=service_usage.saturating_add(free_headroom);
    max_bytes(service).min(total_ceiling).min(availability_ceiling.max(base_bytes(service))).max(base_bytes(service))
}
fn aggregate_requests(service: &str, requests: &[u64]) -> u64 {
    if requests.is_empty() { return base_bytes(service) }
    let base=base_bytes(service);
    let extra=env_u64("NAS_RESOURCE_CONCURRENT_EXTRA_BYTES",256*MIB).clamp(64*MIB,2*GIB);
    let mut sorted=requests.to_vec();
    sorted.sort_unstable_by(|left,right|right.cmp(left));
    let mut total=sorted[0].max(base);
    for request in sorted.into_iter().skip(1) {
        total=total.saturating_add(request.saturating_sub(base).max(extra));
    }
    clamp(service,total)
}
fn pressure_target(current_limit:u64,usage:u64,ceiling:u64)->u64 {
    if current_limit==0{return 0}
    let threshold=env_u64("NAS_RESOURCE_PRESSURE_PERCENT",82).clamp(70,95);
    if usage.saturating_mul(100)<current_limit.saturating_mul(threshold){return current_limit}
    let step=env_u64("NAS_RESOURCE_PRESSURE_STEP_BYTES",512*MIB).clamp(128*MIB,4*GIB);
    current_limit.saturating_add((current_limit/2).max(step)).min(ceiling)
}
fn reconcile_service(config: &Config, service: &str) -> Result<()> {
    let current_time=now();
    let requests=lease_requests(config,service,current_time)?;
    let state_path=state_path(config,service)?;
    let previous=read_json(&state_path).unwrap_or_else(||json!({"v":1,"service":service,"limit":0,"active":0,"last_busy":current_time,"updated":0}));
    let previous_active=previous.get("active").and_then(Value::as_u64).unwrap_or(0);
    let mut last_busy=previous.get("last_busy").and_then(Value::as_i64).unwrap_or(current_time);
    let active=requests.len() as u64;
    if active==0 && previous_active>0 { last_busy=current_time; }
    let idle=env_u64("NAS_RESOURCE_IDLE_SECONDS",300).clamp(5,3600) as i64;
    let requested=aggregate_requests(service,&requests);
    let name=container(service)?;
    let current_limit=inspect_limit(&name)?;
    let usage=current_usage(&name).unwrap_or(0);
    let ceiling=host_safe_ceiling(service,usage);
    let mut active_target=requested.min(ceiling);
    if active>0 { active_target=active_target.max(pressure_target(current_limit,usage,ceiling)).min(ceiling); }
    let desired=if active>0 {
        if current_limit==0 { active_target } else { current_limit.max(active_target) }
    } else if current_time-last_busy>=idle { base_bytes(service) }
    else if current_limit==0 { base_bytes(service) }
    else { current_limit };
    let mut resulting=current_limit;
    if desired!=current_limit {
        let raising=current_limit==0 || desired>current_limit;
        let safe=if raising { desired>=usage.saturating_add(128*MIB) } else { usage<=desired.saturating_mul(85)/100 };
        if safe { update_limit(&name,desired)?; resulting=desired; }
    }
    let next=json!({"v":1,"service":service,"limit":resulting,"active":active,"last_busy":last_busy,"updated":current_time});
    let materially_changed=previous.get("limit")!=next.get("limit") || previous_active!=active || previous.get("last_busy")!=next.get("last_busy");
    if materially_changed || previous.get("updated").and_then(Value::as_i64).unwrap_or(0)+30<=current_time { atomic_json(&state_path,&next)?; }
    Ok(())
}
pub fn reconcile(config: &Config) -> Result<()> {
    for service in [PDF,OFFICE] { reconcile_service(config,service)?; }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn tiers_are_monotonic(){for service in [PDF,OFFICE]{assert!(base_bytes(service)<=medium_bytes(service));assert!(medium_bytes(service)<=max_bytes(service));}}
    #[test] fn pdf_heavy_scales(){assert!(pdf_request_bytes(8*MIB,"merge")<pdf_request_bytes(8*MIB,"ocr"));assert!(pdf_request_bytes(600*MIB,"merge")>pdf_request_bytes(80*MIB,"merge"));assert!(pdf_request_bytes(3*GIB,"ocr")>3*GIB);}
    #[test] fn office_scales(){assert_eq!(office_request_bytes(8*MIB,false),base_bytes(OFFICE));assert!(office_request_bytes(8*MIB,true)>=2*GIB);assert!(office_request_bytes(300*MIB,false)>office_request_bytes(80*MIB,false));assert!(office_request_bytes(2*GIB,true)>2*GIB);}
    #[test] fn concurrent_requests_add_headroom(){let request=medium_bytes(OFFICE);assert_eq!(aggregate_requests(OFFICE,&[request]),request);assert!(aggregate_requests(OFFICE,&[request,request])>request);}
    #[test] fn pressure_grows_near_limit(){let limit=2*GIB;let ceiling=4*GIB;assert_eq!(pressure_target(limit,limit/2,ceiling),limit);assert!(pressure_target(limit,limit*9/10,ceiling)>limit);}
    #[test] fn parses_docker_units(){assert_eq!(parse_size("911.8MiB"),Some((911.8*1048576.0) as u64));assert_eq!(parse_size("1.5GiB"),Some((1.5*1073741824.0) as u64));}
}
